# Releasing

Versions follow SemVer with `-beta` GitHub pre-releases for testers. `release-please` maintains `CHANGELOG.md`.

## Unsigned builds (v1)
macOS and Windows builds are **unsigned and not notarized** (#40). Install docs explain Gatekeeper and SmartScreen warnings and how to verify SHA-256 and cosign signatures.

## Release workflow
`.github/workflows/release.yml` builds on Ubuntu 26.04, `macos-latest` (arm64) and `windows-latest`, generates checksums and a CycloneDX SBOM, and creates a draft GitHub Release.

## Checklist
- [ ] 5-hour soak on every OS
- [ ] Manual platform matrix (Wayland GNOME/KDE/Sway/Hyprland, X11, macOS, Windows)
- [ ] Accessibility pass (keyboard-only + screen reader)
- [ ] Security and threat-model review, `cargo deny check`
- [ ] Docs freshness and license audit (`cargo-about`)
- [ ] Confirm no models bundled in installers
