# Change: Build KeelDB core — a longshore-native, io_uring-first tiered KV store

## Why
General-purpose distributed KV stores built on Tokio, gRPC, and async object-store adapters pay
avoidable CPU and tail-latency taxes: cross-thread wakeups between async tasks and kernel I/O rings,
per-request heap allocations, redundant buffer copies, and heavy protocol framing. Benchmarks of
wrapping `longshore` beneath Tokio and `slatedb` confirmed that these layers erase much of the
benefit of raw `io_uring` and registered buffers.

KeelDB starts clean directly on `longshore`. One thread per shard drives local NVMe (`O_DIRECT`),
peer and client TCP (with mTLS), and S3-compatible cold storage from a single completion queue. This
Stage 1 change builds the single-node tiered storage engine, wire protocol, and deterministic
simulation harness, with an explicit consensus seam ready for the shared Viewstamped Replication
(VSR) crate planned in Stage 2 alongside `ultragraphdb`.

## What Changes
- **Workspace scaffold**: Create four crates (`keeldb_format`, `keeldb_engine`, `keeldb_wire`,
  `keeldb`) plus workspace lints and `alloc_guard` test infrastructure.
- **Storage format (`storage-format`)**:
  - Preallocated, sector-aligned (`4 KiB`) `O_DIRECT` WAL segments with chained CRC-64/NVME headers
    and payloads to detect torn and misdirected writes.
  - Immutable SST format with `4 KiB`–`64 KiB` aligned data blocks, prefix compression with restart
    points, per-block CRC-64/NVME, and a single footer packing the block index and bloom filter for
    1–2 range-GET cold S3 reads.
  - Versioned immutable Manifest and Checkpoint records fenced in S3 via `If-None-Match` conditional
    PUTs.
- **Storage engine (`storage-engine`)**:
  - Sans-I/O `ShardEngine` planned onto one `longshore::Limits` alongside `longshore_file::Files`,
    `longshore_s3::Store`, and `longshore_tcp::Net`, sharing one completion queue and one thread.
  - Static startup allocation: fixed-capacity memtable arenas, fixed slot tables, and a block cache
    backed by `longshore`'s registered block-aligned buffer pool.
  - Group-committed `O_DIRECT` WAL writes using `Io::submit_chain` (`write` + `fdatasync`), feeding
    a deterministic `StateMachine` apply seam (`Put`, `Delete`, `WriteBatch`, `CompareAndSwap`).
  - Snapshot-consistent `Get` and bounded `Scan` across memtables, local NVMe sorted runs, and S3
    cold sorted runs.
  - Size-tiered sorted-run compaction state machine, async S3 cold-tier offload and checkpoint
    publication, and checkpoint-pinned bulk S3 GC via `erase_many_with`.
- **Wire protocol and server (`wire-protocol`)**:
  - Lean length-prefixed binary KV protocol over `longshore_tcp::Net` supporting pipelined `Get`,
    `Put`, `Delete`, `Batch`, `Cas`, `Scan`, `Checkpoint`, and `Health` over plain TCP or mTLS with
    live certificate rotation (`Net::set_tls`).
  - Zero-copy receive via `ArmedRecv` + `Io::give_back` and registered send buffers.
  - Thread-per-core shard runner with hash-partitioned key routing.
- **Verification (`verification`)**:
  - Deterministic `SimIo` fault simulation (power loss, torn writes, bit flips, S3 errors, TCP
    resets) with trace-hash checks.
  - `alloc_guard` hot-path zero-allocation verification.
  - `stateright` model checking of manifest fencing, WAL recovery, and checkpoint GC with deliberate
    mutants.
  - Real-kernel parity tests across `UringIo`, `PosixIo`, and `SimIo`, plus Linux `io_uring`
    benchmarks.
- **Explicit non-goals for Stage 1** (deferred to Stage 2+):
  - Multi-node VSR consensus replication and leader election (Stage 2 shared crate with
    `ultragraphdb`; Stage 1 defines and tests the deterministic apply/log seam it plugs into).
  - Cross-shard distributed transactions, dynamic resharding, etcd/Redis protocol compatibility, and
    TTL/expiry policies.

## Impact
- Affected specs: new `storage-format`, `storage-engine`, `wire-protocol`, `verification`.
- Affected code: new Rust workspace in `keeldb` (`Cargo.toml`, `crates/keeldb_format`,
  `crates/keeldb_engine`, `crates/keeldb_wire`, `crates/keeldb`, `scripts/`, `bench/`).
- Dependencies: `longshore` (`>= 0.4.0` once PR #79 merges and publishes; git pin during early
  scaffold if needed) and `stateright` (dev-dependency only). Zero Tokio, zero `object_store`, zero
  gRPC/protobuf on the data path.
- First principles: upholds all six KeelDB first principles (single ring per shard, static memory,
  zero-copy transfers, sans-I/O state machines, deterministic VSR seam, verification-first).
