## ADDED Requirements

### Requirement: Single-ring shard planned on one longshore backend
The system SHALL provide a sans-I/O `ShardEngine` written against `longshore_common::io::Io` that plans its file, S3, and TCP resources onto one `longshore` `Limits` and drives all completions on one thread with no async runtime and no locks on the data path.

#### Scenario: Unified completion queue
- **WHEN** `ShardEngine`, `longshore_file::Files`, `longshore_s3::Store`, and `longshore_tcp::Net` are planned onto one `Limits`
- **THEN** one event loop polls one backend and dispatches completions by token range to each subsystem

#### Scenario: Plan exceeds backend limits
- **WHEN** a shard configuration requests more buffers, file slots, sockets, or in-flight operations than `Limits` permits
- **THEN** planning fails immediately with a typed capacity error before allocating resources

### Requirement: Static memory and zero-copy registered block cache
The system SHALL allocate memtable arenas, in-flight request tables, and block cache metadata at startup, back cached SST blocks with `longshore`'s registered block-aligned buffer pool, and perform zero heap allocations on the data path after startup.

#### Scenario: Hot path passes under allocation guard
- **WHEN** a shard serves `Get`, `Put`, `Delete`, `Batch`, `Cas`, and `Scan` operations, flushes a memtable, and evicts cache chunks under `alloc_guard`
- **THEN** zero heap allocations occur after shard initialization, outside TLS handshakes

#### Scenario: Eviction waits for active holds
- **WHEN** a cached SST block is chosen for eviction while a TCP send holds a reference to its chunk
- **THEN** the chunk stays pinned until the send completes and its hold count drops to zero

### Requirement: Group-committed O_DIRECT WAL and deterministic apply seam
The system SHALL batch concurrent write commands into aligned WAL buffers, commit each batch via linked `O_DIRECT` write and `fdatasync` (`Io::submit_chain`), and apply committed commands only through a pure deterministic `StateMachine::apply(lsn, view, command)` boundary.

#### Scenario: Write acknowledged only after durable commit
- **WHEN** a client submits a `Put`, `Delete`, `WriteBatch`, or `Cas` command
- **THEN** the shard replies with success only after the batch's `fdatasync` completes and `StateMachine::apply` updates the active memtable

#### Scenario: Deterministic replay matches live state
- **WHEN** a sequence of commands is applied live and later replayed from the WAL after a crash
- **THEN** every key, version stamp, and `ApplyOutcome` matches bit-for-bit

### Requirement: Snapshot reads, bounded scans, and paced size-tiered compaction
The system SHALL serve snapshot-consistent point `Get` and bounded `Scan` operations across active memtable, immutable memtable, local NVMe sorted runs, and S3 cold runs, and SHALL run size-tiered compaction incrementally in bounded work quanta per event-loop turn.

#### Scenario: Snapshot isolation during flush and compaction
- **WHEN** a `Scan` iterates across a range while a memtable flushes and compaction replaces older runs
- **THEN** the scan reads a consistent `read_lsn` view and pins its source runs until completion

#### Scenario: Key bounds enforced without growth
- **WHEN** a client submits a key or value exceeding the configured maximum key or inline value size
- **THEN** the engine rejects the request with a typed `TooLarge` error without allocating

### Requirement: VSR-ready deterministic storage, checkpoints, and read-barrier seam
The system SHALL make all state-machine transitions, memtable flushes, compaction triggers, SST IDs, and checkpoint manifests pure deterministic functions of `(op, view, timestamp_ns, command)`—independent of wall-clock time, ambient randomness, and S3 upload or local NVMe eviction timing—and SHALL expose `export_checkpoint`, `install_checkpoint`, and a `ReadBarrier` hook with exact `checkpoint_op` cutoffs so Stage 2 VSR plugs in without altering storage internals.

#### Scenario: Identical replicas under divergent S3 and NVMe schedules
- **WHEN** two independent `ShardEngine` instances apply the same committed command sequence while using different local NVMe eviction limits and S3 upload delays
- **THEN** both instances produce byte-for-byte identical SST files, deterministic SST IDs, manifest records, and `state_digest` at every checkpoint

#### Scenario: Exact checkpoint cutoff excludes newer operations
- **WHEN** a checkpoint closes at `checkpoint_op` while operations with `op > checkpoint_op` arrive
- **THEN** the checkpoint's SSTs contain every operation with `op <= checkpoint_op` and zero operations with `op > checkpoint_op`, allowing a lagging replica to install the checkpoint and resume replay at `checkpoint_op + 1`

#### Scenario: Safe Rust above longshore
- **WHEN** the KeelDB workspace compiles
- **THEN** every KeelDB crate enforces `#![forbid(unsafe_code)]`, delegating all raw `io_uring` and SIMD `unsafe` code to `longshore`

### Requirement: S3 cold tiering, checkpoints, and bulk garbage collection
The system SHALL upload eligible sorted runs to S3 via `longshore_s3::Store`, publish fenced checkpoints, evict local NVMe copies only after S3 manifest durability, and delete unreferenced S3 objects in batches via `erase_many_with`.

#### Scenario: Local NVMe copy retained until S3 manifest commits
- **WHEN** a sorted run uploads to S3 but the process crashes before the manifest commits
- **THEN** recovery retains the local NVMe copy and never loses data

#### Scenario: Pinned checkpoint protects referenced SSTs
- **WHEN** garbage collection runs after compaction replaces an older sorted run that an active checkpoint still references
- **THEN** garbage collection keeps the referenced SSTs in S3 until the checkpoint is released
