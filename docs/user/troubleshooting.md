# Troubleshooting

- **No dictation hotkey:** on Wayland bind `squawk --toggle` in your compositor; on macOS grant Input Monitoring; on Windows check for shortcut conflicts.
- **Text not inserted:** check clipboard utility (`wl-copy`/`xclip`), try Direct Typing (`wtype`/`xdotool`), and check macOS Accessibility permission.
- **No model downloads:** hard offline mode or host allowlist; use local model import for air-gapped machines.
- **History key lost:** encrypted transcripts cannot be decrypted; delete `history.db` and `history.key` to start fresh.
- **Slow transcription / "catching up":** choose a smaller/faster model or enable eco mode (fewer threads).
