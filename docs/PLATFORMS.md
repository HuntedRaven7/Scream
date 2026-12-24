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

The XDG GlobalShortcuts portal path is tracked as a follow-up issue.

## Linux — X11
Global hotkeys via XGrabKey / compositor binding; text insertion via `xclip`/`xsel` + `xdotool`. E2E runs under Xvfb.

## Linux — audio
PipeWire and PulseAudio first (via `cpal` ALSA/JACK backends where needed). Bluetooth headsets may switch to low-quality HFP profile mid-call; Squawk surfaces a banner and reconnects.

## macOS (Apple Silicon)
Requires Microphone, Input Monitoring and Accessibility permissions. Unsigned builds trigger Gatekeeper: right-click Open or remove the quarantine attribute after verifying SHA-256/cosign (see `docs/user/install.md`).

## Windows (x64)
Unsigned builds trigger SmartScreen ("More info → Run anyway") after verifying the release hash. Elevated target windows may block synthetic input.
