# Implementation Tasks: KeelDB Core (Stage 1)

## 1. Workspace, Build Hygiene, and Verification Harness
- [x] 1.1 Create root `Cargo.toml` workspace (`keeldb_format`, `keeldb_engine`, `keeldb_wire`,
      `keeldb`) with strict Rust/Clippy lints (`#![forbid(unsafe_code)]`, `overflow-checks = true`)
      matching `longshore`, plus `clippy.toml`, `.cargo/config.toml`, `.cargo/mutants.toml`,
      `.no-mistakes.yaml`, and `makefile`.
- [x] 1.2 Add Bazel and BuildBuddy configuration (`.bazelversion`, `.bazelrc`,
      `.bazelrc.remote.example`, `buildbuddy.yaml`, `build/rbe/BUILD.bazel`, `MODULE.bazel`,
      `BUILD.bazel`, `scripts/ci-bazelrc`) and GitHub Actions CI workflows (`.github/workflows/`).
- [x] 1.3 Add hygiene and test scripts (`scripts/license-headers.py`, `scripts/check-file-size.py`,
      `scripts/format.sh`, `scripts/build.sh`, `scripts/test.sh`, `scripts/test-explore.sh`,
      `scripts/test-mutants.sh`) and wire `longshore`, `hegeltest`, `ephyra`, and `stateright`.

## 2. Storage Format (`keeldb_format`)
- [x] 2.1 Implement sector-aligned WAL frame codec (`header_crc64`, `payload_crc64`, `prev_checksum`
      chain, `view`, `lsn`, batched `Command` encoding) with property and corruption tests.
- [x] 2.2 Implement immutable SST encoder and decoder (`4 KiB`–`64 KiB` aligned blocks, prefix
      compression with restart points, per-block CRC-64/NVME, single footer with bloom filter +
      index).
- [x] 2.3 Implement immutable Manifest, dual-slot `SUPERBLOCK`, and Checkpoint metadata codecs.
- [x] 2.4 Verify zero allocations across all encode/decode hot paths under `alloc_guard`.

## 3. Storage Engine (`keeldb_engine`)
- [ ] 3.1 Implement `ShardPlan` and `Limits` budgeting across `Files`, `Store`, and `Net` with typed
      overflow errors.
- [ ] 3.2 Implement fixed-capacity arena memtable (active + immutable slots) and VSR-ready
      `StateMachine` trait (`apply(op, view, timestamp_ns, cmd)`, rolling `state_digest`,
      `export_checkpoint`, `install_checkpoint`, `consensus_meta`, `ReadBarrier`).
- [ ] 3.3 Implement preallocated `O_DIRECT` WAL driver with group commit (`Io::submit_chain` write +
      `fdatasync`), segment recycling, and crash recovery.
- [ ] 3.4 Implement registered-pool aligned block cache with generation-stamped hold counts and
      CLOCK eviction.
- [ ] 3.5 Implement deterministic local NVMe L0 flush (exact `checkpoint_op` cutoffs, deterministic
      `sst_id` + `content_crc64`), snapshot-consistent `Get`, and bounded k-way `Scan`.
- [ ] 3.6 Implement paced deterministic size-tiered compaction state machine (no wall-clock triggers)
      and local dual-slot `SUPERBLOCK` manifest commits.
- [ ] 3.7 Implement S3 cold-tier SST offload, `If-None-Match` fenced checkpoint publication, cold S3
      range-GET reads into cache chunks, local-only NVMe presence tracking/eviction, and
      `erase_many_with` GC.

## 4. Wire Protocol and Server (`keeldb_wire`, `keeldb`)
- [ ] 4.1 Implement zero-copy framed binary codec (`Get`, `Put`, `Delete`, `Batch`, `Cas`, `Scan`,
      `Checkpoint`, `Health`) over `longshore_tcp::Net` (`ArmedRecv` + `Io::give_back`).
- [ ] 4.2 Add TLS 1.3 mTLS listener configuration and live certificate rotation via `Net::set_tls`.
- [ ] 4.3 Implement thread-per-core `keeldb` server binary with deterministic shard routing and
      clean shutdown draining.
- [ ] 4.4 Implement lean synchronous/pipelined `keeldb` client library for tests and benchmarks.

## 5. Verification, Model Checking, and Benchmarks
- [ ] 5.1 Build `SimIo` deterministic fault-injection suite: crash at every WAL/flush/manifest
      boundary, torn writes, bit flips, S3 503/timeout/fence conflicts, TCP resets, dual-replica
      byte-for-byte convergence + `install_checkpoint` state-sync test, and trace-hash determinism
      assertions.
- [ ] 5.2 Add `stateright` models for WAL recovery, manifest S3 fencing, and checkpoint-pinned GC,
      plus at least one deliberate mutant per model that fails the check.
- [ ] 5.3 Run full parity suite across `SimIo`, `PosixIo` (macOS), and `UringIo` (Linux 6.1+ on
      `donbot`).
- [ ] 5.4 Run and archive Linux `io_uring` benchmarks (NVMe hot read/write, group-commit throughput,
      cold S3 reads, mTLS wire throughput, CPU/op, p50/p99, RSS) on `donbot`.
