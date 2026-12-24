//! Platform integrations behind testable traits.
//!
//! Linux (Wayland first, X11 supported) is the primary target, followed by
//! macOS Apple Silicon and Windows x64. Pure state machines and fakes live
//! here so tests never need a compositor, display server or real keystrokes.

#![warn(missing_docs)]

pub mod devices;
pub mod hotkeys;
pub mod insert;
pub mod permissions;
pub mod portal;

pub use hotkeys::{HotkeyEvent, HotkeyStateMachine, Hotkeys};
pub use insert::{InsertOptions, TextInserter};
