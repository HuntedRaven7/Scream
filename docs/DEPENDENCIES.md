# Dependencies and Renovate

Squawk is managed by the **Mend-hosted Renovate app** (activated by merging onboarding PR #1). Config: `renovate.json5`.

## One-click upgrades
Open the **Dependency Dashboard**, tick the PRs you want (or "Create all pending PRs") and Renovate opens them. CI must pass before merge.

- Automerge (when CI is green): GitHub Actions digests, UI dev dependency patch/minor.
- Manual review: Rust runtime deps, audio/ML runtimes (`whisper-rs`, `ort`, `sherpa-onnx`, `rubato`, `cpal`, `ureq`), Tauri major bumps, crypto and `squawk-models` network code.
- Grouped: `tauri`, `react`, `ml runtimes`, `rust`, `github-actions`.
- `minimumReleaseAge: 3 days` (vulnerability alerts bypass it).

All crates inherit versions from `[workspace.dependencies]` so Renovate bumps each dependency once. Tool versions live in `rust-toolchain.toml` and `.mise.toml`.

## Model catalog bumps
Renovate's custom regex manager bumps pinned Hugging Face revisions in `models/catalog.toml`; a maintainer runs the `catalog-rehash` workflow from the Actions tab to recompute SHA-256 and then re-signs the catalog (hosted app has no `postUpgradeTasks`).

## Policy
No new dependency without justification: license (`deny.toml`), maintenance, size, and privacy impact. Never add an HTTP client outside `squawk-models`.
