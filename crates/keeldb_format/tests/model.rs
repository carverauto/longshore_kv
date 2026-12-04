// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Stateright model checks for dual-slot superblock crash safety and WAL chain integrity.

use keeldb_format::superblock::{
    select_active_superblock, Superblock, SuperblockSlot, SUPERBLOCK_SIZE,
};
use keeldb_format::wal::{encode_wal_frame, scan_wal_segment};
use keeldb_format::SECTOR_SIZE;
use stateright::{Checker, Model, Property};

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
enum SlotContent {
    Valid(u64),
    Torn,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct SuperblockState {
    slot_a: SlotContent,
    slot_b: SlotContent,
    active: SuperblockSlot,
    committed_epoch: u64,
    pending_epoch: Option<u64>,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
enum SuperblockAction {
    BeginCommit,
    FinishCommit,
    CrashMidWrite,
}

struct SuperblockModel {
    max_epoch: u64,
}

impl Model for SuperblockModel {
    type State = SuperblockState;
    type Action = SuperblockAction;

    fn init_states(&self) -> Vec<Self::State> {
        vec![SuperblockState {
            slot_a: SlotContent::Valid(1),
            slot_b: SlotContent::Torn,
            active: SuperblockSlot::A,
            committed_epoch: 1,
            pending_epoch: None,
        }]
    }

    fn actions(&self, state: &Self::State, actions: &mut Vec<Self::Action>) {
        match state.pending_epoch {
            None => {
                if state.committed_epoch < self.max_epoch {
                    actions.push(SuperblockAction::BeginCommit);
                }
            }
            Some(_) => {
                actions.push(SuperblockAction::FinishCommit);
                actions.push(SuperblockAction::CrashMidWrite);
            }
        }
    }

    fn next_state(&self, state: &Self::State, action: Self::Action) -> Option<Self::State> {
        let mut next = state.clone();
        match action {
            SuperblockAction::BeginCommit => {
                let target_slot = state.active.next();
                let next_epoch = state.committed_epoch + 1;
                match target_slot {
                    SuperblockSlot::A => next.slot_a = SlotContent::Torn,
                    SuperblockSlot::B => next.slot_b = SlotContent::Torn,
                }
                next.pending_epoch = Some(next_epoch);
            }
            SuperblockAction::FinishCommit => {
                let epoch = state.pending_epoch?;
                let target_slot = state.active.next();
                match target_slot {
                    SuperblockSlot::A => next.slot_a = SlotContent::Valid(epoch),
                    SuperblockSlot::B => next.slot_b = SlotContent::Valid(epoch),
                }
                next.active = target_slot;
                next.committed_epoch = epoch;
                next.pending_epoch = None;
            }
            SuperblockAction::CrashMidWrite => {
                // Recovery clears pending write and reloads from disk slots A and B.
                next.pending_epoch = None;
                let (recovered_slot, recovered) = recover_slots(&next.slot_a, &next.slot_b).ok()?;
                next.active = recovered_slot;
                next.committed_epoch = recovered.epoch;
            }
        }
        Some(next)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![Property::always(
            "recovery always selects highest intact committed epoch",
            |_, state: &SuperblockState| {
                let Ok((slot, recovered)) = recover_slots(&state.slot_a, &state.slot_b) else {
                    return false;
                };
                slot == state.active && recovered.epoch == state.committed_epoch
            },
        )]
    }
}

fn encode_slot(content: &SlotContent) -> Vec<u8> {
    let mut buf = vec![0u8; SUPERBLOCK_SIZE];
    match *content {
        SlotContent::Valid(epoch) => {
            let sb = Superblock {
                epoch,
                checkpoint_op: epoch * 10,
                checkpoint_view: 0,
                manifest_id: epoch,
                consensus_meta_len: 0,
                state_digest: [epoch as u8; 32],
            };
            sb.encode(&mut buf).unwrap();
        }
        SlotContent::Torn => {
            buf[0..4].copy_from_slice(b"KSUP");
            buf[10] = 0xFF;
        }
    }
    buf
}

fn recover_slots(
    slot_a: &SlotContent,
    slot_b: &SlotContent,
) -> Result<(SuperblockSlot, Superblock), keeldb_format::FormatError> {
    let a = encode_slot(slot_a);
    let b = encode_slot(slot_b);
    select_active_superblock(&a, &b)
}

#[test]
fn stateright_superblock_crash_safety() {
    SuperblockModel { max_epoch: 5 }
        .checker()
        .spawn_bfs()
        .join()
        .assert_properties();
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct WalChainState {
    frames: Vec<(u64, u64)>, // (lsn, prev_checksum_tag: 0 = valid, 1 = forked)
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
enum WalChainAction {
    AppendValid,
    InjectForkedFrame,
}

struct WalChainModel;

impl Model for WalChainModel {
    type State = WalChainState;
    type Action = WalChainAction;

    fn init_states(&self) -> Vec<Self::State> {
        vec![WalChainState { frames: Vec::new() }]
    }

    fn actions(&self, state: &Self::State, actions: &mut Vec<Self::Action>) {
        if state.frames.len() < 3 {
            actions.push(WalChainAction::AppendValid);
            if !state.frames.is_empty() && state.frames.iter().all(|&(_, tag)| tag == 0) {
                actions.push(WalChainAction::InjectForkedFrame);
            }
        }
    }

    fn next_state(&self, state: &Self::State, action: Self::Action) -> Option<Self::State> {
        let mut next = state.clone();
        let next_lsn = (next.frames.len() as u64) + 1;
        match action {
            WalChainAction::AppendValid => next.frames.push((next_lsn, 0)),
            WalChainAction::InjectForkedFrame => next.frames.push((next_lsn, 1)),
        }
        Some(next)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![Property::always(
            "forked prev_checksum frame is rejected by scanner",
            |_, state: &WalChainState| {
                let mut seg = vec![0u8; SECTOR_SIZE * 4];
                let mut prev_crc = 0u64;
                let mut has_fork = false;
                for (idx, &(lsn, tag)) in state.frames.iter().enumerate() {
                    let used_prev = if tag == 1 {
                        has_fork = true;
                        prev_crc ^ 0xDEAD_BEEF
                    } else {
                        prev_crc
                    };
                    let (_, crc) = encode_wal_frame(
                        lsn,
                        0,
                        used_prev,
                        0,
                        &[lsn as u8],
                        &mut seg[idx * SECTOR_SIZE..(idx + 1) * SECTOR_SIZE],
                    )
                    .unwrap();
                    prev_crc = crc;
                }
                let res = scan_wal_segment(&seg, 0, 0, |_| {});
                if has_fork {
                    res.is_err()
                } else {
                    res.is_ok_and(|s| s.valid_frames == state.frames.len())
                }
            },
        )]
    }
}

#[test]
fn stateright_wal_prev_checksum_chain() {
    WalChainModel
        .checker()
        .spawn_bfs()
        .join()
        .assert_properties();
}
