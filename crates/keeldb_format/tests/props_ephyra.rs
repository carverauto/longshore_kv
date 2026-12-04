// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Ephyra property tests for `keeldb_format` (WAL, SST, bloom filter, superblock).

use std::collections::BTreeMap;

use ephyra::{check, check_generator, check_shrinker, Config, GenExt, Source};
use keeldb_format::sst::{
    bloom_insert, bloom_may_contain, BlockValue, SstBlock, SstBlockEncoder, SstFooter,
    SST_FOOTER_SIZE,
};
use keeldb_format::superblock::{
    select_active_superblock, Superblock, SuperblockSlot, SUPERBLOCK_SIZE,
};
use keeldb_format::wal::{
    decode_wal_frame, encode_wal_frame, scan_wal_segment, wal_frame_aligned_len, WAL_HEADER_SIZE,
};
use keeldb_format::{FormatError, SECTOR_SIZE};

#[derive(Debug, Clone, PartialEq, Eq)]
struct EntrySpec {
    key: Vec<u8>,
    value: Vec<u8>,
    op: u64,
    tombstone: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SortedEntries(Vec<EntrySpec>);

fn sorted_entries_gen() -> impl ephyra::Gen<Value = SortedEntries> {
    (|src: &mut Source| {
        let count = src.int(0usize..=48);
        let shared_prefix_len = src.int(0usize..=8);
        let mut prefix = vec![0u8; shared_prefix_len];
        for b in &mut prefix {
            *b = src.int(b'a'..=b'z');
        }
        let mut map = BTreeMap::new();
        for _ in 0..count {
            let suffix_len = src.int(1usize..=24);
            let mut key = if src.bool_with(0.65) {
                prefix.clone()
            } else {
                Vec::new()
            };
            for _ in 0..suffix_len {
                key.push(src.int(0u8..=255));
            }
            let tombstone = src.bool_with(0.2);
            let val_len = if tombstone { 0 } else { src.int(0usize..=64) };
            let mut value = vec![0u8; val_len];
            for b in &mut value {
                *b = src.int(0u8..=255);
            }
            let op = src.int(1u64..=10_000);
            let _ = map.insert(key, (value, op, tombstone));
        }
        let entries = map
            .into_iter()
            .map(|(key, (value, op, tombstone))| EntrySpec {
                key,
                value,
                op,
                tombstone,
            })
            .collect();
        SortedEntries(entries)
    })
    .with_shrink(shrink_sorted_entries)
}

#[ephyra::shrinker]
fn shrink_sorted_entries(se: &SortedEntries) -> Vec<SortedEntries> {
    let mut out = Vec::new();
    let items = &se.0;
    if !items.is_empty() {
        out.push(SortedEntries(Vec::new()));
        if items.len() > 1 {
            let mid = items.len() / 2;
            out.push(SortedEntries(items[..mid].to_vec()));
            out.push(SortedEntries(items[mid..].to_vec()));
        }
        for i in 0..items.len() {
            let mut without = items.clone();
            let _ = without.remove(i);
            out.push(SortedEntries(without));
        }
    }
    out
}

fn is_valid_sorted_entries(se: &SortedEntries) -> bool {
    se.0.windows(2).all(|w| w[0].key < w[1].key)
        && se.0.iter().all(|e| !e.key.is_empty() && e.op >= 1)
}

fn sorted_entries_size(se: &SortedEntries) -> u64 {
    se.0.len() as u64
}

#[test]
fn verify_sorted_entries_generator_and_shrinker() {
    let cfg = Config::default().tests(300).no_regressions();
    let gen_report = check_generator(&cfg, sorted_entries_gen(), is_valid_sorted_entries);
    assert!(gen_report.passed(), "generator failed: {gen_report}");
    let shrink_report = check_shrinker(
        &cfg,
        sorted_entries_gen(),
        is_valid_sorted_entries,
        sorted_entries_size,
    );
    assert!(shrink_report.passed(), "shrinker failed: {shrink_report}");
}

#[test]
fn sst_block_matches_btreemap_model_and_detects_bit_flips() {
    let cfg = Config::default()
        .tests(500)
        .name("sst_block_model")
        .no_regressions();
    let report = check(&cfg, sorted_entries_gen(), |entries: SortedEntries| {
        let mut buf = vec![0u8; 32 * 1024];
        let mut scratch = vec![0u8; 256];
        let mut enc = SstBlockEncoder::<16>::new(&mut buf, &mut scratch).expect("encoder");
        let mut model = BTreeMap::new();
        for e in &entries.0 {
            enc.push(&e.key, &e.value, e.op, e.tombstone).expect("push");
            let _ = model.insert(e.key.clone(), (e.op, e.value.clone(), e.tombstone));
        }
        let len = enc.finish().expect("finish");
        let block = SstBlock::parse(&buf[..len]).expect("parse");

        let mut key_buf = vec![0u8; 256];
        for (k, (op, val, tomb)) in &model {
            let got = block.get(k, &mut key_buf).expect("get");
            assert_eq!(
                got,
                Some(BlockValue {
                    op: *op,
                    value: val.as_slice(),
                    tombstone: *tomb,
                })
            );
        }
        let absent = b"\xff\xff\xff\xffmissing";
        if !model.contains_key(absent.as_slice()) {
            assert_eq!(block.get(absent, &mut key_buf).expect("absent"), None);
        }

        // Flip a bit in the header, middle, and CRC tail; every flip must be caught.
        for byte_idx in [0usize, len / 2, len - 1] {
            let mut corrupted = buf[..len].to_vec();
            corrupted[byte_idx] ^= 0x01;
            assert_eq!(
                SstBlock::parse(&corrupted).err(),
                Some(FormatError::BadChecksum)
            );
        }
    });
    assert!(report.passed(), "sst_block_model failed: {report}");
}

#[ephyra::test(tests = 400)]
fn wal_sequence_round_trips_and_distinguishes_torn_tail_from_mid_corruption(
    payloads: Vec<Vec<u8>>,
    view: u64,
    flags: u16,
) {
    let frames: Vec<&[u8]> = payloads.iter().take(6).map(Vec::as_slice).collect();
    let total_bytes: usize = frames
        .iter()
        .map(|p| wal_frame_aligned_len(p.len().min(6000)).unwrap())
        .sum();
    let mut segment = vec![0u8; total_bytes + SECTOR_SIZE * 2];

    let mut off = 0usize;
    let mut prev_crc = 0u64;
    let mut lsn = 0u64;
    let mut offsets = Vec::new();
    for p in &frames {
        let p = &p[..p.len().min(6000)];
        lsn += 1;
        offsets.push(off);
        let (written, crc) =
            encode_wal_frame(lsn, view, prev_crc, flags, p, &mut segment[off..]).unwrap();
        assert_eq!(written % SECTOR_SIZE, 0);
        prev_crc = crc;
        off += written;
    }

    let mut seen = Vec::new();
    let summary = scan_wal_segment(&segment, 0, 0, |f| seen.push(f.payload.to_vec())).unwrap();
    assert_eq!(summary.valid_frames, frames.len());
    assert_eq!(summary.next_offset, off);
    assert_eq!(summary.last_lsn, lsn);
    assert_eq!(summary.last_checksum, prev_crc);
    assert!(!summary.truncated_tail);
    assert_eq!(seen.len(), frames.len());
    for (got, want) in seen.iter().zip(frames.iter()) {
        assert_eq!(got.as_slice(), &want[..want.len().min(6000)]);
    }

    // Corrupting the last frame simulates a torn tail and recovers every prior frame.
    if let Some(&last_off) = offsets.last() {
        let mut torn = segment.clone();
        torn[last_off + 12] ^= 0x80;
        let mut recovered = 0usize;
        let torn_summary = scan_wal_segment(&torn, 0, 0, |_| recovered += 1).unwrap();
        assert!(torn_summary.truncated_tail);
        assert_eq!(recovered, frames.len() - 1);
    }

    // Corrupting an earlier frame when a valid newer frame exists must fail hard.
    if offsets.len() >= 2 {
        let mut mid = segment;
        mid[offsets[0] + WAL_HEADER_SIZE - 1] ^= 0x01;
        assert_eq!(
            scan_wal_segment(&mid, 0, 0, |_| {}).err(),
            Some(FormatError::BadChecksum)
        );
    }
}

#[ephyra::test(tests = 400)]
fn arbitrary_bytes_never_panic_decoders(raw: Vec<u8>) {
    let _ = decode_wal_frame(&raw);
    let _ = SstBlock::parse(&raw);
    let _ = SstFooter::decode(&raw);
    let _ = Superblock::decode(&raw);
}

#[ephyra::test(tests = 400)]
fn bloom_filter_has_zero_false_negatives_and_footer_round_trips(
    keys: Vec<Vec<u8>>,
    sst_id: u64,
    max_op: u64,
) {
    let mut bits = vec![0u8; 64];
    for k in keys.iter().take(32) {
        bloom_insert(&mut bits, 6, k);
    }
    for k in keys.iter().take(32) {
        assert!(bloom_may_contain(&bits, 6, k));
    }

    let footer = SstFooter {
        sst_id,
        index_offset: 4096,
        index_len: 512,
        bloom_offset: 4608,
        bloom_len: 64,
        bloom_probes: 6,
        max_op,
        entry_count: keys.len().min(32) as u64,
    };
    let mut raw = [0u8; SST_FOOTER_SIZE];
    footer.encode(&mut raw).unwrap();
    assert_eq!(SstFooter::decode(&raw).unwrap(), footer);
    raw[10] ^= 0x40;
    assert_eq!(
        SstFooter::decode(&raw).err(),
        Some(FormatError::BadChecksum)
    );
}

#[ephyra::test(tests = 400)]
fn superblock_dual_slot_picks_higher_epoch_and_survives_torn_slot(
    epoch: u64,
    op: u64,
    view: u64,
    digest: [u8; 32],
    corrupt_byte: usize,
) {
    let epoch = epoch % (u64::MAX - 2);
    let old = Superblock {
        epoch,
        checkpoint_op: op,
        checkpoint_view: view,
        manifest_id: epoch,
        consensus_meta_len: 0,
        state_digest: digest,
    };
    let newer = Superblock {
        epoch: epoch + 1,
        checkpoint_op: op.saturating_add(1),
        checkpoint_view: view,
        manifest_id: epoch + 1,
        consensus_meta_len: 16,
        state_digest: digest,
    };
    let mut slot_a = vec![0u8; SUPERBLOCK_SIZE];
    let mut slot_b = vec![0u8; SUPERBLOCK_SIZE];
    old.encode(&mut slot_a).unwrap();
    newer.encode(&mut slot_b).unwrap();

    assert_eq!(
        select_active_superblock(&slot_a, &slot_b).unwrap(),
        (SuperblockSlot::B, newer)
    );

    // Corrupting any byte in slot B falls back to intact slot A.
    slot_b[corrupt_byte % SUPERBLOCK_SIZE] ^= 0x01;
    assert_eq!(
        select_active_superblock(&slot_a, &slot_b).unwrap(),
        (SuperblockSlot::A, old)
    );
}
