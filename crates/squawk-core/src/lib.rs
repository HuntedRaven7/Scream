//! # squawk-core
//!
//! Local-first dictation engine with no UI, no Tauri dependency, and no network
//! code. Everything in this crate is deterministic given its inputs so that the
//! audio pipeline, segmentation, session state machine, journal, history and
//! text pipeline can be tested without microphones, GPUs or a webview.
//!
//! ## Privacy invariant
//! This crate must never depend on an HTTP client, and must never log audio or
//! transcript text.

#![warn(missing_docs)]

pub mod asr;
pub mod audio;
pub mod config;
pub mod history;
pub mod journal;
pub mod longform;
pub mod session;
pub mod text;
pub mod vad;

pub use error::{Error, Result};

mod error;
