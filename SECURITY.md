# Security Policy

## Reporting
Use **GitHub private vulnerability reporting** (Security tab → Report a vulnerability). Do not open public issues for security bugs.

## Supported versions
Latest `main` and `-beta` pre-releases. No backports for older versions during v0.x.

## Privacy guarantees
No cloud inference, no telemetry, no accounts. The only network access is an explicit, allowlisted, hash-pinned model download in `squawk-models`; hard offline mode disables even that. See [docs/PRIVACY.md](docs/PRIVACY.md) and [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md).

## Unsigned builds
macOS and Windows builds are unsigned for v1 (#40). Verify the release SHA-256 and cosign signature before running; see `docs/user/install.md`.
