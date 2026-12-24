# Squawk development commands. Run `just --list`.

set shell := ["bash", "-euo", "pipefail", "-c"]
set dotenv-load := false

# Format all Rust and UI files
fmt:
    cargo fmt --all
    pnpm --dir ui exec biome check --write src e2e

# Run all fast checks locally (mirrors PR CI)
check: fmt-check clippy test-ui test-rust
    cargo check --workspace --all-targets

fmt-check:
    cargo fmt --check
    pnpm --dir ui lint

clippy:
    cargo clippy --workspace --all-targets -- -D warnings

# Unit, property and integration tests
test-rust:
    cargo test --workspace --exclude squawk-app
    cargo test -p squawk-app --lib

# Frontend unit, property and accessibility tests
test-ui:
    pnpm --dir ui typecheck
    pnpm --dir ui test

# All tests
test: test-rust test-ui

# Build the UI and Tauri desktop shell
build:
    pnpm --dir ui install --frozen-lockfile
    VITE_BROWSER_MOCK=1 pnpm --dir ui build
    cargo build -p squawk-app --release

# End-to-end tests (Playwright browser + IPC harness)
e2e:
    pnpm --dir ui install --frozen-lockfile
    VITE_BROWSER_MOCK=1 pnpm --dir ui build
    pnpm --dir ui exec playwright install chromium
    pnpm --dir ui test:e2e

# Fuzzing smoke run (requires nightly and cargo-fuzz)
fuzz target="wav_pcm" seconds="60":
    cargo +nightly fuzz run {{target}} -- -max_total_time={{seconds}}

# Criterion micro-benchmarks
bench:
    cargo bench -p squawk-cli --bench core_bench

# 5-hour synthetic soak accelerated 10x (use accel=1 before release)
soak seconds="18000" accel="10":
    cargo run -p squawk-cli -- soak --seconds {{seconds}} --accel {{accel}} --out-dir /tmp/opencode/soak

# Build documentation
docs:
    cargo doc --workspace --no-deps
    mdbook build docs

# Check privacy invariant: HTTP clients only in squawk-models
privacy-check:
    python3 scripts/check_no_network.py

# Refresh model catalog SHA-256 hashes after a Renovate revision bump
catalog-rehash model_id:
    python3 scripts/catalog_rehash.py {{model_id}}

# Validate Renovate configuration
renovate-check:
    npx --yes --package renovate -- renovate-config-validator renovate.json5
