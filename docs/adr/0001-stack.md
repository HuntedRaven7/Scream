# ADR-001: Language and application stack

Status: **Accepted** (#2)

## Context
Squawk needs low-latency audio capture, local ML inference, global hotkeys, synthetic input on three OSes, a model-manager GUI, and a process that stays resident for 5+ hours. Dependencies must be upgradeable via Renovate.

## Decision
- **Rust 2024** for the core (`squawk-core`, `squawk-models`, `squawk-platform`, `squawk-cli`).
- **Tauri 2** for the desktop shell (`squawk-app`).
- **React + TypeScript + Vite** for the UI (`ui/`), with Vitest, Testing Library, fast-check and Playwright.
- Platform priority: **Linux (Wayland first, X11 supported)**, then macOS Apple Silicon, then Windows x64.

## Alternatives considered
Zig (no stable 1.0, thin audio/hotkey/GUI/test/Renovate ecosystem), Swift+C#/WinUI+GTK (three codebases), Electron (RAM and privacy surface), Qt/C++ (memory safety), Flutter (weak desktop OS integration), Python (packaging and GIL).

## Consequences
- `squawk-core` has no Tauri dependency, so most tests run headless without a webview.
- Webview differences per OS require Linux-first E2E coverage.
- Renovate managers cover `cargo`, `npm`/pnpm, `github-actions`, `mise` and `rust-toolchain`.
