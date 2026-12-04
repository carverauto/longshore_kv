# Ephyra Property Oracles for KeelDB (Stage 1)

Following Ephyra `STARTUP.md` section 2, these are the five highest-risk invariants in Stage 1
(`keeldb_format` and `keeldb_wire`) and the source of truth for each oracle.

| # | Target | Oracle | Source of Truth |
| --- | --- | --- | --- |
| 1 | WAL frame codec & scanner (`keeldb_format::wal`) | Round-trip + bit-flip detection + torn-tail truncation vs. mid-log corruption error | `storage-format` spec ("Sector-aligned WAL frames with chained checksums") |
| 2 | SST block encoder & reader (`keeldb_format::sst`) | Reference model (`BTreeMap`) equivalence over sorted key-value/tombstone sequences + bit-flip rejection | `storage-format` spec ("Immutable single-footer SST format") |
| 3 | SST footer & bloom filter (`keeldb_format::sst`) | Footer round-trip + bit-flip rejection + zero false negatives on bloom probes | `storage-format` spec ("Immutable single-footer SST format") |
| 4 | Dual-slot `Superblock` (`keeldb_format::superblock`) | Alternating commit crash safety (higher intact epoch wins; torn slot falls back) + bit-flip rejection | `storage-format` spec ("Dual-slot superblock and S3-fenced manifest") |
| 5 | Binary `FrameHeader` (`keeldb_wire`) | Round-trip all `OpCode` variants + `max_body_len` ceiling + bit-flip rejection | `wire-protocol` spec ("Framed binary KV protocol over longshore TCP") |
