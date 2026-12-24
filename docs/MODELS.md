# Models

## Catalog format
`models/catalog.toml` lists every downloadable model with:
`id`, `display_name`, `engine`, `family`, `languages`, `quantization`, `license`, `license_url`, `min_ram_mib`, `hardware_tier`, `tags`, and `files[]` where each file pins `filename`, `url` (exact Hugging Face revision), `revision`, `sha256` and `size_bytes`.

Only GGUF, GGML, ONNX and safetensors are accepted. Pickles are rejected. Model files are treated as untrusted input and fuzzed.

## Adding or bumping a model
1. Add or update the pinned revision in `models/catalog.toml` (Renovate can bump the revision via the custom regex manager).
2. Run `just catalog-rehash <model-id>` to recompute SHA-256 and size; CI also validates hashes.
3. Re-sign `models/catalog.toml` with the maintainer's Ed25519 private key (kept out of the repo) and update `models/catalog.toml.sig`. Unsigned or tampered catalogs are rejected at load.
4. Verify `cargo test -p squawk-models` and `cargo test -p squawk-app --lib`.

Hosted Mend Renovate does not support `postUpgradeTasks`; a maintainer comments `/rehash` on the Renovate PR to trigger `.github/workflows/catalog-rehash.yml`.

## Roles
- `final`: accurate offline transcription
- `streaming`: low-latency live preview
- `vad`: voice activity detection

## Air-gapped import
Use "Import a model from file" in the GUI (or `squawk models import <path> --sha256 <hash>`). Imported files are copied into the content-addressed store only after format and hash verification.

## Native runtime dependencies

Optional in-process inference features (`silero-ort`, `asr-ort`, `asr-whisper`)
are off by default so CI stays fast and deterministic. `ort` is currently
pinned to prerelease `2.0.0-rc.15` (ONNX Runtime provides the Silero v5 graph
support that `tract-onnx` lacks); Renovate will move it to a stable 2.x when
available. Enabling native features requires downloading the ONNX Runtime
shared library at build time.
