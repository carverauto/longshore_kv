// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Sans-I/O KeelDB storage engine core and VSR-ready consensus seam.
//!
//! Stage 1 drives [`StateMachine`] from a single-node `O_DIRECT` WAL. Stage 2
//! plugs in the shared Viewstamped Replication (VSR) crate behind the same
//! deterministic boundary.

/// Compare-and-swap precondition on a single key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CasCondition {
    /// Succeed only if the key is absent (or deleted by a tombstone).
    IfAbsent,
    /// Succeed only if the key's current committed version equals `expected_op`.
    IfVersion(u64),
}

/// Deterministic storage mutation command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command<'a> {
    /// Insert or overwrite `key` with `value`.
    Put {
        /// Key bytes.
        key: &'a [u8],
        /// Value bytes.
        value: &'a [u8],
    },
    /// Delete `key` by writing a tombstone.
    Delete {
        /// Key bytes.
        key: &'a [u8],
    },
    /// Conditionally set `key` to `value` when `condition` holds.
    Cas {
        /// Key bytes.
        key: &'a [u8],
        /// New value bytes.
        value: &'a [u8],
        /// Version precondition.
        condition: CasCondition,
    },
}

/// Fixed-size deterministic outcome returned by [`StateMachine::apply`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApplyOutcome {
    /// Committed operation index applied.
    pub op: u64,
    /// True when the mutation took effect (false on CAS mismatch).
    pub applied: bool,
    /// Current version stamp of the target key (`0` if absent).
    pub key_version: u64,
}

/// Immutable checkpoint descriptor aligned to an exact `checkpoint_op` cutoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckpointRef {
    /// Monotonic manifest epoch.
    pub epoch: u64,
    /// Exact highest committed `op` included in this checkpoint.
    pub checkpoint_op: u64,
    /// Consensus view number of `checkpoint_op`.
    pub checkpoint_view: u64,
    /// Rolling `32`-byte state digest at `checkpoint_op`.
    pub state_digest: [u8; 32],
}

impl CheckpointRef {
    /// Extract a checkpoint descriptor from a verified [`keeldb_format::superblock::Superblock`].
    #[must_use]
    pub const fn from_superblock(sb: &keeldb_format::superblock::Superblock) -> Self {
        Self {
            epoch: sb.epoch,
            checkpoint_op: sb.checkpoint_op,
            checkpoint_view: sb.checkpoint_view,
            state_digest: sb.state_digest,
        }
    }
}

/// Linearizable read-authorization hook decoupled from read execution.
///
/// Stage 1 uses [`LocalReadBarrier`]. Stage 2 supplies a VSR primary lease or
/// commit barrier implementing this trait.
pub trait ReadBarrier {
    /// Return the highest `op` authorized for linearizable reads right now.
    fn authorized_read_op(&self, applied_op: u64) -> Option<u64>;
}

/// Single-node read barrier that authorizes reads up to `applied_op`.
#[derive(Debug, Clone, Copy, Default)]
pub struct LocalReadBarrier;

impl ReadBarrier for LocalReadBarrier {
    fn authorized_read_op(&self, applied_op: u64) -> Option<u64> {
        Some(applied_op)
    }
}

/// Deterministic, sans-I/O KV state machine driven by local WAL or VSR.
pub trait StateMachine {
    /// Error type returned on capacity exhaustion or storage corruption.
    type Error;

    /// Apply one committed command deterministically without wall-clock or random inputs.
    fn apply(
        &mut self,
        op: u64,
        view: u64,
        timestamp_ns: u64,
        cmd: Command<'_>,
    ) -> Result<ApplyOutcome, Self::Error>;

    /// Return the current rolling `32`-byte deterministic state digest.
    fn state_digest(&self) -> [u8; 32];

    /// Export a checkpoint descriptor closed at an exact `checkpoint_op`.
    fn export_checkpoint(&self) -> CheckpointRef;

    /// Install a verified checkpoint descriptor plus opaque `consensus_meta` bytes.
    fn install_checkpoint(
        &mut self,
        checkpoint: CheckpointRef,
        consensus_meta: &[u8],
    ) -> Result<(), Self::Error>;
}
