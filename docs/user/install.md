# Install

Squawk is distributed without bundled models; your first run downloads only the model you choose.

## Linux
- Wayland first (GNOME, KDE, Sway, Hyprland) and X11 supported. See [../PLATFORMS.md](../PLATFORMS.md) for compositor hotkey bindings.
- **AppImage (recommended for a portable single file):** download `Squawk-*-x86_64.AppImage` from a GitHub Release or from the `appimage` workflow artifact, verify `SHA256SUMS.txt`, then:
  ```sh
  chmod +x Squawk-*-x86_64.AppImage
  ./Squawk-*-x86_64.AppImage
  ```
  Requires FUSE (`libfuse2`) and the WebKitGTK 4.1 runtime libraries; `AppRun` applies the Wayland WebKit workaround automatically.
- **Flatpak alternative:** `flatpak install --user ./squawk-nightly.flatpak`, then `flatpak run dev.squawk.Squawk`.
- **Update checker:** Settings → "Check for updates" (stable or nightly) checks GitHub Releases on click only. No background checks; hard offline mode blocks it. Download and checksum verification remain a manual user action.
- **Alternative:** from the `squawk-desktop-linux` CI artifact, install `squawk_0.1.0_amd64.deb` (`sudo apt install ./squawk_0.1.0_amd64.deb`), which declares WebKitGTK 4.1 / libsoup 3.0 / GTK3 / ALSA as dependencies. The raw `squawk-desktop` binary requires x86-64, GLIBC 2.38+ (Ubuntu 24.04+) and those shared libraries.
- Source builds: `cargo build -p squawk-app --release` with `libwebkit2gtk-4.1-dev`, `libsoup-3.0-dev`, `libasound2-dev`, `libpulse-dev`, `librsvg2-dev`, `libayatana-appindicator3-dev`.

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
