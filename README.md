# Squawk

**Local-first voice dictation.** Press a key, speak, text appears in the focused app. No cloud inference, no telemetry, no accounts — and smooth enough to dictate for five hours straight.

Squawk is inspired by [Handy](https://github.com/cjpais/Handy), [Superwhisper](https://superwhisper.com/) and [Wispr Flow](https://wisprflow.ai/). The implementation is clean-room; Handy is credited for design inspiration and is MIT-licensed.

## Privacy promise

- Inference runs **entirely on your machine**.
- The only permitted network traffic is a model download **you explicitly start**, from an allowlisted Hugging Face host, pinned to an exact revision and SHA-256.
- No telemetry, no crash reporting, no remote fonts/CDNs, no cloud APIs.
- Hard offline mode blocks even model downloads.
- History transcripts are encrypted at rest by default; raw audio is not retained after commit.

Enforced in code (`squawk-core` has no HTTP client), checked by `scripts/check_no_network.py`, `deny.toml`, and a blocked-network E2E test.

## Status

Early implementation: foundations, core engine, CLI, model manager backend and UI are in place. See the [milestones and issues](https://github.com/HuntedRaven7/Squawk/issues) for current scope and known gaps.

## Stack

Rust core (`squawk-core`, `squawk-models`, `squawk-platform`), Tauri 2 shell, React + TypeScript UI. Platform priority: **Linux (Wayland first, X11 supported)**, then macOS Apple Silicon, then Windows x64. See [docs/adr/0001-stack.md](docs/adr/0001-stack.md).

## Build and test

```sh
rustup toolchain install 1.100.1 --component rustfmt,clippy
pnpm install --dir ui
just check         # fmt, clippy, Rust + UI tests
just test          # all unit, property, integration and a11y tests
just e2e           # Playwright E2E (Chromium)
just check         # see just --list for soak, bench, fuzz
```

**Running on Linux:** prefer the self-contained nightly Flatpak:
```sh
flatpak install --user ./squawk-nightly.flatpak
flatpak run dev.squawk.Squawk
```
or download `squawk-desktop-linux` from the latest passing CI run and install `squawk_0.1.0_amd64.deb` with `sudo apt install ./squawk_0.1.0_amd64.deb` (it declares `libwebkit2gtk-4.1-0`, `libsoup-3.0-0`, etc. as dependencies). The raw `squawk-desktop` binary requires x86-64, **GLIBC 2.38+** (Ubuntu 24.04+/26.04) and those shared libraries at runtime. If you do build from source, install `libwebkit2gtk-4.1-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`, `libasound2-dev`, `libpulse-dev` and `libsoup-3.0-dev`.

## License

Apache-2.0. See [LICENSE](LICENSE).
