## ADDED Requirements

### Requirement: Sector-aligned WAL frames with chained checksums
The system SHALL encode write-ahead log (WAL) records in `4 KiB`-aligned frames containing a fixed `64`-byte header (`magic`, `version`, `lsn`, `view`, `prev_checksum`, `payload_len`, `flags`, `payload_crc64`, `header_crc64`) and a batched command payload, using `longshore_crc` CRC-64/NVME.

#### Scenario: Torn tail stops recovery cleanly
- **WHEN** a crash leaves a partially written WAL frame at the end of the active segment
- **THEN** recovery detects the CRC or length mismatch at the tail, discards only the incomplete tail frame, and replays every prior valid frame in order

#### Scenario: Mid-log corruption fails recovery
- **WHEN** a WAL frame fails CRC or `prev_checksum` verification while a valid newer frame follows it
- **THEN** recovery aborts with a typed corruption error and refuses to serve stale or missing state

#### Scenario: VSR view field preserved
- **WHEN** Stage 1 writes local WAL frames
- **THEN** the header stores `view = 0` and chains `prev_checksum` so Stage 2 VSR uses the same frame format without an on-disk migration

### Requirement: Immutable single-footer SST format
The system SHALL store sorted key-value entries in immutable SST files with `4 KiB`-aligned data blocks (`16 KiB` or `64 KiB` target size), prefix-compressed keys with restart points, a trailing CRC-64/NVME checksum per block, and a single `64`-byte footer pointing to packed index and bloom filter metadata at the end of the file.

#### Scenario: Bit flip in a data block
- **WHEN** a byte inside a cached or fetched SST data block is corrupted
- **THEN** decoding rejects the block via CRC-64/NVME and returns a typed corruption error

#### Scenario: Cold S3 lookup in bounded range reads
- **WHEN** a point lookup targets a key in an S3-only SST whose footer is not yet cached
- **THEN** the engine reads the footer/index/bloom tail in one range GET and reads at most one data block range GET if the bloom filter matches

### Requirement: Dual-slot superblock and S3-fenced manifest
The system SHALL persist local manifest pointers in an alternating dual-slot `SUPERBLOCK` (`slot A` and `slot B`, each carrying a monotonic `epoch`, manifest ID, and CRC-64/NVME) and SHALL encode immutable manifests (`manifest/<epoch>.kman`) with `checkpoint_op`, `checkpoint_view`, `state_digest`, deterministic SST IDs and content checksums (no random UUIDs), pinned checkpoint IDs, and an opaque `consensus_meta` slot published to S3 via `If-None-Match: *`.

#### Scenario: Torn superblock write falls back to prior slot
- **WHEN** a crash corrupts the newer `SUPERBLOCK` slot during a manifest commit
- **THEN** startup selects the intact older slot and recovers the remaining committed writes from the WAL

#### Scenario: Conflicting S3 writer fenced
- **WHEN** two writers attempt to publish the same manifest epoch to S3
- **THEN** the second writer receives a conditional-PUT precondition failure and aborts publication without overwriting the committed manifest

#### Scenario: Consensus metadata round-trips atomically with checkpoint
- **WHEN** a checkpoint manifest stores an opaque `consensus_meta` byte slice alongside `checkpoint_op` and `state_digest`
- **THEN** decoding the manifest returns the exact `consensus_meta`, `checkpoint_op`, `checkpoint_view`, and `state_digest` protected by the manifest checksum
