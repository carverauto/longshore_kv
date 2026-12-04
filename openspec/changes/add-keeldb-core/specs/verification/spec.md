## ADDED Requirements

### Requirement: Deterministic simulation with fault injection and trace hashing
The system SHALL run `ShardEngine` and `keeldb_wire` end-to-end on `longshore_common::io::SimIo` under seeded faults (power loss at any I/O boundary, torn WAL writes, storage bit flips, S3 503 and timeout errors, conditional-PUT fence failures, and TCP resets) and SHALL produce identical state and trace hashes for identical seeds.

#### Scenario: Seed reproducibility
- **WHEN** a fault-injection workload runs twice with the same seed on `SimIo`
- **THEN** both runs produce the same final database digest and I/O event trace hash

#### Scenario: Crash recovery linearizability
- **WHEN** the simulator injects repeated crashes across WAL writes, memtable flushes, compactions, and S3 checkpoint commits
- **THEN** every acknowledged write survives recovery and no unacknowledged partial batch appears

#### Scenario: Dual-replica deterministic convergence
- **WHEN** the simulator feeds the same committed log to two independent `ShardEngine` instances under divergent NVMe eviction and S3 fault schedules and installs a checkpoint from one onto a third cold instance
- **THEN** all three instances agree bit-for-bit on SST checksums, manifest epochs, `state_digest`, and all subsequent `Get` and `Scan` results

### Requirement: Backend parity across SimIo, PosixIo, and UringIo
The system SHALL pass the core engine and wire protocol integration suite on `SimIo`, `PosixIo` (macOS and Linux), and `UringIo` (Linux 6.1+) with identical observable outcomes.

#### Scenario: Cross-backend test suite
- **WHEN** the parity suite executes against `SimIo`, `PosixIo`, and `UringIo`
- **THEN** every KV, crash recovery, S3 checkpoint, and mTLS test passes with matching results

### Requirement: Property-based testing with Hegel and Ephyra plus mutation testing
The system SHALL verify codecs, invariants, and state transitions with Hegel (`hegeltest`) and Ephyra (`ephyra`) property suites—including verified generators and shrinkers (`check_generator`, `check_shrinker`)—and SHALL maintain `.cargo/mutants.toml` for `cargo-mutants` mutation testing.

#### Scenario: Ephyra generators and shrinkers pass self-verification
- **WHEN** `cargo test` runs the Ephyra property suite
- **THEN** every custom generator passes `check_generator`, every custom shrinker passes `check_shrinker`, and every property passes with reproducible seed reporting

#### Scenario: Hegel property tests pass under overflow checks
- **WHEN** `cargo test` runs Hegel property suites with `overflow-checks = true`
- **THEN** round-trip, corruption-detection, and reference-model invariants pass without panic

### Requirement: Stateright model checking with deliberate mutants
The system SHALL verify WAL recovery, S3 manifest fencing, and checkpoint-pinned S3 garbage collection with `stateright` models, and SHALL include at least one deliberate mutant per model that causes the model check to fail.

#### Scenario: Mutant caught by model checker
- **WHEN** the test suite builds a model with a deliberate bug flag enabled (such as deleting a checkpoint-pinned SST or skipping `If-None-Match` fencing)
- **THEN** the `stateright` check finds a counterexample violating the safety invariant
