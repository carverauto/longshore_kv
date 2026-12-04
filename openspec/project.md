# Project Context

## Purpose
KeelDB is a `longshore`-native, `io_uring`-first distributed key-value store written in Rust. It
targets maximum hardware efficiency on NVMe and S3-compatible object storage without an async
runtime, locks, or data-path heap allocations.

## Tech Stack
- Rust, stable toolchain, edition 2021, MSRV 1.89 (aligned with `longshore`)
- `longshore` workspace crates for all I/O and cryptography:
  - `longshore_common` (`Io`, `Limits`, `UringIo`, `PosixIo`, `SimIo`)
  - `longshore_file` (`Files` with `O_DIRECT`, aligned buffers, `Io::submit_chain`)
  - `longshore_tcp` (`Net`, `ArmedRecv`, `Io::give_back`, mTLS, `Net::set_tls`)
  - `longshore_s3` (`Store`, conditional `If-None-Match` PUTs, `erase_many_with`, `256 KiB` aligned
    TLS buffers)
  - `longshore_crc` (SIMD CRC-64/NVME and CRC-32C kernels)
- Linux 6.1+ on x86-64 and AArch64 (`io_uring`), plus macOS/Linux POSIX readiness (`kqueue`/`epoll`)
- `stateright` for model checking and seeded `SimIo` fault simulation

## Project Conventions

### First Principles
Every change is checked against these principles. Reject or redesign work that breaks them.

1. **Single ring per shard**: One thread drives all file, TCP, and S3 I/O for a shard from one
   completion queue. Do not put Tokio or locks on the data path.
2. **Static memory**: Allocate buffer pools, slab tables, memtable arenas, and caches at startup.
   Data-path code must pass under `alloc_guard` without allocating (outside TLS handshakes).
3. **Zero-copy transfers**: Read NVMe blocks, fill cold S3 blocks, and send TCP responses using
   `longshore`'s registered buffer pools whenever possible.
4. **Sans-I/O state machines**: Storage, wire protocol, and consensus code perform no syscalls.
   They emit operations against `Io` so the same code runs on `UringIo`, `PosixIo`, and `SimIo`.
5. **VSR-ready from day one**: Keep command ordering, read authorization, and WAL durability behind
   a deterministic `ReplicaLog` / `StateMachine` boundary. Flushing, compaction, SST IDs, and
   checkpoint contents are pure functions of the committed log—never wall-clock time, random UUIDs,
   or S3 upload timing—so Stage 2 VSR replicas (sharing a VSR crate with `ultragraphdb`) converge
   byte-for-byte at every checkpoint.
6. **Verify before optimizing**: Every new invariant ships with a simulator fault test, model check,
   or benchmark before we tune hot paths.
7. **Safe Rust above `longshore`**: All `unsafe` `io_uring` and SIMD code stays in `longshore`.
   KeelDB crates forbid `unsafe_code`.

### Code Style
- `cargo fmt --check` and `cargo clippy --workspace --all-targets -- -D warnings`
- Keep source files under 400 lines; split by responsibility before reaching that limit
- Keep unit tests in separate files, not inline inside production modules
- Do not add `#[non_exhaustive]` to enums solely to avoid future breaking changes
- Carry Apache-2.0 license headers on source files
- Wrap prose, comments, commits, and specs at 100 columns in ASD-STE100 Simplified Technical English

### Architecture Patterns
- Four workspace crates in Stage 1:
  - `keeldb_format`: zero-alloc on-disk and S3 codecs (WAL frames, SST blocks/footers, manifests)
  - `keeldb_engine`: sans-I/O shard LSM, WAL, block cache, compactor, and S3 tiering state machine
  - `keeldb_wire`: framed binary KV protocol over `longshore_tcp::Net`
  - `keeldb`: server binary, thread-per-core runner, and client library
- Shared VSR consensus crate is Stage 2 (out of scope for Stage 1, designed alongside
  `ultragraphdb`).

### Testing Strategy
- **Hegel** (`hegeltest`): structured property-based tests for codecs, invariants, and differential
  checks
- **Ephyra** (`ephyra`): agentic property-based testing with verified generators (`check_generator`),
  verified shrinkers (`check_shrinker`), targeted search, and `.ephyra/regressions/` replay
- **Deterministic `SimIo` fault injection**: torn WAL writes, power-loss crash recovery, bit flips,
  S3 503/timeout/partial PUTs, TCP resets, dual-replica convergence, and trace-hash determinism
- **`alloc_guard`**: zero-allocation enforcement on hot paths (`longshore_common::io::alloc_guard`)
- **`stateright`**: model checking for WAL recovery, manifest S3 fencing, and checkpoint-pinned GC
  with deliberate mutants (`--cfg keeldb_mutant="..."`)
- **`cargo-mutants`**: mutation testing configured in `.cargo/mutants.toml`
- **`loom`**: reserved for any future cross-thread mailbox or atomic hand-off (Stage 1 single-ring
  shards share no mutable state across threads)
- **Bazel + BuildBuddy**: hermetic builds and CI via `MODULE.bazel`, `.bazelrc`, and
  `buildbuddy.yaml`, alongside Cargo and GitHub Actions CI
- **Real-kernel Linux `io_uring`**: parity tests and benchmarks on dedicated NVMe + S3 hardware
