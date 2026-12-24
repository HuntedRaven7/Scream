---
inclusion: conditional
globs: ["crates/squawk-models/**"]
---
This is the only crate allowed network access. Every URL must be HTTPS on the allowlist, pinned to a revision and SHA-256, resumable and atomically verified. Hard offline mode must short-circuit before any request.
