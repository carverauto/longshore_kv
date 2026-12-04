// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Sector-aligned (`4 KiB`) WAL frame codec with chained CRC-64/NVME integrity.

use longshore_crc::crc64_nvme;

use crate::{align_up_sector, FormatError, SECTOR_SIZE};

/// WAL frame magic bytes (`"KWAL"` in little-endian ASCII).
pub const WAL_MAGIC: [u8; 4] = *b"KWAL";
/// Current WAL frame format version.
pub const WAL_VERSION: u16 = 1;
/// Fixed WAL frame header size in bytes.
pub const WAL_HEADER_SIZE: usize = 64;

/// Fixed `64`-byte WAL frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalHeader {
    /// Format version.
    pub version: u16,
    /// Frame flags (reserved for batch/checkpoint markers).
    pub flags: u16,
    /// Monotonic committed operation index (`lsn`).
    pub lsn: u64,
    /// Consensus view number (`0` in Stage 1, VSR view in Stage 2).
    pub view: u64,
    /// `header_crc64` of the immediately preceding WAL frame (`0` for genesis).
    pub prev_checksum: u64,
    /// Payload length in bytes (excluding header and sector padding).
    pub payload_len: u32,
    /// CRC-64/NVME over the payload bytes.
    pub payload_crc64: u64,
    /// CRC-64/NVME over header bytes `[0..56]`.
    pub header_crc64: u64,
}

/// Decoded zero-copy WAL frame view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalFrame<'a> {
    /// Validated frame header.
    pub header: WalHeader,
    /// Validated payload bytes.
    pub payload: &'a [u8],
    /// Total aligned byte span consumed in the WAL segment.
    pub aligned_len: usize,
}

/// Result of scanning a WAL segment from a starting anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalScanSummary {
    /// Number of valid consecutive frames replayed.
    pub valid_frames: usize,
    /// Byte offset where the next WAL frame should be written.
    pub next_offset: usize,
    /// Highest valid `lsn` replayed (or initial anchor if zero frames).
    pub last_lsn: u64,
    /// `header_crc64` of the last valid frame (or initial anchor if zero frames).
    pub last_checksum: u64,
    /// Whether scanning stopped at an incomplete/torn tail frame.
    pub truncated_tail: bool,
}

/// Compute the `4 KiB`-aligned byte length required to encode `payload_len` bytes.
#[must_use]
pub fn wal_frame_aligned_len(payload_len: usize) -> Option<usize> {
    let raw = WAL_HEADER_SIZE.checked_add(payload_len)?;
    align_up_sector(raw)
}

/// Encode a WAL frame into `dst`, zero-filling sector padding.
///
/// Returns `(aligned_len, header_crc64)` on success.
pub fn encode_wal_frame(
    lsn: u64,
    view: u64,
    prev_checksum: u64,
    flags: u16,
    payload: &[u8],
    dst: &mut [u8],
) -> Result<(usize, u64), FormatError> {
    let payload_len = u32::try_from(payload.len()).map_err(|_| FormatError::InvalidLayout)?;
    let aligned_len = wal_frame_aligned_len(payload.len()).ok_or(FormatError::InvalidLayout)?;
    if dst.len() < aligned_len {
        return Err(FormatError::BufferTooSmall {
            needed: aligned_len,
            available: dst.len(),
        });
    }

    let payload_crc64 = crc64_nvme(payload);
    dst[0..4].copy_from_slice(&WAL_MAGIC);
    dst[4..6].copy_from_slice(&WAL_VERSION.to_le_bytes());
    dst[6..8].copy_from_slice(&flags.to_le_bytes());
    dst[8..16].copy_from_slice(&lsn.to_le_bytes());
    dst[16..24].copy_from_slice(&view.to_le_bytes());
    dst[24..32].copy_from_slice(&prev_checksum.to_le_bytes());
    dst[32..36].copy_from_slice(&payload_len.to_le_bytes());
    dst[36..48].fill(0);
    dst[48..56].copy_from_slice(&payload_crc64.to_le_bytes());

    let header_crc64 = crc64_nvme(&dst[0..56]);
    dst[56..64].copy_from_slice(&header_crc64.to_le_bytes());

    let payload_end = WAL_HEADER_SIZE + payload.len();
    dst[WAL_HEADER_SIZE..payload_end].copy_from_slice(payload);
    dst[payload_end..aligned_len].fill(0);

    Ok((aligned_len, header_crc64))
}

/// Decode and verify a single WAL frame at the start of `src`.
pub fn decode_wal_frame(src: &[u8]) -> Result<WalFrame<'_>, FormatError> {
    if src.len() < WAL_HEADER_SIZE {
        return Err(FormatError::Truncated);
    }
    if src[0..4] != WAL_MAGIC {
        return Err(FormatError::BadMagic);
    }
    let version = u16::from_le_bytes([src[4], src[5]]);
    if version != WAL_VERSION {
        return Err(FormatError::UnsupportedVersion(version));
    }
    if src[36..48].iter().any(|&b| b != 0) {
        return Err(FormatError::InvalidLayout);
    }

    let header_crc64 = read_u64_le(&src[56..64]);
    if crc64_nvme(&src[0..56]) != header_crc64 {
        return Err(FormatError::BadChecksum);
    }

    let payload_len = read_u32_le(&src[32..36]);
    let payload_usize = usize::try_from(payload_len).map_err(|_| FormatError::InvalidLayout)?;
    let aligned_len = wal_frame_aligned_len(payload_usize).ok_or(FormatError::InvalidLayout)?;
    if src.len() < aligned_len {
        return Err(FormatError::Truncated);
    }

    let payload_end = WAL_HEADER_SIZE + payload_usize;
    let payload = &src[WAL_HEADER_SIZE..payload_end];
    let payload_crc64 = read_u64_le(&src[48..56]);
    if crc64_nvme(payload) != payload_crc64 {
        return Err(FormatError::BadChecksum);
    }

    let header = WalHeader {
        version,
        flags: u16::from_le_bytes([src[6], src[7]]),
        lsn: read_u64_le(&src[8..16]),
        view: read_u64_le(&src[16..24]),
        prev_checksum: read_u64_le(&src[24..32]),
        payload_len,
        payload_crc64,
        header_crc64,
    };
    Ok(WalFrame {
        header,
        payload,
        aligned_len,
    })
}

/// Scan a sector-aligned WAL segment, distinguishing a torn tail from mid-log corruption.
///
/// Calls `on_frame` for each valid consecutive frame in order.
pub fn scan_wal_segment<'a, F>(
    segment: &'a [u8],
    anchor_lsn: u64,
    anchor_checksum: u64,
    mut on_frame: F,
) -> Result<WalScanSummary, FormatError>
where
    F: FnMut(WalFrame<'a>),
{
    if !segment.len().is_multiple_of(SECTOR_SIZE) {
        return Err(FormatError::InvalidLayout);
    }

    let mut offset = 0usize;
    let mut valid_frames = 0usize;
    let mut last_lsn = anchor_lsn;
    let mut last_checksum = anchor_checksum;

    while offset < segment.len() {
        let rest = &segment[offset..];
        if rest[0..WAL_HEADER_SIZE].iter().all(|&b| b == 0) {
            return verify_zero_tail(segment, offset, valid_frames, last_lsn, last_checksum);
        }

        match decode_wal_frame(rest) {
            Ok(frame) => {
                if !chain_matches(frame.header, last_lsn, last_checksum) {
                    return Err(FormatError::BrokenChain);
                }
                last_lsn = frame.header.lsn;
                last_checksum = frame.header.header_crc64;
                offset += frame.aligned_len;
                valid_frames += 1;
                on_frame(frame);
            }
            Err(_) => {
                if has_valid_newer_frame(segment, offset + SECTOR_SIZE, last_lsn) {
                    return Err(FormatError::BadChecksum);
                }
                return Ok(WalScanSummary {
                    valid_frames,
                    next_offset: offset,
                    last_lsn,
                    last_checksum,
                    truncated_tail: true,
                });
            }
        }
    }

    Ok(WalScanSummary {
        valid_frames,
        next_offset: offset,
        last_lsn,
        last_checksum,
        truncated_tail: false,
    })
}

fn verify_zero_tail(
    segment: &[u8],
    offset: usize,
    valid_frames: usize,
    last_lsn: u64,
    last_checksum: u64,
) -> Result<WalScanSummary, FormatError> {
    if has_valid_newer_frame(segment, offset + SECTOR_SIZE, last_lsn) {
        return Err(FormatError::BrokenChain);
    }
    Ok(WalScanSummary {
        valid_frames,
        next_offset: offset,
        last_lsn,
        last_checksum,
        truncated_tail: false,
    })
}

fn chain_matches(header: WalHeader, last_lsn: u64, last_checksum: u64) -> bool {
    let lsn_ok = last_lsn
        .checked_add(1)
        .is_some_and(|expected| header.lsn == expected);
    #[cfg(keeldb_mutant = "wal_skip_prev_checksum")]
    let checksum_ok = true;
    #[cfg(not(keeldb_mutant = "wal_skip_prev_checksum"))]
    let checksum_ok = header.prev_checksum == last_checksum;
    lsn_ok && checksum_ok
}

fn has_valid_newer_frame(segment: &[u8], mut probe: usize, last_lsn: u64) -> bool {
    while probe < segment.len() {
        if let Ok(frame) = decode_wal_frame(&segment[probe..]) {
            if frame.header.lsn > last_lsn {
                return true;
            }
        }
        probe += SECTOR_SIZE;
    }
    false
}

fn read_u32_le(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn read_u64_le(bytes: &[u8]) -> u64 {
    u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ])
}
