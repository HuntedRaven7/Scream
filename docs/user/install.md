# Install

Squawk is distributed without bundled models; your first run downloads only the model you choose.

## Linux
- Wayland first (GNOME, KDE, Sway, Hyprland) and X11 supported. See [../PLATFORMS.md](../PLATFORMS.md) for compositor hotkey bindings.
- Install from `.deb`, `.rpm` or AppImage once release artifacts are published; `cargo build -p squawk-app --release` for source builds.

## macOS (Apple Silicon) — unsigned
Release builds are **unsigned and not notarized** (#40). macOS Gatekeeper will warn that the app is from an unidentified developer.
1. Verify the release `SHA256SUMS.txt` entry and cosign signature first.
2. Open Finder → right-click the app → **Open** → **Open** to allow it once.
   Alternatively remove the quarantine attribute: `xattr -d com.apple.quarantine /Applications/Squawk.app`

## Windows (x64) — unsigned
Release builds are **unsigned** (#40); SmartScreen will show "Windows protected your PC".
1. Verify the SHA-256 hash of the downloaded installer.
2. Click **More info** → **Run anyway**.

## Verify a release
```sh
sha256sum -c SHA256SUMS.txt
cosign verify-blob --signature squawk.sig --certificate squawk.pem Squawk-0.1.0.AppImage
```
