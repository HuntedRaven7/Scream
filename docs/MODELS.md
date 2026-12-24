# Models

## Catalog format
`models/catalog.toml` lists every downloadable model with:
`id`, `display_name`, `engine`, `family`, `languages`, `quantization`, `license`, `license_url`, `min_ram_mib`, `hardware_tier`, `tags`, and `files[]` where each file pins `filename`, `url` (exact Hugging Face revision), `revision`, `sha256` and `size_bytes`.

Only GGUF, GGML, ONNX and safetensors are accepted. Pickles are rejected. Model files are treated as untrusted input and fuzzed.

## Adding or bumping a model
1. Add or update the pinned revision in `models/catalog.toml` (Renovate can bump the revision via the custom regex manager).
2. Run `just catalog-rehash <model-id>` to recompute SHA-256 and size; CI also validates hashes.
3. Verify `cargo test -p squawk-models`.

Hosted Mend Renovate does not support `postUpgradeTasks`; a maintainer comments `/rehash` on the Renovate PR to trigger `.github/workflows/catalog-rehash.yml`.

## Roles
- `final`: accurate offline transcription
- `streaming`: low-latency live preview
- `vad`: voice activity detection

## Air-gapped import
Use "Import a model from file" in the GUI (or `squawk models import <path> --sha256 <hash>`). Imported files are copied into the content-addressed store only after format and hash verification.
