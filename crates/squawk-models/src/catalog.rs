//! Hash-pinned, signature-verified model catalog.
//!
//! The catalog is checked into the repo at `models/catalog.toml`. Every file
//! entry pins an exact revision and SHA-256 so Renovate can bump revisions and
//! CI can recompute hashes safely.

use std::collections::BTreeSet;
use std::path::Path;

use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// One downloadable artifact of a model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFile {
    /// Filename used in the content-addressed store.
    pub filename: String,
    /// Full HTTPS URL pinned to an exact commit/revision.
    pub url: String,
    /// Exact revision tag or commit SHA.
    pub revision: String,
    /// Expected SHA-256 as lowercase hex.
    pub sha256: String,
    /// Expected size in bytes.
    pub size_bytes: u64,
}

/// A catalog model entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelEntry {
    /// Stable identifier.
    pub id: String,
    /// Human-readable name.
    pub display_name: String,
    /// Engine family (`whisper`, `parakeet`, `sherpa`, `vad`).
    pub engine: String,
    /// Model family name.
    pub family: String,
    /// Languages as ISO-639-1 codes.
    pub languages: Vec<String>,
    /// Quantization label (e.g. `q8`, `fp16`).
    pub quantization: String,
    /// SPDX license identifier.
    pub license: String,
    /// URL of the license text.
    pub license_url: String,
    /// Minimum RAM in MiB.
    pub min_ram_mib: u32,
    /// Recommended hardware tier (`cpu`, `gpu`, `any`).
    pub hardware_tier: String,
    /// Tags for the GUI (`fast`, `accurate`, `streaming`, `recommended`).
    pub tags: Vec<String>,
    /// Artifacts to download.
    pub files: Vec<ModelFile>,
}

impl ModelEntry {
    /// Sum of all file sizes.
    pub fn total_size(&self) -> u64 {
        self.files.iter().map(|f| f.size_bytes).sum()
    }

    /// Validate the entry before exposing it to the downloader.
    pub fn validate(&self) -> Result<()> {
        if self.id.is_empty() || self.files.is_empty() {
            return Err(Error::Model(
                "model entry needs an id and at least one file".into(),
            ));
        }
        let mut names = BTreeSet::new();
        for file in &self.files {
            if !names.insert(&file.filename) {
                return Err(Error::Model(format!(
                    "duplicate filename {}",
                    file.filename
                )));
            }
            validate_sha256(&file.sha256)?;
            validate_filename(&file.filename)?;
            crate::download::validate_url(&file.url)?;
        }
        Ok(())
    }
}

/// Validate a 64-character lowercase hex SHA-256.
pub fn validate_sha256(hash: &str) -> Result<()> {
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Model(format!("invalid SHA-256: {hash}")));
    }
    Ok(())
}

/// Reject path traversal and unsafe characters in model filenames.
pub fn validate_filename(name: &str) -> Result<()> {
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || name == "."
        || name.starts_with('.')
    {
        return Err(Error::Model(format!("unsafe model filename: {name}")));
    }
    Ok(())
}

/// Role a model can be assigned to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    /// Accurate final transcription model.
    Final,
    /// Low-latency streaming preview model.
    Streaming,
    /// Voice activity detection model.
    Vad,
}

/// Parsed catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    /// Catalog schema version.
    pub version: u32,
    /// Model entries.
    pub models: Vec<ModelEntry>,
}

impl Catalog {
    /// Parse and validate a TOML catalog.
    pub fn from_toml(input: &str) -> Result<Self> {
        let catalog: Self =
            toml::from_str(input).map_err(|e| Error::Model(format!("catalog TOML: {e}")))?;
        for model in &catalog.models {
            model.validate()?;
        }
        Ok(catalog)
    }

    /// Load from a file path.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self> {
        Self::from_toml(&std::fs::read_to_string(path)?)
    }

    /// Look up a model by ID.
    pub fn get(&self, id: &str) -> Option<&ModelEntry> {
        self.models.iter().find(|m| m.id == id)
    }

    /// Verify a detached Ed25519 signature (64 raw bytes, hex-encoded) over
    /// the exact catalog bytes using `public_key` (32 raw bytes, hex-encoded).
    pub fn verify_signature(
        catalog_bytes: &[u8],
        signature_hex: &str,
        public_key_hex: &str,
    ) -> Result<()> {
        let sig_bytes =
            hex::decode(signature_hex).map_err(|e| Error::Model(format!("signature hex: {e}")))?;
        let key_bytes = hex::decode(public_key_hex)
            .map_err(|e| Error::Model(format!("public key hex: {e}")))?;
        let sig = Signature::from_slice(&sig_bytes)
            .map_err(|e| Error::Model(format!("invalid signature: {e}")))?;
        let key = VerifyingKey::from_bytes(
            &key_bytes
                .try_into()
                .map_err(|_| Error::Model("invalid public key length".into()))?,
        )
        .map_err(|e| Error::Model(format!("invalid public key: {e}")))?;
        key.verify(catalog_bytes, &sig)
            .map_err(|e| Error::Model(format!("catalog signature verification failed: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
version = 1

[[models]]
id = "whisper-tiny"
display_name = "Whisper Tiny"
engine = "whisper"
family = "whisper-tiny"
languages = ["en"]
quantization = "q8"
license = "MIT"
license_url = "https://example.invalid/license"
min_ram_mib = 256
hardware_tier = "cpu"
tags = ["fast"]

[[models.files]]
filename = "ggml-tiny.bin"
url = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.bin"
revision = "master"
sha256 = "0000000000000000000000000000000000000000000000000000000000000001"
size_bytes = 75_000_000
"#;

    #[test]
    fn parses_and_validates_catalog() {
        let catalog = Catalog::from_toml(SAMPLE).unwrap();
        assert_eq!(catalog.models.len(), 1);
        assert_eq!(
            catalog.get("whisper-tiny").unwrap().total_size(),
            75_000_000
        );
    }

    #[test]
    fn rejects_path_traversal_and_bad_hash() {
        let bad = SAMPLE.replace("ggml-tiny.bin", "../evil.bin");
        assert!(Catalog::from_toml(&bad).is_err());
        let bad = SAMPLE.replace(
            "0000000000000000000000000000000000000000000000000000000000000001",
            "abc",
        );
        assert!(Catalog::from_toml(&bad).is_err());
    }
}
