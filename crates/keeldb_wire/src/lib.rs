// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Zero-allocation binary wire frame header codec for KeelDB over `longshore_tcp`.

use longshore_crc::crc32c;

/// Wire frame magic bytes (`0x4B44` = `"KD"`).
pub const WIRE_MAGIC: u16 = 0x4B44;
/// Current binary wire protocol version.
pub const WIRE_VERSION: u8 = 1;
/// Fixed binary wire frame header size in bytes.
pub const FRAME_HEADER_SIZE: usize = 24;

/// Binary wire operation codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum OpCode {
    /// Point key lookup.
    Get = 1,
    /// Put key and value.
    Put = 2,
    /// Delete key.
    Delete = 3,
    /// Atomic write batch.
    Batch = 4,
    /// Compare-and-swap mutation.
    Cas = 5,
    /// Bounded key-range scan.
    Scan = 6,
    /// Trigger or query a checkpoint.
    Checkpoint = 7,
    /// Health and deterministic shard-map query.
    Health = 8,
}

impl OpCode {
    /// Decode a raw byte into an [`OpCode`].
    pub const fn from_u8(raw: u8) -> Result<Self, WireError> {
        match raw {
            1 => Ok(Self::Get),
            2 => Ok(Self::Put),
            3 => Ok(Self::Delete),
            4 => Ok(Self::Batch),
            5 => Ok(Self::Cas),
            6 => Ok(Self::Scan),
            7 => Ok(Self::Checkpoint),
            8 => Ok(Self::Health),
            _ => Err(WireError::UnknownOp(raw)),
        }
    }
}

/// Errors returned while decoding or encoding binary wire headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireError {
    /// Buffer is smaller than [`FRAME_HEADER_SIZE`].
    BufferTooSmall,
    /// Frame magic bytes do not match [`WIRE_MAGIC`].
    BadMagic,
    /// Wire protocol version is unsupported.
    UnsupportedVersion(u8),
    /// Operation code is unknown.
    UnknownOp(u8),
    /// Reserved header bytes are non-zero.
    InvalidReserved,
    /// Header CRC-32C check failed.
    BadChecksum,
    /// Declared body length exceeds the configured maximum.
    BodyTooLarge {
        /// Body size declared in the frame header.
        declared: u32,
        /// Configured ceiling.
        max: u32,
    },
}

/// Fixed `24`-byte binary wire frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    /// Operation code.
    pub op: OpCode,
    /// Operation flags.
    pub flags: u16,
    /// Client-assigned correlation identifier for pipelining.
    pub request_id: u64,
    /// Body length in bytes following this header.
    pub body_len: u32,
}

impl FrameHeader {
    /// Encode this header with CRC-32C into `dst` (at least `24` bytes).
    pub fn encode(&self, dst: &mut [u8]) -> Result<(), WireError> {
        if dst.len() < FRAME_HEADER_SIZE {
            return Err(WireError::BufferTooSmall);
        }
        dst[0..2].copy_from_slice(&WIRE_MAGIC.to_le_bytes());
        dst[2] = WIRE_VERSION;
        dst[3] = self.op as u8;
        dst[4..6].copy_from_slice(&self.flags.to_le_bytes());
        dst[6..8].fill(0);
        dst[8..16].copy_from_slice(&self.request_id.to_le_bytes());
        dst[16..20].copy_from_slice(&self.body_len.to_le_bytes());
        let crc = crc32c(&dst[0..20]);
        dst[20..24].copy_from_slice(&crc.to_le_bytes());
        Ok(())
    }

    /// Decode and validate a `24`-byte frame header against `max_body_len`.
    pub fn decode(src: &[u8], max_body_len: u32) -> Result<Self, WireError> {
        if src.len() < FRAME_HEADER_SIZE {
            return Err(WireError::BufferTooSmall);
        }
        let magic = u16::from_le_bytes([src[0], src[1]]);
        if magic != WIRE_MAGIC {
            return Err(WireError::BadMagic);
        }
        let version = src[2];
        if version != WIRE_VERSION {
            return Err(WireError::UnsupportedVersion(version));
        }
        let expected_crc = u32::from_le_bytes([src[20], src[21], src[22], src[23]]);
        if crc32c(&src[0..20]) != expected_crc {
            return Err(WireError::BadChecksum);
        }
        if src[6] != 0 || src[7] != 0 {
            return Err(WireError::InvalidReserved);
        }
        let op = OpCode::from_u8(src[3])?;
        let flags = u16::from_le_bytes([src[4], src[5]]);
        let request_id = u64::from_le_bytes([
            src[8], src[9], src[10], src[11], src[12], src[13], src[14], src[15],
        ]);
        let body_len = u32::from_le_bytes([src[16], src[17], src[18], src[19]]);
        if body_len > max_body_len {
            return Err(WireError::BodyTooLarge {
                declared: body_len,
                max: max_body_len,
            });
        }
        Ok(Self {
            op,
            flags,
            request_id,
            body_len,
        })
    }
}
