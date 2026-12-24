//! Error taxonomy shared by all Squawk crates.

use thiserror::Error;

/// Errors produced by the local dictation engine.
#[derive(Debug, Error)]
pub enum Error {
    /// Invalid audio data or device configuration.
    #[error("audio error: {0}")]
    Audio(String),
    /// Invalid or unsupported WAV/PCM input.
    #[error("wav error: {0}")]
    Wav(String),
    /// The requested model is unavailable or corrupted.
    #[error("model error: {0}")]
    Model(String),
    /// Speech recognition failed.
    #[error("asr error: {0}")]
    Asr(String),
    /// Recognition was cancelled by the user.
    #[error("cancelled")]
    Cancelled,
    /// Journal read/write or recovery failure.
    #[error("journal error: {0}")]
    Journal(String),
    /// Configuration file is invalid or could not be migrated.
    #[error("config error: {0}")]
    Config(String),
    /// History or dictionary storage failure.
    #[error("storage error: {0}")]
    Storage(String),
    /// Network operation is disabled by hard offline mode.
    #[error("offline mode is enabled")]
    Offline,
    /// I/O failure.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Convenience result alias.
pub type Result<T> = std::result::Result<T, Error>;
