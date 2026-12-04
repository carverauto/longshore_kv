# longshore_kv

longshore_kv is a [`longshore`](https://github.com/carverauto/longshore)-native, `io_uring`-first distributed key-value store written in Rust.

## Design Goals

- **Single-ring I/O**: One thread per shard drives `longshore_file` (`O_DIRECT`), `longshore_tcp`
  (mTLS), and `longshore_s3` from one completion queue, with no async runtime on the data path.
- **Static memory**: Allocate fixed buffer pools and slab tables at startup. Do not allocate on the
  hot path.
- **Tiered storage**: Commit writes locally through a shared Viewstamped Replication (VSR) log and
  hot NVMe LSM, and offload cold sorted runs and checkpoints to S3-compatible object storage.
- **Deterministic simulation**: Write storage and consensus state machines against `longshore`'s
  `Io` trait so the same code runs on Linux `io_uring`, POSIX `kqueue`/`epoll`, and a seeded fault
  simulator.

## Specifications

Design proposals and specifications live under `openspec/`.

## License

Apache-2.0. See [LICENSE](LICENSE).
