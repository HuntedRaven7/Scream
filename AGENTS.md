# AGENTS.md — Squawk

Canonical instructions for AI agents working in this repository. Read this before editing anything.

## Purpose and invariants

Squawk is a **fully local, private voice dictation app** (Rust + Tauri 2 + React/TS).

1. **Privacy by construction.** No network code outside `crates/squawk-models`. No telemetry, crash reporting or cloud inference. Never log audio or transcript text (debug logs contain error codes only).
2. **Real-time audio safety.** The audio callback must never allocate, lock for long, or block; it writes into a lock-free SPSC ring buffer only.
3. **Bounded memory for 5-hour sessions.** Cut audio at VAD pauses, transcribe each segment, journal to disk; never hold hours of audio in RAM.
4. **Dependencies are Renovate-managed.** Shared `[workspace.dependencies]`; no ad-hoc version pins in crates.
5. **Tests and docs are part of the definition of done.**

## Repo map

```
crates/squawk-core       audio, VAD, ASR trait, text pipeline, session state machine, journal, config, history
crates/squawk-models     hash-pinned catalog, offline-first downloader (ONLY HTTP client), content-addressed store
crates/squawk-platform   hotkeys, text insertion, permissions and device traits
crates/squawk-app        Tauri 2 shell + typed IPC commands
crates/squawk-cli        squawk binary: IPC control, eval, soak, bench, model management
crates/squawk-testkit    shared fakes, fixtures and deterministic clock
ui/                      React + TypeScript + Vite + Vitest + Playwright
models/catalog.toml      signed, hash-pinned model catalog
fuzz/                    cargo-fuzz targets (separate workspace)
docs/                    architecture, threat model, ADRs, user and contributor docs
```

## Build policy

Builds and heavy verification run in **GitHub Actions CI only**; do not run
local builds or build-heavy checks on the maintainer's machine. Small source
checks (e.g. `cargo fmt --check`, static scripts) are fine.

## Exact commands

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --exclude squawk-app
cargo test -p squawk-app --lib
pnpm --dir ui lint
pnpm --dir ui typecheck
pnpm --dir ui test
VITE_BROWSER_MOCK=1 pnpm --dir ui build
pnpm --dir ui test:e2e
python3 scripts/check_no_network.py
just check              # convenience aggregate
```

## Conventions

- Rust 2024, `#![warn(missing_docs)]` on libraries, workspace lints; no `unsafe` (forbidden workspace-wide).
- TypeScript strict mode, Biome formatting/linting, semantic HTML and WCAG 2.2 AA.
- Conventional Commits; small PRs linked to an issue; linear history.
- Hardware, OS and model dependencies sit behind traits; tests use fakes from `squawk-testkit`.
- Pure logic gets unit + property (`proptest` / `fast-check`) tests; parsers get fuzz targets.

## Never do without asking

1. Add a new dependency without justification (license, maintenance, size, `cargo-deny` pass).
2. Put network code outside `squawk-models`, or weaken `deny.toml`, CSP, capabilities or `scripts/check_no_network.py`.
3. Change `SECURITY.md`, public IPC contracts, config schema, or the catalog format.
4. Disable, skip or weaken a test or CI gate to make a build pass.
5. Edit generated files (lockfiles, catalog hashes) by hand — run `just catalog-rehash` instead.
6. Commit real user transcripts or audio fixtures.

## How to add a model

Add a pinned entry to `models/catalog.toml` with exact revision, SHA-256, size and license; run `just catalog-rehash <id>`; verify `cargo test -p squawk-models`.

## Definition of done

- `just check` is green locally; CI green on the PR.
- Tests cover the behavior (and invariants where logic is pure).
- Docs updated for any behavior change.
- Privacy invariant check passes.
