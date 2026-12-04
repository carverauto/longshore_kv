<!-- OPENSPEC:START -->
# OpenSpec Instructions

These instructions are for AI assistants working in this project.

Always open `@/openspec/AGENTS.md` when the request:
- Mentions planning or proposals (words like proposal, spec, change, plan)
- Introduces new capabilities, breaking changes, architecture shifts, or big performance/security work
- Sounds ambiguous and you need the authoritative spec before coding

Use `@/openspec/AGENTS.md` to learn:
- How to create and apply change proposals
- Spec format and conventions
- Project structure and guidelines

Keep this managed block so 'openspec update' can refresh the instructions.

<!-- OPENSPEC:END -->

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
