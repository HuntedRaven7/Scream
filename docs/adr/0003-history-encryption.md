# ADR-003: History encryption and search

Status: **Accepted** (#21, #26)

## Context
Transcripts are sensitive. Encryption at rest is on by default; headless Linux may have no OS secret service.

## Decision
- Store-layer encryption with ChaCha20-Poly1305 and a fresh random 96-bit nonce per transcript row.
- A 256-bit random key is stored in the OS keychain when available, with a `0600` key file fallback on headless Linux (documented).
- **Search tradeoff:** when encryption is enabled, FTS5 is *not* populated with plaintext tokens. Search decrypts rows in memory and filters case-insensitively so no plaintext index is written to disk. When encryption is explicitly disabled, an FTS5 virtual table with triggers is used.

## Consequences
- Search scales linearly with history size; the 30-day retention cap bounds the working set.
- Key loss means transcripts cannot be recovered (by design).
- Opting out is explicit in settings and documented.
