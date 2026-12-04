# Design: KeelDB Core Architecture (Stage 1)

## Context
KeelDB replaces Tokio, `slatedb`, `object_store`, and gRPC with a single-ring, thread-per-core KV
engine built directly on `longshore`. Each shard owns one OS thread, one `longshore` `Io` backend
(`UringIo` on Linux 6.1+, `PosixIo` on macOS/older Linux, `SimIo` in simulation), one local NVMe
directory (`Files`), one S3 prefix (`Store`), and one TCP listener (`Net`).

Stage 1 delivers the complete single-node tiered storage engine, wire protocol, and verification
harness. Stage 2 will attach a shared Viewstamped Replication (VSR) consensus crate (also used by
`ultragraphdb`) without rewriting the storage engine.

## Goals and Non-Goals

### Goals
- Drive WAL writes, NVMe SST I/O, S3 uploads/reads/deletes, and client TCP on one completion queue
  per shard with zero locks and zero data-path heap allocations.
- Serve hot reads and writes at NVMe and loopback TCP speeds, while scaling storage capacity past
  local disk via S3-backed sorted runs and checkpoints.
- Maintain strict byte-level integrity using `longshore_crc` (CRC-64/NVME) on every WAL frame, SST
  block, SST footer, and manifest.
- Keep storage, compaction, and protocol logic sans-I/O so `SimIo` exercises the exact production
  code under fault injection.
- Define a clean `CommitLog` / `StateMachine` boundary so VSR replaces the single-node WAL driver in
  Stage 2 without changing storage internals.

### Non-Goals (Stage 1)
- Multi-node VSR replication, view change, and repair (Stage 2).
- Cross-shard atomic transactions (each key maps deterministically to one shard).
- etcd v3, Redis, or HTTP/JSON client APIs.
- Secondary indexes, SQL/graph queries, or key TTLs.

## Decisions

### 1. Single-Ring Token Partitioning on `longshore`
A shard plans its resource budget onto one `longshore_common::io::Limits` at startup:
- `Files` reserves file slots, aligned `O_DIRECT` buffers, and a contiguous token range.
- `Store` reserves S3 HTTP/TLS connections, `256 KiB` aligned TLS buffers, and a token range.
- `Net` reserves client listener/connection sockets, `ArmedRecv` ring buffers, and a token range.
- `ShardEngine` polls the single backend in a tight event loop and routes each completion by token
  range to `Files`, `Store`, or `Net`.

*Why*: Eliminates cross-thread channels, wakeups, and mutexes between network, disk, and S3.

### 2. Static Memory and Zero-Copy Block Cache
At startup, each shard allocates:
- Two fixed-capacity memtable arenas (one active, one immutable flushing slot) using an inline
  arena index (no per-key `Vec` or `Box` allocations).
- A fixed-capacity block cache whose value buffers are registered slots in `longshore`'s
  block-aligned buffer pool, using generation-stamped hold counts (matching `longshore_s3_cache`).
- Fixed-capacity tables for in-flight client requests, WAL group-commit waiters, NVMe reads, S3
  fetches, and compaction jobs.

*Why*: An NVMe SST read or S3 range GET lands directly into a registered cache chunk. Client reads
serve straight from that chunk while holding a reference count, and `alloc_guard` aborts in tests if
any hot-path code allocates.

### 3. On-Disk and S3 Formats (`keeldb_format`)

#### WAL Segments (`O_DIRECT`)
- Preallocated fixed-size files (default `64 MiB`), recycled in a ring once flushed and checkpointed.
- Every write is padded to `4 KiB` sector boundaries and framed with:
  - Fixed `64`-byte header: `magic`, `version`, `lsn` (`u64`), `view` (`u64`, `0` in Stage 1, VSR
    view in Stage 2), `prev_checksum` (`u64`), `payload_len` (`u32`), `flags` (`u32`),
    `payload_crc64` (`u64`), `header_crc64` (`u64`).
  - Batched command payload (`Put`, `Delete`, `WriteBatch`, `Cas`, `CheckpointMarker`).
- Group commit: the shard batches all pending write commands ready in the current ring turn into one
  aligned buffer and submits a linked `write` + `fdatasync` chain via `Io::submit_chain`.
- Recovery scans segments sequentially from the latest manifest `durable_lsn`, verifying `header_crc64`,
  `payload_crc64`, monotonic `lsn`, and `prev_checksum` hash chain. A corrupt tail stops replay
  cleanly as a torn write; a mid-log CRC mismatch before a valid newer record raises a hard
  corruption error.

#### Immutable SSTs (NVMe and S3)
- Same immutable byte layout on local NVMe and S3 so promoting/demoting an SST requires zero
  re-encoding.
- Data blocks: fixed target size (default `16 KiB` or `64 KiB`, `4 KiB`-aligned) with key prefix
  compression, restart array every 16 keys, and trailing `8`-byte CRC-64/NVME.
- Single footer at end of file: fixed-size `64`-byte tail pointing to packed `[index_block |
  bloom_filter | stats]` with footer CRC-64/NVME.
- Cold S3 lookup cost: at most 1 range GET for the tail/index/bloom (cached in RAM/NVMe while the
  run is open) plus 1 range GET for the target data block.

#### Manifest and S3 Checkpoints
- Each manifest version is an immutable record (`manifest/<epoch:020>.kman`) listing:
  - `epoch` (`u64`), `durable_lsn` (`u64`), `view` (`u64`), `s3_prefix_fence` (`u64`),
  - Ordered list of L0 SSTs and size-tiered sorted runs (with tier location: `NvmeOnly`,
    `NvmeAndS3`, or `S3Only`),
  - Active pinned checkpoint IDs.
- Local manifest commits write a full aligned manifest file and atomically update the dual-slot
  `SUPERBLOCK` (`slot A` / `slot B`, alternating with monotonic epoch and CRC-64/NVME) via
  `O_DIRECT` + `fdatasync`.
- S3 checkpoint publication uploads any un-uploaded SSTs first, then commits `manifest/<epoch>.kman`
  using S3 `If-None-Match: *` conditional PUT. If another writer fenced the epoch, publication
  aborts cleanly with a typed fence error.
- Garbage collection deletes S3 SSTs not referenced by the latest manifest or any pinned checkpoint in
  batches via `Store::erase_many_with`.

### 4. Storage Engine State Machine (`keeldb_engine`)
- **Deterministic Apply Seam**:
  - Every mutation enters as a `Command` (`Put`, `Delete`, `WriteBatch`, `Cas`).
  - `StateMachine::apply(lsn, view, cmd)` is pure and deterministic: it mutates the active memtable
    and returns a fixed-size `ApplyOutcome` (including CAS matched/mismatched status and updated
    `lsn`).
  - In Stage 1, `LocalWalDriver` assigns monotonic `lsn`, group-commits to `Files`, and calls
    `StateMachine::apply` upon `fdatasync` completion.
  - In Stage 2, the shared VSR replica assigns `(view, op)` as `(view, lsn)`, replicates via quorum
    `Prepare`/`PrepareOk` over `longshore_tcp::Net`, and invokes the exact same `StateMachine::apply`.
- **Snapshot Reads and Scans**:
  - Point `Get(key, read_lsn)` checks active memtable, immutable memtable, L0 SSTs newest-first,
    then sorted runs newest-first (filtering with cached bloom filters before any disk/S3 read).
  - `Scan(start, end, limit, read_lsn)` runs a fixed-capacity k-way merge iterator over the active
    sources with bounded memory and explicit continuation cursor.
- **Size-Tiered Compaction**:
  - Compactor is a pure state machine that selects overlapping L0 files or size-tiered sorted runs
    within configured fanout/byte bounds and steps merges incrementally across event-loop ticks so
    compaction never starves client tail latency.
  - Configurable NVMe retention budget evicts cold SST local copies once confirmed durable in S3,
    leaving them `S3Only` in the manifest.

### 5. Binary Wire Protocol (`keeldb_wire`)
- Length-prefixed little-endian binary frames over `longshore_tcp::Net`:
  - `24`-byte header: `magic` (`u16`), `version` (`u8`), `op` (`u8`), `flags` (`u16`), `reserved`
    (`u16`), `request_id` (`u64`), `body_len` (`u32`), `header_crc32c` (`u32`).
  - Operations: `Get`, `Put`, `Delete`, `Batch`, `Cas`, `Scan`, `Checkpoint`, `Health`.
- Pipelining: a client may have up to `max_inflight_per_conn` requests in flight; responses carry
  the matching `request_id`.
- Security: supports plain TCP for loopback/private fabrics and strict TLS 1.3 mTLS with live
  certificate rotation via `Net::set_tls`.
- Sharding: in multi-core mode, each shard owns keys where `hash64(key) % shard_count == shard_id`
  (or routes via client-side shard map returned on `Health`/redirect).

## Risks and Trade-offs
- **Key/value size bounds**: Static buffer pools require explicit maximum key size (default `4 KiB`)
  and maximum inline value size (default `1 MiB`) configured at startup; larger requests return
  `Error::TooLarge` instead of growing memory.
- **Compaction pacing**: Unpaced compaction on the same thread as client reads can hurt p99 latency.
  We mitigate this by stepping compaction merges in bounded work quanta (e.g., 1 block per turn)
  and capping concurrent compaction I/O slots.
- **Single-node vs VSR WAL compatibility**: Including `view: u64` and `prev_checksum: u64` in the
  Stage 1 WAL header costs 16 bytes per group-commit frame and guarantees Stage 2 VSR can reuse the
  same on-disk log format without a breaking rewrite.

## Open Questions (For Review Before Implementation)
1. **CAS versioning**: Should `Cas` compare the full expected value bytes (`expected_value`), an
   8-byte per-key `version`/`lsn` stamp (`expected_version`), or support both? (Proposal defaults to
   both: `IfVersion(u64)` and `IfAbsent` — cheap 8-byte stamp per key, no value comparison on wire.)
2. **Value size ceiling**: Is `1 MiB` max value size (matching `longshore` chunk defaults) right for
   your workloads, or do you want a blob/oversize path later?
3. **Longshore dependency during Stage 1**: Pin `carverauto/longshore` by git rev until `0.4.0`
   publishes (after PR #79 merges), then switch to crates.io `"0.4"`?
