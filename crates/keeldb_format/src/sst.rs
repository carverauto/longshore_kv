// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Immutable single-footer SST block, bloom filter, and footer codecs.

mod footer;

pub use footer::{
    bloom_insert, bloom_may_contain, SstFooter, SST_FOOTER_SIZE, SST_MAGIC, SST_VERSION,
};

use longshore_crc::crc64_nvme;

use crate::FormatError;

/// Number of entries between restart points inside a data block.
pub const RESTART_INTERVAL: usize = 16;
/// Trailing CRC-64/NVME checksum size on every SST data block.
pub const BLOCK_CRC_SIZE: usize = 8;
/// Entry header size (`shared_len: u32`, `unshared_len: u32`, `val_len: u32`, `op: u64`, `flags: u8`).
const ENTRY_HEADER_SIZE: usize = 21;

/// Flag marking a tombstone (key deletion) in an SST entry.
pub const ENTRY_FLAG_TOMBSTONE: u8 = 1;

/// Value returned by [`SstBlock::get`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockValue<'a> {
    /// Committed operation version stamp.
    pub op: u64,
    /// Value bytes (empty when `tombstone` is true).
    pub value: &'a [u8],
    /// True when this entry deletes the key.
    pub tombstone: bool,
}

/// Decoded zero-copy entry inside an SST data block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockEntry<'a> {
    /// Bytes shared with the preceding key (`0` at restart points).
    pub shared_len: usize,
    /// Non-shared suffix of this key.
    pub suffix: &'a [u8],
    /// Value bytes (empty when `tombstone` is true).
    pub value: &'a [u8],
    /// Committed operation version stamp.
    pub op: u64,
    /// True when this entry deletes the key.
    pub tombstone: bool,
}

/// Zero-allocation SST data block encoder writing directly into a caller buffer.
pub struct SstBlockEncoder<'a, const MAX_RESTARTS: usize> {
    buf: &'a mut [u8],
    pos: usize,
    entry_count: usize,
    restarts: [u32; MAX_RESTARTS],
    restart_count: usize,
    last_key_len: usize,
    last_key_scratch: &'a mut [u8],
}

impl<'a, const MAX_RESTARTS: usize> SstBlockEncoder<'a, MAX_RESTARTS> {
    /// Create a new block encoder writing into `buf`, using `key_scratch` to hold the prior key.
    pub fn new(buf: &'a mut [u8], key_scratch: &'a mut [u8]) -> Result<Self, FormatError> {
        if buf.len() < BLOCK_CRC_SIZE + 4 {
            return Err(FormatError::BufferTooSmall {
                needed: BLOCK_CRC_SIZE + 4,
                available: buf.len(),
            });
        }
        Ok(Self {
            buf,
            pos: 0,
            entry_count: 0,
            restarts: [0; MAX_RESTARTS],
            restart_count: 0,
            last_key_len: 0,
            last_key_scratch: key_scratch,
        })
    }

    /// Append one strictly ascending key-value entry to the block.
    pub fn push(
        &mut self,
        key: &[u8],
        value: &[u8],
        op: u64,
        tombstone: bool,
    ) -> Result<(), FormatError> {
        if key.len() > self.last_key_scratch.len() {
            return Err(FormatError::BufferTooSmall {
                needed: key.len(),
                available: self.last_key_scratch.len(),
            });
        }
        if self.entry_count > 0 && key <= &self.last_key_scratch[..self.last_key_len] {
            return Err(FormatError::KeysNotSorted);
        }

        let is_restart = self.entry_count.is_multiple_of(RESTART_INTERVAL);
        let shared = if is_restart {
            if self.restart_count >= MAX_RESTARTS {
                return Err(FormatError::InvalidLayout);
            }
            0
        } else {
            common_prefix_len(&self.last_key_scratch[..self.last_key_len], key)
        };

        let suffix = &key[shared..];
        let next_restarts = self.restart_count + usize::from(is_restart);
        let trailer = next_restarts
            .checked_mul(4)
            .and_then(|n| n.checked_add(4 + BLOCK_CRC_SIZE))
            .ok_or(FormatError::InvalidLayout)?;
        let entry_bytes = ENTRY_HEADER_SIZE
            .checked_add(suffix.len())
            .and_then(|n| n.checked_add(value.len()))
            .ok_or(FormatError::InvalidLayout)?;
        let needed = self
            .pos
            .checked_add(entry_bytes)
            .and_then(|n| n.checked_add(trailer))
            .ok_or(FormatError::InvalidLayout)?;
        if needed > self.buf.len() {
            return Err(FormatError::BufferTooSmall {
                needed,
                available: self.buf.len(),
            });
        }

        if is_restart {
            let restart_off = u32::try_from(self.pos).map_err(|_| FormatError::InvalidLayout)?;
            self.restarts[self.restart_count] = restart_off;
            self.restart_count += 1;
        }

        self.write_entry(shared, suffix, value, op, tombstone)?;
        self.last_key_scratch[..key.len()].copy_from_slice(key);
        self.last_key_len = key.len();
        self.entry_count += 1;
        Ok(())
    }

    fn write_entry(
        &mut self,
        shared: usize,
        suffix: &[u8],
        value: &[u8],
        op: u64,
        tombstone: bool,
    ) -> Result<(), FormatError> {
        let shared_u32 = u32::try_from(shared).map_err(|_| FormatError::InvalidLayout)?;
        let suffix_u32 = u32::try_from(suffix.len()).map_err(|_| FormatError::InvalidLayout)?;
        let val_u32 = u32::try_from(value.len()).map_err(|_| FormatError::InvalidLayout)?;
        let flags = if tombstone { ENTRY_FLAG_TOMBSTONE } else { 0 };

        let p = self.pos;
        self.buf[p..p + 4].copy_from_slice(&shared_u32.to_le_bytes());
        self.buf[p + 4..p + 8].copy_from_slice(&suffix_u32.to_le_bytes());
        self.buf[p + 8..p + 12].copy_from_slice(&val_u32.to_le_bytes());
        self.buf[p + 12..p + 20].copy_from_slice(&op.to_le_bytes());
        self.buf[p + 20] = flags;
        let k_start = p + ENTRY_HEADER_SIZE;
        let v_start = k_start + suffix.len();
        let end = v_start + value.len();
        self.buf[k_start..v_start].copy_from_slice(suffix);
        self.buf[v_start..end].copy_from_slice(value);
        self.pos = end;
        Ok(())
    }

    /// Finalize the restart array and trailing CRC-64/NVME, returning total encoded length.
    pub fn finish(self) -> Result<usize, FormatError> {
        let mut p = self.pos;
        for &offset in &self.restarts[..self.restart_count] {
            self.buf[p..p + 4].copy_from_slice(&offset.to_le_bytes());
            p += 4;
        }
        let count_u32 =
            u32::try_from(self.restart_count).map_err(|_| FormatError::InvalidLayout)?;
        self.buf[p..p + 4].copy_from_slice(&count_u32.to_le_bytes());
        p += 4;

        let crc = crc64_nvme(&self.buf[..p]);
        self.buf[p..p + BLOCK_CRC_SIZE].copy_from_slice(&crc.to_le_bytes());
        Ok(p + BLOCK_CRC_SIZE)
    }
}

/// Verified SST data block reader with zero heap allocation.
#[derive(Debug, Clone, Copy)]
pub struct SstBlock<'a> {
    entries: &'a [u8],
    restarts_bytes: &'a [u8],
    restart_count: usize,
}

impl<'a> SstBlock<'a> {
    /// Verify block CRC-64/NVME and trailer layout.
    pub fn parse(raw: &'a [u8]) -> Result<Self, FormatError> {
        if raw.len() < BLOCK_CRC_SIZE + 4 {
            return Err(FormatError::Truncated);
        }
        let body_end = raw.len() - BLOCK_CRC_SIZE;
        let expected_crc = read_u64_le(&raw[body_end..]);
        if crc64_nvme(&raw[..body_end]) != expected_crc {
            return Err(FormatError::BadChecksum);
        }

        let count_off = body_end - 4;
        let restart_count = usize::try_from(read_u32_le(&raw[count_off..body_end]))
            .map_err(|_| FormatError::InvalidLayout)?;
        let restarts_len = restart_count
            .checked_mul(4)
            .ok_or(FormatError::InvalidLayout)?;
        if restarts_len > count_off {
            return Err(FormatError::InvalidLayout);
        }
        let entries_end = count_off - restarts_len;
        let restarts_bytes = &raw[entries_end..count_off];

        // Validate monotonic in-bounds restart offsets.
        let mut prev = None;
        for chunk in restarts_bytes.as_chunks::<4>().0 {
            let off = usize::try_from(u32::from_le_bytes(*chunk))
                .map_err(|_| FormatError::InvalidLayout)?;
            if off >= entries_end {
                return Err(FormatError::InvalidLayout);
            }
            if let Some(p) = prev {
                if off <= p {
                    return Err(FormatError::InvalidLayout);
                }
            }
            prev = Some(off);
        }

        Ok(Self {
            entries: &raw[..entries_end],
            restarts_bytes,
            restart_count,
        })
    }

    /// Number of restart points recorded in this block.
    #[must_use]
    pub const fn restart_count(&self) -> usize {
        self.restart_count
    }

    /// Return a sequential iterator over raw entries in this block.
    #[must_use]
    pub const fn iter(&self) -> SstBlockIter<'a> {
        SstBlockIter {
            entries: self.entries,
            pos: 0,
        }
    }

    /// Look up `target` using caller-owned `key_buf` for prefix reconstruction.
    pub fn get(
        &self,
        target: &[u8],
        key_buf: &mut [u8],
    ) -> Result<Option<BlockValue<'a>>, FormatError> {
        let mut iter = self.iter();
        let mut key_len = 0usize;
        while let Some(entry) = iter.next_entry()? {
            if entry.shared_len > key_len {
                return Err(FormatError::InvalidLayout);
            }
            let full_len = entry
                .shared_len
                .checked_add(entry.suffix.len())
                .ok_or(FormatError::InvalidLayout)?;
            if full_len > key_buf.len() {
                return Err(FormatError::BufferTooSmall {
                    needed: full_len,
                    available: key_buf.len(),
                });
            }
            key_buf[entry.shared_len..full_len].copy_from_slice(entry.suffix);
            key_len = full_len;
            match key_buf[..key_len].cmp(target) {
                core::cmp::Ordering::Less => {}
                core::cmp::Ordering::Equal => {
                    return Ok(Some(BlockValue {
                        op: entry.op,
                        value: entry.value,
                        tombstone: entry.tombstone,
                    }));
                }
                core::cmp::Ordering::Greater => return Ok(None),
            }
        }
        Ok(None)
    }

    /// Read restart offset `idx`.
    #[must_use]
    pub fn restart_offset(&self, idx: usize) -> Option<u32> {
        let start = idx.checked_mul(4)?;
        let slice = self.restarts_bytes.get(start..start + 4)?;
        Some(read_u32_le(slice))
    }
}

/// Zero-copy sequential cursor over an `SstBlock`.
#[derive(Debug, Clone, Copy)]
pub struct SstBlockIter<'a> {
    entries: &'a [u8],
    pos: usize,
}

impl<'a> SstBlockIter<'a> {
    /// Decode the next entry, returning `Ok(None)` at the end of the block.
    pub fn next_entry(&mut self) -> Result<Option<BlockEntry<'a>>, FormatError> {
        if self.pos == self.entries.len() {
            return Ok(None);
        }
        let rem = self.entries.len() - self.pos;
        if rem < ENTRY_HEADER_SIZE {
            return Err(FormatError::Truncated);
        }
        let p = self.pos;
        let shared_len = usize::try_from(read_u32_le(&self.entries[p..p + 4]))
            .map_err(|_| FormatError::InvalidLayout)?;
        let suffix_len = usize::try_from(read_u32_le(&self.entries[p + 4..p + 8]))
            .map_err(|_| FormatError::InvalidLayout)?;
        let val_len = usize::try_from(read_u32_le(&self.entries[p + 8..p + 12]))
            .map_err(|_| FormatError::InvalidLayout)?;
        let op = read_u64_le(&self.entries[p + 12..p + 20]);
        let flags = self.entries[p + 20];
        if flags & !ENTRY_FLAG_TOMBSTONE != 0 {
            return Err(FormatError::InvalidLayout);
        }
        let k_start = p + ENTRY_HEADER_SIZE;
        let v_start = k_start
            .checked_add(suffix_len)
            .ok_or(FormatError::InvalidLayout)?;
        let end = v_start
            .checked_add(val_len)
            .ok_or(FormatError::InvalidLayout)?;
        if end > self.entries.len() {
            return Err(FormatError::Truncated);
        }
        self.pos = end;
        Ok(Some(BlockEntry {
            shared_len,
            suffix: &self.entries[k_start..v_start],
            value: &self.entries[v_start..end],
            op,
            tombstone: flags & ENTRY_FLAG_TOMBSTONE != 0,
        }))
    }
}

fn common_prefix_len(a: &[u8], b: &[u8]) -> usize {
    a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count()
}

fn read_u32_le(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn read_u64_le(bytes: &[u8]) -> u64 {
    u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ])
}
