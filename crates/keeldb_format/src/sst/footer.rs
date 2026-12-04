// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! SST footer codec (`64` bytes) and zero-allocation bloom filter helpers.

use longshore_crc::crc64_nvme;

use crate::FormatError;

/// SST footer magic bytes (`"KSST"` in little-endian ASCII).
pub const SST_MAGIC: [u8; 4] = *b"KSST";
/// Current SST format version.
pub const SST_VERSION: u16 = 1;
/// Fixed SST footer size in bytes.
pub const SST_FOOTER_SIZE: usize = 64;

/// Fixed `64`-byte SST footer pointing to the packed index and bloom filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SstFooter {
    /// Deterministic SST identifier derived from the committed log.
    pub sst_id: u64,
    /// Byte offset of the packed index block.
    pub index_offset: u64,
    /// Byte length of the packed index block.
    pub index_len: u32,
    /// Byte offset of the bloom filter bytes.
    pub bloom_offset: u64,
    /// Byte length of the bloom filter bytes.
    pub bloom_len: u32,
    /// Number of hash probes (`k`) for the bloom filter.
    pub bloom_probes: u8,
    /// Highest committed `op` contained in this SST.
    pub max_op: u64,
    /// Total number of key-value entries in this SST.
    pub entry_count: u64,
}

impl SstFooter {
    /// Encode the footer into a `64`-byte buffer with CRC-64/NVME.
    pub fn encode(&self, dst: &mut [u8]) -> Result<(), FormatError> {
        if dst.len() < SST_FOOTER_SIZE {
            return Err(FormatError::BufferTooSmall {
                needed: SST_FOOTER_SIZE,
                available: dst.len(),
            });
        }
        dst[0..4].copy_from_slice(&SST_MAGIC);
        dst[4..6].copy_from_slice(&SST_VERSION.to_le_bytes());
        dst[6] = self.bloom_probes;
        dst[7] = 0;
        dst[8..16].copy_from_slice(&self.sst_id.to_le_bytes());
        dst[16..24].copy_from_slice(&self.index_offset.to_le_bytes());
        dst[24..28].copy_from_slice(&self.index_len.to_le_bytes());
        dst[28..32].copy_from_slice(&self.bloom_len.to_le_bytes());
        dst[32..40].copy_from_slice(&self.bloom_offset.to_le_bytes());
        dst[40..48].copy_from_slice(&self.max_op.to_le_bytes());
        dst[48..56].copy_from_slice(&self.entry_count.to_le_bytes());
        let crc = crc64_nvme(&dst[0..56]);
        dst[56..64].copy_from_slice(&crc.to_le_bytes());
        Ok(())
    }

    /// Decode and verify a `64`-byte SST footer.
    pub fn decode(src: &[u8]) -> Result<Self, FormatError> {
        if src.len() < SST_FOOTER_SIZE {
            return Err(FormatError::Truncated);
        }
        if src[0..4] != SST_MAGIC {
            return Err(FormatError::BadMagic);
        }
        let version = u16::from_le_bytes([src[4], src[5]]);
        if version != SST_VERSION {
            return Err(FormatError::UnsupportedVersion(version));
        }
        if src[7] != 0 {
            return Err(FormatError::InvalidLayout);
        }
        let crc = read_u64_le(&src[56..64]);
        if crc64_nvme(&src[0..56]) != crc {
            return Err(FormatError::BadChecksum);
        }
        Ok(Self {
            bloom_probes: src[6],
            sst_id: read_u64_le(&src[8..16]),
            index_offset: read_u64_le(&src[16..24]),
            index_len: read_u32_le(&src[24..28]),
            bloom_len: read_u32_le(&src[28..32]),
            bloom_offset: read_u64_le(&src[32..40]),
            max_op: read_u64_le(&src[40..48]),
            entry_count: read_u64_le(&src[48..56]),
        })
    }
}

/// Set bits for `key` inside a caller-owned bloom filter bitset using CRC-64/NVME double hashing.
pub fn bloom_insert(bits: &mut [u8], probes: u8, key: &[u8]) {
    if bits.is_empty() || probes == 0 {
        return;
    }
    let bit_count = (bits.len() as u64) * 8;
    let h = crc64_nvme(key);
    let h1 = h as u32 as u64;
    let h2 = ((h >> 32) as u32 as u64) | 1;
    for i in 0..u64::from(probes) {
        let idx = (h1.wrapping_add(i.wrapping_mul(h2)) % bit_count) as usize;
        bits[idx / 8] |= 1u8 << (idx % 8);
    }
}

/// Return true if `key` may exist in the bloom filter bitset (zero false negatives).
#[must_use]
pub fn bloom_may_contain(bits: &[u8], probes: u8, key: &[u8]) -> bool {
    if bits.is_empty() || probes == 0 {
        return true;
    }
    let bit_count = (bits.len() as u64) * 8;
    let h = crc64_nvme(key);
    let h1 = h as u32 as u64;
    let h2 = ((h >> 32) as u32 as u64) | 1;
    for i in 0..u64::from(probes) {
        let idx = (h1.wrapping_add(i.wrapping_mul(h2)) % bit_count) as usize;
        if bits[idx / 8] & (1u8 << (idx % 8)) == 0 {
            return false;
        }
    }
    true
}

fn read_u32_le(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn read_u64_le(bytes: &[u8]) -> u64 {
    u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ])
}
