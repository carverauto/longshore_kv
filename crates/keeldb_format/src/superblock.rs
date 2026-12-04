// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Dual-slot `SUPERBLOCK` (`4 KiB`) and VSR-ready manifest header codecs.

use longshore_crc::crc64_nvme;

use crate::{FormatError, SECTOR_SIZE};

/// Superblock magic bytes (`"KSUP"` in little-endian ASCII).
pub const SUPERBLOCK_MAGIC: [u8; 4] = *b"KSUP";
/// Current superblock format version.
pub const SUPERBLOCK_VERSION: u16 = 1;
/// Size of one superblock slot on disk (`4 KiB`, one `O_DIRECT` sector).
pub const SUPERBLOCK_SIZE: usize = SECTOR_SIZE;
/// Active byte prefix before zero padding and trailing CRC-64/NVME.
const SUPERBLOCK_PAYLOAD_LEN: usize = 80;

/// Sector-aligned superblock record pointing to the committed manifest and VSR checkpoint state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Superblock {
    /// Monotonic manifest epoch (`0` = uninitialized).
    pub epoch: u64,
    /// Exact committed log position (`checkpoint_op`) covered by this checkpoint.
    pub checkpoint_op: u64,
    /// Consensus view number of `checkpoint_op` (`0` in Stage 1, VSR view in Stage 2).
    pub checkpoint_view: u64,
    /// Deterministic manifest identifier.
    pub manifest_id: u64,
    /// Length in bytes of opaque `consensus_meta` stored in the manifest.
    pub consensus_meta_len: u32,
    /// Rolling `32`-byte state digest at `checkpoint_op`.
    pub state_digest: [u8; 32],
}

impl Superblock {
    /// Encode this superblock into a `4 KiB` zero-padded sector with trailing CRC-64/NVME.
    pub fn encode(&self, dst: &mut [u8]) -> Result<(), FormatError> {
        if dst.len() < SUPERBLOCK_SIZE {
            return Err(FormatError::BufferTooSmall {
                needed: SUPERBLOCK_SIZE,
                available: dst.len(),
            });
        }
        let sector = &mut dst[..SUPERBLOCK_SIZE];
        sector.fill(0);
        sector[0..4].copy_from_slice(&SUPERBLOCK_MAGIC);
        sector[4..6].copy_from_slice(&SUPERBLOCK_VERSION.to_le_bytes());
        sector[8..16].copy_from_slice(&self.epoch.to_le_bytes());
        sector[16..24].copy_from_slice(&self.checkpoint_op.to_le_bytes());
        sector[24..32].copy_from_slice(&self.checkpoint_view.to_le_bytes());
        sector[32..40].copy_from_slice(&self.manifest_id.to_le_bytes());
        sector[40..44].copy_from_slice(&self.consensus_meta_len.to_le_bytes());
        sector[48..SUPERBLOCK_PAYLOAD_LEN].copy_from_slice(&self.state_digest);

        let crc = crc64_nvme(&sector[..SUPERBLOCK_SIZE - 8]);
        sector[SUPERBLOCK_SIZE - 8..].copy_from_slice(&crc.to_le_bytes());
        Ok(())
    }

    /// Decode and verify a `4 KiB` superblock sector.
    pub fn decode(src: &[u8]) -> Result<Self, FormatError> {
        if src.len() < SUPERBLOCK_SIZE {
            return Err(FormatError::Truncated);
        }
        let sector = &src[..SUPERBLOCK_SIZE];
        if sector[0..4] != SUPERBLOCK_MAGIC {
            return Err(FormatError::BadMagic);
        }
        let version = u16::from_le_bytes([sector[4], sector[5]]);
        if version != SUPERBLOCK_VERSION {
            return Err(FormatError::UnsupportedVersion(version));
        }
        let expected_crc = read_u64_le(&sector[SUPERBLOCK_SIZE - 8..]);
        if crc64_nvme(&sector[..SUPERBLOCK_SIZE - 8]) != expected_crc {
            return Err(FormatError::BadChecksum);
        }
        if sector[6..8].iter().any(|&b| b != 0)
            || sector[44..48].iter().any(|&b| b != 0)
            || sector[SUPERBLOCK_PAYLOAD_LEN..SUPERBLOCK_SIZE - 8]
                .iter()
                .any(|&b| b != 0)
        {
            return Err(FormatError::InvalidLayout);
        }

        let mut state_digest = [0u8; 32];
        state_digest.copy_from_slice(&sector[48..SUPERBLOCK_PAYLOAD_LEN]);
        Ok(Self {
            epoch: read_u64_le(&sector[8..16]),
            checkpoint_op: read_u64_le(&sector[16..24]),
            checkpoint_view: read_u64_le(&sector[24..32]),
            manifest_id: read_u64_le(&sector[32..40]),
            consensus_meta_len: read_u32_le(&sector[40..44]),
            state_digest,
        })
    }
}

/// Which slot of the dual-slot `SUPERBLOCK` is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SuperblockSlot {
    /// First sector (`slot A`).
    A,
    /// Second sector (`slot B`).
    B,
}

impl SuperblockSlot {
    /// Return the alternating slot to overwrite on the next manifest commit.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }
}

/// Select the newest valid superblock across dual slots `A` and `B`.
///
/// Falls back to the intact slot when a crash leaves the newer slot torn.
pub fn select_active_superblock(
    slot_a: &[u8],
    slot_b: &[u8],
) -> Result<(SuperblockSlot, Superblock), FormatError> {
    let a = Superblock::decode(slot_a);
    let b = Superblock::decode(slot_b);
    match (a, b) {
        (Ok(sa), Ok(sb)) => {
            #[cfg(keeldb_mutant = "superblock_pick_older_epoch")]
            let pick_a = sa.epoch <= sb.epoch;
            #[cfg(not(keeldb_mutant = "superblock_pick_older_epoch"))]
            let pick_a = sa.epoch >= sb.epoch;

            if pick_a {
                Ok((SuperblockSlot::A, sa))
            } else {
                Ok((SuperblockSlot::B, sb))
            }
        }
        (Ok(sa), Err(_)) => Ok((SuperblockSlot::A, sa)),
        (Err(_), Ok(sb)) => Ok((SuperblockSlot::B, sb)),
        (Err(e), Err(_)) => Err(e),
    }
}

fn read_u32_le(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn read_u64_le(bytes: &[u8]) -> u64 {
    u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ])
}
