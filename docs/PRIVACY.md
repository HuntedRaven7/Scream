# Privacy

**Squawk never sends your speech or transcripts to a server.**

## Network

| Purpose | Permitted? | Details |
|---|---|---|
| Speech recognition | No | All ASR runs locally (whisper.cpp / ONNX / external local binary) |
| Telemetry / crash reports | No | Not implemented, and banned in CI |
| Auto-update checks | Off by default | Opt-in manual "Check for updates" button only; contacts `api.github.com` on click for `stable` or `nightly`; no background pings, no telemetry, blocked by hard offline mode |
| Model downloads | Only on explicit user action | HTTPS to allowlisted Hugging Face hosts, exact revision + SHA-256 |
| Remote fonts / CDNs | No | Assets bundled locally; strict CSP |

Hard offline mode (`config.offline_mode`) short-circuits even explicit downloads.

## Disk

- **Transcripts:** encrypted at rest by default (ChaCha20-Poly1305, 256-bit key in OS keychain or `0600` local key file on headless Linux), 30-day retention, explicit "delete everything" with VACUUM.
- **Audio:** never retained after commit unless you opt into `keep_audio`. The rolling crash-recovery journal holds uncommitted segment audio and is pruned after commit.
- **Logs:** no transcript text or audio by default.
- **Clipboard:** saved and restored after paste, with sensitive-clipboard hints where available; direct typing is available as an alternative.

## Technical enforcement

1. `squawk-core`, `squawk-platform`, `squawk-app` and `squawk-cli` have no HTTP client dependency.
2. `scripts/check_no_network.py` fails CI on network APIs outside `squawk-models`.
3. `deny.toml` bans HTTP crates outside the allowed wrapper.
4. Tauri CSP is `default-src 'self'` with no remote content and minimal capabilities (no `shell`/`fs` plugins).
5. Local IPC uses a `0700` directory and a `0600` Unix socket.

See [THREAT_MODEL.md](THREAT_MODEL.md).
