//! # squawk-models
//!
//! Hash-pinned catalog, offline-first downloader, and content-addressed model
//! store. This is the **only** crate in the workspace permitted to depend on
//! an HTTP client, enforced by `deny.toml` and a CI check.

#![warn(missing_docs)]

pub mod catalog;
pub mod download;
pub mod store;
pub mod updater;

pub use catalog::{Catalog, ModelEntry, ModelFile, ModelRole};
pub use download::{DownloadProgress, Downloader};
pub use store::{InstalledModel, ModelDefaults, ModelStore};
pub use updater::{ReleaseInfo, UpdateChannel};

/// Convenience result alias.
pub type Result<T, E = crate::Error> = std::result::Result<T, E>;

/// Model manager errors.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Model catalog, artifact or store error.
    #[error("model error: {0}")]
    Model(String),
    /// Hard offline mode blocked the operation.
    #[error("offline mode is enabled")]
    Offline,
    /// I/O failure.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}
