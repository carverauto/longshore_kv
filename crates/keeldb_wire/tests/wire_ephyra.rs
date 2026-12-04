// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Ephyra property tests and `alloc_guard` check for `keeldb_wire`.

use ephyra::{check, check_generator, check_shrinker, Config, GenExt, Source};
use keeldb_wire::{FrameHeader, OpCode, WireError, FRAME_HEADER_SIZE};
use longshore_common::io::alloc_guard::{sealed, Guard};

#[global_allocator]
static ALLOC: Guard = Guard;

const ALL_OPS: [OpCode; 8] = [
    OpCode::Get,
    OpCode::Put,
    OpCode::Delete,
    OpCode::Batch,
    OpCode::Cas,
    OpCode::Scan,
    OpCode::Checkpoint,
    OpCode::Health,
];

fn header_gen() -> impl ephyra::Gen<Value = FrameHeader> {
    (|src: &mut Source| {
        let op = ALL_OPS[src.int(0usize..ALL_OPS.len())];
        let flags = src.int(0u16..=u16::MAX);
        let request_id = src.int(0u64..=u64::MAX);
        let body_len = src.int(0u32..=(1024 * 1024));
        FrameHeader {
            op,
            flags,
            request_id,
            body_len,
        }
    })
    .with_shrink(shrink_header)
}

#[ephyra::shrinker]
fn shrink_header(h: &FrameHeader) -> Vec<FrameHeader> {
    let mut out = Vec::new();
    if h.flags != 0 {
        out.push(FrameHeader { flags: 0, ..*h });
    }
    if h.request_id != 0 {
        out.push(FrameHeader {
            request_id: h.request_id / 2,
            ..*h
        });
    }
    if h.body_len != 0 {
        out.push(FrameHeader {
            body_len: h.body_len / 2,
            ..*h
        });
    }
    out
}

fn header_support(h: &FrameHeader) -> bool {
    h.body_len <= 1024 * 1024
}

fn header_size(h: &FrameHeader) -> u64 {
    u64::from(h.flags)
        .saturating_add(h.request_id)
        .saturating_add(u64::from(h.body_len))
}

#[test]
fn verify_wire_header_generator_and_shrinker() {
    let cfg = Config::default().tests(300).no_regressions();
    let gen_rep = check_generator(&cfg, header_gen(), header_support);
    assert!(gen_rep.passed(), "generator failed: {gen_rep}");
    let shrink_rep = check_shrinker(&cfg, header_gen(), header_support, header_size);
    assert!(shrink_rep.passed(), "shrinker failed: {shrink_rep}");
}

#[test]
fn wire_header_round_trips_zero_alloc_and_catches_bit_flips() {
    let cfg = Config::default()
        .tests(1000)
        .name("wire_header_round_trip")
        .no_regressions();
    let report = check(&cfg, header_gen(), |hdr: FrameHeader| {
        let mut buf = [0u8; FRAME_HEADER_SIZE];
        sealed(|| {
            hdr.encode(&mut buf).unwrap();
            let decoded = FrameHeader::decode(&buf, 1024 * 1024).unwrap();
            assert_eq!(decoded, hdr);
            if hdr.body_len > 0 {
                assert_eq!(
                    FrameHeader::decode(&buf, hdr.body_len - 1).err(),
                    Some(WireError::BodyTooLarge {
                        declared: hdr.body_len,
                        max: hdr.body_len - 1,
                    })
                );
            }
        });
        for byte_idx in 0..FRAME_HEADER_SIZE {
            let mut corrupted = buf;
            corrupted[byte_idx] ^= 0x01;
            assert!(FrameHeader::decode(&corrupted, 1024 * 1024).is_err());
        }
    });
    assert!(report.passed(), "wire_header_round_trip failed: {report}");
}

#[ephyra::test(tests = 400)]
fn arbitrary_bytes_never_panic_wire_decode(raw: Vec<u8>, max_body: u32) {
    let _ = FrameHeader::decode(&raw, max_body);
}
