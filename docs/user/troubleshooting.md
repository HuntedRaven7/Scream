# Troubleshooting

- **No dictation hotkey:** on Wayland bind `squawk --toggle` in your compositor; on macOS grant Input Monitoring; on Windows check for shortcut conflicts.
- **Text not inserted:** check clipboard utility (`wl-copy`/`xclip`), try Direct Typing (`wtype`/`xdotool`), and check macOS Accessibility permission.
- **No model downloads:** hard offline mode or host allowlist; use local model import for air-gapped machines.
- **History key lost:** encrypted transcripts cannot be decrypted; delete `history.db` and `history.key` to start fresh.
- **Slow transcription / "catching up":** choose a smaller/faster model or enable eco mode (fewer threads).

## App closes immediately on Wayland with `Error 71 (Protocol error)`

WebKitGTK 2.54 (GNOME 49–51 Flatpak runtimes) can hit a Wayland explicit-sync
bug on NVIDIA/egl-wayland: `Gdk-Message: Error 71 (Protocol error) dispatching
to Wayland display`. Squawk sets `WEBKIT_DISABLE_DMABUF_RENDERER=1` by default
(both in the Flatpak and on Wayland startup) to avoid it.

If you want to keep hardware-accelerated DMABUF rendering on NVIDIA, override it:

```sh
flatpak override --user --env=WEBKIT_DISABLE_DMABUF_RENDERER=0 \
  --env=__NV_DISABLE_EXPLICIT_SYNC=1 dev.squawk.Squawk
```

## Flatpak shows `GDBus.Error:org.freedesktop.portal.Error.NotAllowed`

On Flatpak 1.16+ (portal v7+), WebKitGTK starts nested web-process sandboxes
using the app's GLib ID. Squawk registers an unregistered `GApplication` with
`$FLATPAK_ID` at startup so WebKit uses `dev.squawk.Squawk`. If your older
portal still rejects it, disable WebKit's nested web sandbox (the app remains
inside the Flatpak sandbox):

```sh
flatpak override --user --env=WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1 dev.squawk.Squawk
```

## App appears to hang on launch (no window)

If `squawk-desktop` or `flatpak run dev.squawk.Squawk` stays running with no
visible window, first check your graphical session and then read the startup
milestones printed to stderr. These messages are fixed strings and never contain
audio or transcripts.

1. Check that a display server is available:

   ```sh
   printf 'WAYLAND_DISPLAY=%s DISPLAY=%s XDG_SESSION_TYPE=%s\n' \
     "$WAYLAND_DISPLAY" "$DISPLAY" "$XDG_SESSION_TYPE"
   ```

   On Wayland, `WAYLAND_DISPLAY` should be set (e.g. `wayland-0`); on X11,
   `DISPLAY` should be set (e.g. `:0`). If both are empty, launch Squawk from a
   graphical desktop session — not a plain SSH/TTY shell or CI runner without
   an X/Wayland server.

2. Run with debug logging and capture stderr:

   ```sh
   RUST_LOG=debug ./squawk-desktop
   # or, for the nightly Flatpak:
   RUST_LOG=debug flatpak run dev.squawk.Squawk
   ```

   For GTK/WebKitGTK/portal diagnostics, add `G_MESSAGES_DEBUG=all`:

   ```sh
   G_MESSAGES_DEBUG=all flatpak run dev.squawk.Squawk
   ```

3. Expected startup markers (in order):

   ```
   squawk: starting
   squawk: display environment: wayland=true x11=false
   squawk: state initialized
   squawk: event loop started
   squawk: window created
   squawk: webview ready
   ```

   Where it stops localizes the problem:

   - `no Wayland or X11 display`: no display server was visible to the app.
   - Stops before `state initialized`: config/data directory initialization
     failed; the preceding `squawk:` line reports the error category.
   - Stops after `window created` but before `webview ready`: WebKitGTK or the
     bundled frontend failed to load; `G_MESSAGES_DEBUG=all` shows portal/GTK
     errors.
   - Reaches `webview ready` with no window: verify the compositor has not
     hidden/minimized the Squawk window and that `flatpak info --show-permissions
     dev.squawk.Squawk` lists `wayland`, `fallback-x11`, `ipc`, and `session-bus`.

4. To confirm a background instance is running:

   ```sh
   pgrep -a -f squawk-desktop
   ```

   Closing the main Squawk window should terminate the process; if it remains,
   send `SIGTERM` and report the last `squawk:` marker.
