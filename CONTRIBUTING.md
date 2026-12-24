# Contributing

## Setup
```sh
rustup toolchain install 1.100.1 --component rustfmt,clippy
pnpm install --dir ui
# Linux Tauri builds also need webkit2gtk-4.1-dev, ayatana-appindicator3-dev,
# librsvg2-dev, libasound2-dev, libpulse-dev
```

## Workflow
1. Pick an issue from the [master epic](https://github.com/HuntedRaven7/Squawk/issues/38).
2. Branch from `main`; use Conventional Commits (`feat:`, `fix:`, `chore:`, `docs:`).
3. Before pushing: `just check` (and `just e2e` for UI changes).
4. Open a PR linking the issue; CI must be green (`ci-ok`).
5. Squash merge, linear history.

## Rules
Read [AGENTS.md](AGENTS.md). No network code outside `squawk-models`; no transcript/audio logging; every behavior change ships tests and docs.

## Testing layers
See [docs/TESTING.md](docs/TESTING.md).
