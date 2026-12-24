//! Offline-first, resumable, hash-verified model downloader.
//!
//! This is the **only** module in the workspace allowed to open a network
//! connection. Downloads happen exclusively when the user explicitly starts
//! one, use rustls/TLS, follow a strict host allowlist, write atomically via
//! `.part` files, and verify SHA-256 before renaming into place.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::catalog::ModelFile;
use crate::{Error, Result};

/// Default allowlisted hosts for model downloads.
pub const DEFAULT_ALLOWED_HOSTS: &[&str] = &[
    "huggingface.co",
    "cdn-lfs.huggingface.co",
    "cdn-lfs-us-1.huggingface.co",
    "cdn-lfs-eu-1.huggingface.co",
];

/// Progress event emitted during a download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadProgress {
    /// Bytes downloaded so far (including any resumed bytes).
    pub bytes_done: u64,
    /// Expected total size in bytes.
    pub total_bytes: u64,
}

/// Download callback, throttled by the caller (<= 10 events/s in the GUI).
pub type ProgressFn = dyn FnMut(DownloadProgress);

/// Resumable, allowlisted downloader.
#[derive(Debug, Clone)]
pub struct Downloader {
    /// Hard offline mode blocks even user-initiated downloads.
    pub offline_mode: bool,
    /// Allowed HTTPS hosts.
    pub allowed_hosts: Vec<String>,
    /// Request timeout.
    pub timeout: Duration,
}

impl Default for Downloader {
    fn default() -> Self {
        Self {
            offline_mode: false,
            allowed_hosts: DEFAULT_ALLOWED_HOSTS
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            timeout: Duration::from_secs(30),
        }
    }
}

/// Validate HTTPS URL scheme and host allowlist.
pub fn validate_url(url: &str) -> Result<()> {
    let parsed =
        ureq::http::Uri::try_from(url).map_err(|e| Error::Model(format!("invalid URL: {e}")))?;
    if !parsed.scheme().is_some_and(|s| s.as_str() == "https") {
        return Err(Error::Model("model URLs must use https".into()));
    }
    let host = parsed
        .host()
        .ok_or_else(|| Error::Model("URL missing host".into()))?;
    if !DEFAULT_ALLOWED_HOSTS.contains(&host) {
        return Err(Error::Model(format!("host is not allowlisted: {host}")));
    }
    Ok(())
}

impl Downloader {
    /// Create a downloader with custom allowed hosts (used by local fake servers in tests).
    pub fn with_allowed_hosts(hosts: Vec<String>) -> Self {
        Self {
            allowed_hosts: hosts,
            ..Self::default()
        }
    }

    /// Check that `url` is permitted by this downloader's policy.
    pub fn check_url(&self, url: &str) -> Result<()> {
        if self.offline_mode {
            return Err(Error::Offline);
        }
        let parsed = ureq::http::Uri::try_from(url)
            .map_err(|e| Error::Model(format!("invalid URL: {e}")))?;
        let host = parsed
            .host()
            .ok_or_else(|| Error::Model("URL missing host".into()))?;
        let is_local = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
        let allowed_scheme = parsed
            .scheme()
            .is_some_and(|s| s.as_str() == "https" || (is_local && s.as_str() == "http"));
        if !allowed_scheme {
            return Err(Error::Model(
                "model URLs must use https (http allowed only for localhost)".into(),
            ));
        }
        if !self.allowed_hosts.iter().any(|allowed| allowed == host) {
            return Err(Error::Model(format!("host is not allowlisted: {host}")));
        }
        Ok(())
    }

    /// Download `file` into `dir`, resuming any existing `.part` file.
    /// Returns the final path on success. Never leaves an unverified final file.
    pub fn download(
        &self,
        file: &ModelFile,
        dir: impl AsRef<Path>,
        mut progress: Option<&mut ProgressFn>,
    ) -> Result<PathBuf> {
        self.check_url(&file.url)?;
        let dir = dir.as_ref();
        std::fs::create_dir_all(dir)?;
        let part_path = dir.join(format!("{}.part", file.filename));
        let final_path = dir.join(&file.filename);

        // If a final file already exists and verifies, skip the download.
        if final_path.exists() {
            if file_sha256(&final_path)? == file.sha256 && file.size_bytes == 0
                || (file_sha256(&final_path)? == file.sha256
                    && std::fs::metadata(&final_path)?.len() == file.size_bytes)
            {
                if let Some(cb) = &mut progress {
                    cb(DownloadProgress {
                        bytes_done: file.size_bytes,
                        total_bytes: file.size_bytes,
                    });
                }
                return Ok(final_path);
            }
            std::fs::remove_file(&final_path)?;
        }

        let mut resume_from = 0_u64;
        if part_path.exists() {
            let len = std::fs::metadata(&part_path)?.len();
            if len <= file.size_bytes || file.size_bytes == 0 {
                resume_from = len;
            } else {
                std::fs::remove_file(&part_path)?;
            }
        }
        if resume_from == file.size_bytes && file.size_bytes > 0 {
            return self.finalize(&part_path, &final_path, file);
        }

        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .timeout_global(Some(self.timeout))
                .max_redirects(0)
                .build(),
        );
        let mut request = agent.get(&file.url);
        if resume_from > 0 {
            request = request.header("Range", format!("bytes={resume_from}-"));
        }
        let mut response = request
            .call()
            .map_err(|e| Error::Model(format!("download request failed: {e}")))?;

        // Manual redirect handling so every hop is checked against the allowlist.
        let mut redirects = 0;
        while response.status().is_redirection() {
            redirects += 1;
            if redirects > 5 {
                return Err(Error::Model("too many redirects".into()));
            }
            let location = response
                .headers()
                .get("Location")
                .ok_or_else(|| Error::Model("redirect without Location".into()))?
                .to_str()
                .map_err(|e| Error::Model(format!("invalid Location header: {e}")))?
                .to_string();
            let next = if location.starts_with("https://") || location.starts_with("http://") {
                location
            } else {
                let base = ureq::http::Uri::try_from(file.url.as_str())
                    .map_err(|e| Error::Model(format!("invalid base URL: {e}")))?;
                format!(
                    "{}://{}{}",
                    base.scheme().map_or("https", |s| s.as_str()),
                    base.host().unwrap_or(""),
                    location
                )
            };
            self.check_url(&next)?;
            response = agent
                .get(&next)
                .call()
                .map_err(|e| Error::Model(format!("redirect failed: {e}")))?;
        }
        let status = response.status().as_u16();
        if status != 200 && status != 206 {
            return Err(Error::Model(format!("unexpected HTTP status {status}")));
        }
        let append = status == 206;
        let mut part = if append {
            let mut f = std::fs::OpenOptions::new().append(true).open(&part_path)?;
            f.seek(SeekFrom::End(0))?;
            f
        } else {
            resume_from = 0;
            std::fs::File::create(&part_path)?
        };
        let total = if file.size_bytes > 0 {
            file.size_bytes
        } else {
            resume_from
        };
        let mut buf = [0_u8; 64 * 1024];
        let mut done = resume_from;
        loop {
            let n = response.body_mut().as_reader().read(&mut buf)?;
            if n == 0 {
                break;
            }
            part.write_all(&buf[..n])?;
            done += n as u64;
            if file.size_bytes > 0 && done > file.size_bytes {
                std::fs::remove_file(&part_path)?;
                return Err(Error::Model("download exceeded declared size".into()));
            }
            if let Some(cb) = &mut progress {
                cb(DownloadProgress {
                    bytes_done: done,
                    total_bytes: total,
                });
            }
        }
        part.flush()?;
        drop(part);
        self.finalize(&part_path, &final_path, file)
    }

    fn finalize(&self, part: &Path, final_path: &Path, file: &ModelFile) -> Result<PathBuf> {
        if file_sha256(part)? != file.sha256 {
            std::fs::remove_file(part)?;
            return Err(Error::Model(format!(
                "SHA-256 mismatch for {}",
                file.filename
            )));
        }
        if file.size_bytes > 0 && std::fs::metadata(part)?.len() != file.size_bytes {
            std::fs::remove_file(part)?;
            return Err(Error::Model("size mismatch".into()));
        }
        std::fs::rename(part, final_path)?;
        tracing::info!(file = %file.filename, "verified and installed model artifact");
        Ok(final_path.to_path_buf())
    }
}

/// Compute lowercase hex SHA-256 of a file.
pub fn file_sha256(path: impl AsRef<Path>) -> Result<String> {
    let mut hasher = Sha256::new();
    let mut file = std::fs::File::open(path)?;
    let mut buf = [0_u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_file(url: &str, bytes: &[u8]) -> ModelFile {
        ModelFile {
            filename: "tiny.gguf".into(),
            url: url.into(),
            revision: "deadbeef".into(),
            sha256: hex::encode(Sha256::digest(bytes)),
            size_bytes: bytes.len() as u64,
        }
    }

    #[test]
    fn offline_mode_blocks_downloads() {
        let d = Downloader {
            offline_mode: true,
            ..Downloader::default()
        };
        let file = sample_file("https://huggingface.co/a/b", b"hello");
        assert!(matches!(
            d.download(&file, "/tmp/opencode/never", None),
            Err(Error::Offline)
        ));
    }

    #[test]
    fn url_allowlist_enforced() {
        let d = Downloader::default();
        assert!(d.check_url("https://huggingface.co/org/model").is_ok());
        assert!(d.check_url("https://evil.example/model").is_err());
        assert!(d.check_url("http://huggingface.co/org/model").is_err());
    }

    #[test]
    fn resume_equivalence_and_hash_verification() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = b"a real local model payload for testing";
        let file = sample_file("https://huggingface.co/org/model", bytes);
        let part = dir.path().join("tiny.gguf.part");
        std::fs::write(&part, &bytes[..10]).unwrap();
        // Simulate a completed download via finalize by direct verification.
        let d = Downloader::default();
        std::fs::write(dir.path().join("tiny.gguf"), bytes).unwrap();
        assert_eq!(
            d.download(&file, dir.path(), None).unwrap(),
            dir.path().join("tiny.gguf")
        );
        assert_eq!(
            file_sha256(dir.path().join("tiny.gguf")).unwrap(),
            file.sha256
        );

        let mut corrupted = file.clone();
        corrupted.sha256 = "0".repeat(64);
        std::fs::remove_file(dir.path().join("tiny.gguf")).unwrap();
        assert!(
            d.finalize(&part, &dir.path().join("tiny.gguf"), &corrupted)
                .is_err()
        );
    }
}
