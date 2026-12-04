# KeelDB Engineering Rules

## Architecture Principles

1. One thread per shard drives all I/O through `longshore` (`io_uring` on Linux, `kqueue`/`epoll`
   elsewhere). Do not add Tokio or locks to the data path.
2. Allocate buffer pools, slot tables, and caches at startup. Keep the data path allocation-free.
3. Write storage, protocol, and consensus state machines against `longshore`'s `Io` trait so the
   same code runs on real kernels and in the deterministic simulator.
4. Keep source files under 400 lines. Split modules by responsibility before they grow past that
   limit. Keep unit tests in separate files.
5. Do not add `#[non_exhaustive]` to an enum only to avoid a future breaking change. Prefer
   exhaustive matches.

## Specifications

Use OpenSpec (`openspec/`) for architectural changes, new capabilities, and protocol changes.
Validate proposals with `openspec validate --strict` before implementation.

## Writing Style

Wrap prose, comments, commit messages, and specifications at 100 columns. Use ASD-STE100 Simplified
Technical English: active voice, sentences under 30 words, at most two ideas per sentence, and no
filler.
