# Testing

## Pyramid

| Layer | Tool | Command | Runs |
|---|---|---|---|
| Unit | `cargo test`, Vitest | `just test` | every PR |
| Property | `proptest` (256 PR / 10k nightly), `fast-check` | `PROPTEST_CASES=10000 cargo test` | PR + nightly |
| Integration | Fakes in `squawk-testkit` | `cargo test -p squawk-core --test pipeline` | every PR |
| Fuzz | `cargo-fuzz` | `just fuzz wav_pcm 60` | nightly |
| E2E | Playwright + axe-core | `just e2e` | every PR |
| Accuracy | `squawk-cli eval` | `squawk eval --manifest ...` | nightly |
| Performance | Criterion | `just bench` | nightly |
| Soak | `squawk-cli soak` | `just soak` | nightly (1 h), weekly (5 h) |
| Security | `cargo-deny`, `check_no_network.py`, CodeQL | CI supply-chain job | PR + nightly |

## Principles
- Hardware, OS and model dependencies sit behind traits; 90% of tests run deterministically without devices.
- Every bug fix lands with a regression test (plus property or fuzz seed where relevant).
- Flaky tests are quarantined and tracked, never retried silently.
- Coverage is a floor; mutation score (`cargo-mutants`, nightly target 80%) is the quality signal.

## Gates (see Questions 5/6, #9)
- Rust: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, all tests, doctests.
- UI: Biome, `tsc --noEmit`, Vitest, Playwright + axe-core.
- Security: `cargo deny check`, `scripts/check_no_network.py`, pinned action SHAs.
- Single aggregating `ci-ok` status check on PRs.

## Fixtures
Tiny synthetic WAVs generated in tests; larger corpora are hash-pinned downloads. No real user transcripts or audio are committed.
