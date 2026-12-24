---
inclusion: always
---
Privacy enforced by code structure: `squawk-core` has no HTTP client; `scripts/check_no_network.py` and `deny.toml` enforce this in CI. Model files are untrusted input (allow-listed formats, SHA-256 pinned, fuzzed parsers). History encrypted at rest by default. Local IPC uses owner-only sockets. Never log audio or transcripts.
