## ADDED Requirements

### Requirement: Framed binary KV protocol over longshore TCP
The system SHALL serve a length-prefixed binary protocol over `longshore_tcp::Net` supporting pipelined `Get`, `Put`, `Delete`, `Batch`, `Cas`, `Scan`, `Checkpoint`, and `Health` operations with request ID correlation and header CRC-32C validation.

#### Scenario: Pipelined requests match by request ID
- **WHEN** a client pipelines multiple reads and writes on one TCP connection within the configured in-flight limit
- **THEN** each response carries its matching `request_id` and completes without head-of-line allocation

#### Scenario: Zero-copy receive buffer return
- **WHEN** the server processes incoming frames delivered by `ArmedRecv`
- **THEN** it returns every receive ring buffer via `Io::give_back` after framing, including on malformed frames or peer disconnects

#### Scenario: Oversized or malformed frame rejected
- **WHEN** a peer sends a frame with an invalid magic, bad header CRC-32C, or body length above the configured limit
- **THEN** the server rejects the frame with a protocol error and closes the connection cleanly

### Requirement: Mutual TLS and live certificate rotation
The system SHALL support plain TCP and TLS 1.3 mutual authentication (`mTLS`) on client listeners through `longshore_tcp::Net`, including live certificate and trust-store rotation via `Net::set_tls` without restarting the shard.

#### Scenario: Live rotation preserves active connections
- **WHEN** an operator rotates server and client certificates through `Net::set_tls`
- **THEN** existing connections stay open and new handshakes validate against the updated certificates

### Requirement: Thread-per-core shard routing
The system SHALL run one pinned shard thread per configured core, map each key deterministically to one owning shard, and return the owning shard address when a request arrives at a non-owning shard.

#### Scenario: Deterministic shard ownership
- **WHEN** a client queries `Health` or sends a key to the wrong shard
- **THEN** the server reports the deterministic shard map or redirects the client to the owning shard without cross-shard locking
