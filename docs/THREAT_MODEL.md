# Threat model

## Assets
- Raw voice audio (microphone stream, uncommitted journal segments)
- Transcripts and history database
- Dictionary, snippets and custom vocabulary
- Clipboard contents

## Actors
- Local malware / curious local apps
- Malicious or corrupted model files
- Compromised dependency in the supply chain
- Network observer on a model download

## STRIDE summary

| Component | threat | Mitigation | Verification |
|---|---|---|---|
| `squawk-core` | Information disclosure / exfiltration | No HTTP client; no transcript/audio logging | `check_no_network.py`, `deny.toml`, blocked-egress E2E |
| `squawk-models` | Tampered model file, malicious host | HTTPS host allowlist, pinned revision + SHA-256, format allowlist (GGUF/GGML/ONNX/safetensors), no pickle | Proptest + fuzz targets, mock-server failure tests |
| `squawk-app` | IPC abuse, remote web content | Strict CSP, minimal capabilities, owner-only socket | Config check, capability review |
| History store | Plaintext transcripts at rest | Store-layer ChaCha20-Poly1305 encryption on by default, key in OS keychain / `0600` fallback | `history.rs` wrong-key and search tests |
| Clipboard | Clipboard manager logging | Save/restore + concealed hints + direct typing option | `insert.rs` tests + manual matrix |
| Journal | Crash leaks uncommitted audio | Segment audio pruned after commit; `keep_audio` off by default | `journal.rs` crash prefix property tests |
| Build pipeline | Dependency compromise | Pinned action SHAs, Renovate `minimumReleaseAge`, `cargo-deny`, SBOM, cosign | CI supply-chain job |

## Out of scope
Root-level malware, physical access to an unlocked machine, compromised OS kernel.

## Disclosure
See [SECURITY.md](../SECURITY.md) and GitHub private vulnerability reporting.
