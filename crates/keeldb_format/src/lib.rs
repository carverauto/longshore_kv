// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Zero-allocation on-disk and S3 binary codecs for KeelDB.
//!
//! Every codec writes into caller-owned slices and decodes zero-copy views
//! protected by `longshore_crc` CRC-64/NVME checksums.

pub mod sst;
pub mod superblock;
pub mod wal;

/// `O_DIRECT` alignment boundary in bytes (`4 KiB`).
pub const SECTOR_SIZE: usize = 4096;

/// Errors returned while encoding or decoding KeelDB binary records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatError {
    /// Destination buffer is smaller than the required encoded length.
    BufferTooSmall {
        /// Minimum required capacity in bytes.
        needed: usize,
        /// Provided capacity in bytes.
        available: usize,
    },
    /// Input slice is shorter than the fixed structure header or declared size.
    Truncated,
    /// Magic bytes do not match the expected KeelDB format marker.
    BadMagic,
    /// Format version is unsupported by this binary.
    UnsupportedVersion(u16),
    /// Checksum verification failed (torn write or bit flip).
    BadChecksum,
    /// WAL `prev_checksum` or monotonic `lsn` chain broke before the tail.
    BrokenChain,
    /// Input length or field value overflows bounds or violates alignment.
    InvalidLayout,
    /// Keys inserted into an SST block were not strictly ascending.
    KeysNotSorted,
}

/// Round `len` up to the next multiple of `SECTOR_SIZE`, returning `None` on overflow.
#[must_use]
pub const fn align_up_sector(len: usize) -> Option<usize> {
    let rem = len % SECTOR_SIZE;
    if rem == 0 {
        Some(len)
    } else {
        len.checked_add(SECTOR_SIZE - rem)
    }
}
