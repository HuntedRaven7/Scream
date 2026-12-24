# Platforms

Linux is first-class: **Wayland first, X11 supported**, then macOS Apple Silicon, then Windows x64.

## Linux — Wayland
Global hotkeys and text injection vary by compositor. Universal path: bind `squawk --toggle` (or `--start` / `--stop` / `--cancel`) in your compositor's shortcut settings; commands travel over the owner-only local socket (`$XDG_RUNTIME_DIR/squawk.sock`). Text insertion uses `wl-copy` + `wtype` with clipboard save/restore.

| Compositor | Global shortcut binding |
|---|---|
| GNOME | Settings → Keyboard → Custom Shortcuts → `squawk --toggle` |
| KDE Plasma | System Settings → Shortcuts → Custom Shortcuts → `squawk --toggle` |
| Sway / wlroots | `bindsym $mod+Space exec squawk --toggle` |
| Hyprland | `bind = $mainMod, Space, exec, squawk --toggle` |

### XDG GlobalShortcuts portal (optional)

With the `wayland-portal` feature enabled, `squawk-platform::portal::PortalHotkeys` implements `Hotkeys` over the XDG GlobalShortcuts portal (`org.freedesktop.portal.GlobalShortcuts`) using `zbus` on the local session bus only — no network access. It creates a portal session, binds the configured XDG Shortcuts trigger (e.g. `<Primary><Alt>Space`), and maps `Activated` / `Deactivated` to `HotkeyEvent::Press` / `Release` in hold mode (or `Toggle` in toggle/hands-free mode).

- Requires `xdg-desktop-portal` with a backend that implements GlobalShortcuts, plus a session bus. Many compositors and portal backends do not implement it yet (for example, COSMIC and older wlroots setups); in those cases `PortalHotkeys::connect` or `register` returns an error instead of failing silently.
- Binding may prompt the user with a portal permissions dialog; a cancelled or rejected response is reported as `PortalError::Unavailable`.
- **Fallback:** bind `squawk --toggle` (or `--start` / `--stop` / `--cancel`) in the compositor's own shortcut settings as shown in the table above. This works on every Wayland compositor and feeds the same hotkey state machine through the owner-only local IPC socket.

## Linux — X11
Global hotkeys via XGrabKey / compositor binding; text insertion via `xclip`/`xsel` + `xdotool`. E2E runs under Xvfb.

## Linux — audio
PipeWire and PulseAudio first (via `cpal` ALSA/JACK backends where needed). Bluetooth headsets may switch to low-quality HFP profile mid-call; Squawk surfaces a banner and reconnects.

## macOS (Apple Silicon)
Requires Microphone, Input Monitoring and Accessibility permissions. Unsigned builds trigger Gatekeeper: right-click Open or remove the quarantine attribute after verifying SHA-256/cosign (see `docs/user/install.md`).

## Windows (x64)
Unsigned builds trigger SmartScreen ("More info → Run anyway") after verifying the release hash. Elevated target windows may block synthetic input.

Local IPC uses an owner-only named pipe `\\.\pipe\squawk-<user>` (`crates/squawk-cli/src/named_pipe.rs`, issue #43) with the same JSON-line protocol as the Unix socket. `PIPE_REJECT_REMOTE_CLIENTS` disables remote SMB access and an explicit DACL grants `GENERIC_ALL` only to the current process token's user SID; `--socket` accepts a custom `\\.\pipe\...` path. Bind `squawk --toggle` in Windows shortcut settings (or a hotkey tool) to drive the daemon.

**Limitation:** named pipes require the pipe object namespace and a Win32 token query; they are unavailable inside some sandboxed/containerized sessions. Non-elevated processes cannot open a pipe created by an elevated daemon (and vice versa) because the DACL names a single account, which is intentional for privacy.
