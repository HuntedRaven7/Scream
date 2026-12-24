//! Content-addressed local model store with import, verify and garbage collection.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::catalog::{Catalog, ModelEntry, ModelRole, validate_filename, validate_sha256};
use crate::download::{Downloader, ProgressFn, file_sha256};
use crate::{Error, Result};

/// Safe model container formats only (never pickle).
pub const ALLOWED_EXTENSIONS: &[&str] = &["gguf", "ggml", "onnx", "safetensors"];

/// Persisted default model assignments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelDefaults {
    /// Model ID for accurate final transcription.
    pub final_model: Option<String>,
    /// Model ID for streaming preview.
    pub streaming_model: Option<String>,
    /// Model ID for VAD.
    pub vad_model: Option<String>,
}

impl ModelDefaults {
    /// Get the default for a role.
    pub fn get(&self, role: ModelRole) -> Option<&str> {
        match role {
            ModelRole::Final => self.final_model.as_deref(),
            ModelRole::Streaming => self.streaming_model.as_deref(),
            ModelRole::Vad => self.vad_model.as_deref(),
        }
    }

    /// Set the default for a role.
    pub fn set(&mut self, role: ModelRole, id: Option<String>) {
        match role {
            ModelRole::Final => self.final_model = id,
            ModelRole::Streaming => self.streaming_model = id,
            ModelRole::Vad => self.vad_model = id,
        }
    }
}

/// A verified installed model file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledModel {
    /// Catalog model ID (or `custom:<hash>` for imports).
    pub id: String,
    /// Local filename.
    pub filename: String,
    /// SHA-256 of the installed file.
    pub sha256: String,
    /// Size in bytes.
    pub size_bytes: u64,
}

/// Content-addressed store rooted at `dir`.
pub struct ModelStore {
    dir: PathBuf,
    downloader: Downloader,
}

impl ModelStore {
    /// Open (creating if needed) a model store at `dir`.
    pub fn open(dir: impl AsRef<Path>) -> Result<Self> {
        let dir = dir.as_ref();
        std::fs::create_dir_all(dir)?;
        Ok(Self {
            dir: dir.to_path_buf(),
            downloader: Downloader::default(),
        })
    }

    /// Store root directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Downloader configuration (offline mode, host allowlist).
    pub fn downloader(&self) -> &Downloader {
        &self.downloader
    }

    /// Mutable downloader configuration.
    pub fn downloader_mut(&mut self) -> &mut Downloader {
        &mut self.downloader
    }

    /// Install a catalog model, verifying every artifact.
    pub fn install(
        &self,
        entry: &ModelEntry,
        mut progress: Option<&mut ProgressFn>,
    ) -> Result<Vec<PathBuf>> {
        entry.validate()?;
        self.downloader.check_url(&entry.files[0].url)?;
        let mut paths = Vec::new();
        for file in &entry.files {
            paths.push(
                self.downloader
                    .download(file, &self.dir, progress.as_deref_mut())?,
            );
        }
        Ok(paths)
    }

    /// List installed models verified against a catalog (custom imports are
    /// included with their recorded hash).
    pub fn installed(&self, catalog: &Catalog) -> Result<Vec<InstalledModel>> {
        let mut out = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for entry in &catalog.models {
            for file in &entry.files {
                let path = self.dir.join(&file.filename);
                if path.exists() && file_sha256(&path)? == file.sha256 {
                    seen.insert(file.filename.clone());
                    out.push(InstalledModel {
                        id: entry.id.clone(),
                        filename: file.filename.clone(),
                        sha256: file.sha256.clone(),
                        size_bytes: std::fs::metadata(&path)?.len(),
                    });
                }
            }
        }
        for path in std::fs::read_dir(&self.dir)? {
            let path = path?.path();
            if path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| ALLOWED_EXTENSIONS.contains(&ext))
            {
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_string();
                if !seen.insert(name.clone()) {
                    continue;
                }
                let sha = file_sha256(&path)?;
                out.push(InstalledModel {
                    id: format!("custom:{sha}"),
                    filename: name,
                    sha256: sha,
                    size_bytes: std::fs::metadata(&path)?.len(),
                });
            }
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(out)
    }

    /// Verify all files of a catalog entry on disk.
    pub fn verify(&self, entry: &ModelEntry) -> Result<bool> {
        for file in &entry.files {
            let path = self.dir.join(&file.filename);
            if !path.exists() || file_sha256(&path)? != file.sha256 {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Delete all files belonging to `entry`.
    pub fn delete(&self, entry: &ModelEntry) -> Result<usize> {
        let mut deleted = 0;
        for file in &entry.files {
            let path = self.dir.join(&file.filename);
            if path.exists() {
                std::fs::remove_file(path)?;
                deleted += 1;
            }
            let part = self.dir.join(format!("{}.part", file.filename));
            if part.exists() {
                std::fs::remove_file(part)?;
            }
        }
        Ok(deleted)
    }

    /// Import a local model file for air-gapped machines, validating format
    /// and optional expected SHA-256.
    pub fn import(
        &self,
        source: impl AsRef<Path>,
        expected_sha256: Option<&str>,
    ) -> Result<InstalledModel> {
        let source = source.as_ref();
        let name = source
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| Error::Model("invalid source filename".into()))?;
        validate_filename(name)?;
        let ext = source
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if !ALLOWED_EXTENSIONS.contains(&ext) {
            return Err(Error::Model(format!("unsupported model extension: {ext}")));
        }
        let sha = file_sha256(source)?;
        if let Some(expected) = expected_sha256 {
            validate_sha256(expected)?;
            if !sha.eq_ignore_ascii_case(expected) {
                return Err(Error::Model("imported file hash mismatch".into()));
            }
        }
        let dest = self.dir.join(name);
        if !dest.exists() {
            std::fs::copy(source, &dest)?;
        }
        Ok(InstalledModel {
            id: format!("custom:{sha}"),
            filename: name.to_string(),
            sha256: sha,
            size_bytes: std::fs::metadata(&dest)?.len(),
        })
    }

    /// Remove `.part` files left by cancelled downloads.
    pub fn garbage_collect(&self) -> Result<usize> {
        let mut removed = 0;
        for item in std::fs::read_dir(&self.dir)? {
            let path = item?.path();
            if path.extension().and_then(|s| s.to_str()) == Some("part") {
                std::fs::remove_file(path)?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Resolve the path of a catalog artifact.
    pub fn path_for(&self, filename: &str) -> Result<PathBuf> {
        validate_filename(filename)?;
        Ok(self.dir.join(filename))
    }
}

/// Resolve the default OS data directory for models.
pub fn default_models_dir() -> Result<PathBuf> {
    let dirs = directories::ProjectDirs::from("dev", "squawk", "Squawk")
        .ok_or_else(|| Error::Model("cannot determine OS data directory".into()))?;
    Ok(dirs.data_dir().join("models"))
}

/// Load and save default role assignments.
pub fn load_defaults(path: impl AsRef<Path>) -> Result<ModelDefaults> {
    let path = path.as_ref();
    if !path.exists() {
        return Ok(ModelDefaults::default());
    }
    serde_json::from_slice(&std::fs::read(path)?).map_err(|e| Error::Model(e.to_string()))
}

/// Atomically save default role assignments.
pub fn save_defaults(path: impl AsRef<Path>, defaults: &ModelDefaults) -> Result<()> {
    let path = path.as_ref();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(defaults).map_err(|e| Error::Model(e.to_string()))?,
    )?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn import_verifies_format_and_hash() {
        let dir = tempfile::tempdir().unwrap();
        let store = ModelStore::open(dir.path().join("store")).unwrap();
        let src = dir.path().join("model.gguf");
        std::fs::write(&src, b"GGUF model bytes").unwrap();
        let sha = hex::encode(Sha256::digest(b"GGUF model bytes"));
        let installed = store.import(&src, Some(&sha)).unwrap();
        assert_eq!(installed.sha256, sha);
        assert!(store.path_for("model.gguf").unwrap().exists());

        let bad = dir.path().join("model.pkl");
        std::fs::write(&bad, b"pickle").unwrap();
        assert!(store.import(&bad, None).is_err());
    }
}
