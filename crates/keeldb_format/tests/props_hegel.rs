// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Hegel property tests and `alloc_guard` zero-allocation checks for `keeldb_format`.

use hegel::generators as gs;
use hegel::TestCase;
use keeldb_format::sst::{
    bloom_insert, bloom_may_contain, BlockValue, SstBlock, SstBlockEncoder, SstFooter,
    SST_FOOTER_SIZE,
};
use keeldb_format::superblock::{
    select_active_superblock, Superblock, SuperblockSlot, SUPERBLOCK_SIZE,
};
use keeldb_format::wal::{decode_wal_frame, encode_wal_frame, scan_wal_segment};
use keeldb_format::{FormatError, SECTOR_SIZE};
use longshore_common::io::alloc_guard::{sealed, Guard};

#[global_allocator]
static ALLOC: Guard = Guard;

#[hegel::test]
fn wal_frame_round_trips_and_zero_allocs(tc: TestCase) {
    let payload = tc.draw(gs::binary().max_size(3000));
    let lsn = tc.draw(gs::integers::<u64>().min_value(1));
    let view = tc.draw(gs::integers::<u64>());
    let prev = tc.draw(gs::integers::<u64>());
    let flags = tc.draw(gs::integers::<u16>());

    let mut buf = vec![0u8; SECTOR_SIZE * 2];
    let (written, crc) = sealed(|| {
        let (written, crc) = encode_wal_frame(lsn, view, prev, flags, &payload, &mut buf).unwrap();
        let decoded = decode_wal_frame(&buf[..written]).unwrap();
        assert_eq!(decoded.header.lsn, lsn);
        assert_eq!(decoded.header.view, view);
        assert_eq!(decoded.header.prev_checksum, prev);
        assert_eq!(decoded.header.flags, flags);
        assert_eq!(decoded.header.header_crc64, crc);
        assert_eq!(decoded.payload, payload.as_slice());
        (written, crc)
    });

    assert_eq!(written % SECTOR_SIZE, 0);
    let bit = tc.draw(
        gs::integers::<usize>()
            .min_value(0)
            .max_value(written * 8 - 1),
    );
    // Flip a bit inside header or payload (padding is ignored beyond payload_len).
    if bit < (64 + payload.len()) * 8 {
        buf[bit / 8] ^= 1u8 << (bit % 8);
        assert!(decode_wal_frame(&buf[..written]).is_err());
    }
    let _ = crc;
}

#[hegel::test]
fn sst_block_bloom_footer_and_superblock_zero_alloc(tc: TestCase) {
    let val = tc.draw(gs::binary().max_size(256));
    let op = tc.draw(gs::integers::<u64>().min_value(1));
    let epoch = tc.draw(gs::integers::<u64>().max_value(u64::MAX - 2));

    let mut block_buf = vec![0u8; 8192];
    let mut key_scratch = vec![0u8; 64];
    let mut lookup_buf = vec![0u8; 64];
    let mut bloom = [0u8; 32];
    let mut footer_buf = [0u8; SST_FOOTER_SIZE];
    let mut slot_a = vec![0u8; SUPERBLOCK_SIZE];
    let mut slot_b = vec![0u8; SUPERBLOCK_SIZE];
    let mut wal_seg = vec![0u8; SECTOR_SIZE * 2];

    sealed(|| {
        let mut enc = SstBlockEncoder::<8>::new(&mut block_buf, &mut key_scratch).unwrap();
        enc.push(b"alpha/1", &val, op, false).unwrap();
        enc.push(b"alpha/2", b"", op + 1, true).unwrap();
        let len = enc.finish().unwrap();

        let block = SstBlock::parse(&block_buf[..len]).unwrap();
        assert_eq!(
            block.get(b"alpha/1", &mut lookup_buf).unwrap(),
            Some(BlockValue {
                op,
                value: val.as_slice(),
                tombstone: false,
            })
        );
        assert_eq!(
            block.get(b"alpha/2", &mut lookup_buf).unwrap(),
            Some(BlockValue {
                op: op + 1,
                value: &[][..],
                tombstone: true,
            })
        );
        assert_eq!(block.get(b"alpha/3", &mut lookup_buf).unwrap(), None);

        bloom_insert(&mut bloom, 5, b"alpha/1");
        assert!(bloom_may_contain(&bloom, 5, b"alpha/1"));

        let footer = SstFooter {
            sst_id: 7,
            index_offset: 4096,
            index_len: 128,
            bloom_offset: 4224,
            bloom_len: 32,
            bloom_probes: 5,
            max_op: op + 1,
            entry_count: 2,
        };
        footer.encode(&mut footer_buf).unwrap();
        assert_eq!(SstFooter::decode(&footer_buf).unwrap(), footer);

        let sb_a = Superblock {
            epoch,
            checkpoint_op: op,
            checkpoint_view: 0,
            manifest_id: epoch,
            consensus_meta_len: 0,
            state_digest: [0xAB; 32],
        };
        let sb_b = Superblock {
            epoch: epoch + 1,
            checkpoint_op: op + 1,
            checkpoint_view: 0,
            manifest_id: epoch + 1,
            consensus_meta_len: 4,
            state_digest: [0xCD; 32],
        };
        sb_a.encode(&mut slot_a).unwrap();
        sb_b.encode(&mut slot_b).unwrap();
        assert_eq!(
            select_active_superblock(&slot_a, &slot_b).unwrap(),
            (SuperblockSlot::B, sb_b)
        );

        let (_, crc1) = encode_wal_frame(1, 0, 0, 0, &val, &mut wal_seg[..SECTOR_SIZE]).unwrap();
        let summary = scan_wal_segment(&wal_seg, 0, 0, |frame| {
            assert_eq!(frame.header.lsn, 1);
            assert_eq!(frame.header.header_crc64, crc1);
        })
        .unwrap();
        assert_eq!(summary.valid_frames, 1);
    });
}

#[test]
fn unsorted_sst_keys_are_rejected() {
    let mut buf = vec![0u8; 4096];
    let mut scratch = vec![0u8; 64];
    let mut enc = SstBlockEncoder::<4>::new(&mut buf, &mut scratch).unwrap();
    enc.push(b"k2", b"v2", 1, false).unwrap();
    assert_eq!(
        enc.push(b"k1", b"v1", 2, false).err(),
        Some(FormatError::KeysNotSorted)
    );
    assert_eq!(
        enc.push(b"k2", b"dup", 3, false).err(),
        Some(FormatError::KeysNotSorted)
    );
}
