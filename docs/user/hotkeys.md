# Hotkeys and recording modes

| Mode | Behavior |
|---|---|
| Hold to talk (default) | Hold the primary hotkey while speaking; release commits |
| Toggle | Press once to start, again to stop |
| Hands-free | VAD decides utterance boundaries |
| Continuous | Long-form session with a scratch document and bounded memory |

Cancel hotkey (default `Escape`) discards the current take. Stuck-key protection commits and releases recording after a hold timeout.

On Wayland, bind `squawk --toggle` in your compositor; see [../PLATFORMS.md](../PLATFORMS.md).
