//! Hotkey state machine and platform backends.
//!
//! On Wayland, global shortcuts vary by compositor; the recommended universal
//! path is binding `squawk --toggle` in the compositor, which feeds the same
//! `HotkeyEvent` stream through the local IPC socket. Where the compositor
//! implements the XDG GlobalShortcuts portal, `portal::PortalHotkeys`
//! (feature `wayland-portal`) provides a portal-backed backend instead.

use serde::{Deserialize, Serialize};

/// Events produced by any hotkey backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HotkeyEvent {
    /// Primary hotkey pressed.
    Press,
    /// Primary hotkey released.
    Release,
    /// Toggle hotkey activated.
    Toggle,
    /// Cancel hotkey activated.
    Cancel,
    /// Hold duration exceeded the stuck-key timeout.
    Timeout,
}

/// Output commands emitted by the state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyCommand {
    /// Start recording.
    Start,
    /// Stop recording and commit.
    Stop,
    /// Discard the current take.
    Cancel,
    /// No action.
    None,
}

/// Pure state machine that guarantees no stuck-recording state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HotkeyMode {
    /// Hold to talk.
    #[default]
    Hold,
    /// Toggle on/off.
    Toggle,
    /// Hands-free with VAD boundaries.
    HandsFree,
}

/// Tracks press/release/toggle/cancel/timeout interleavings.
#[derive(Debug, Clone)]
pub struct HotkeyStateMachine {
    mode: HotkeyMode,
    pressed: bool,
    active: bool,
}

impl HotkeyStateMachine {
    /// Create a state machine for `mode`.
    pub fn new(mode: HotkeyMode) -> Self {
        Self {
            mode,
            pressed: false,
            active: false,
        }
    }

    /// Whether recording is currently active.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Whether the primary hotkey is physically held.
    pub fn is_pressed(&self) -> bool {
        self.pressed
    }

    /// Apply one event and return the command to send to the session engine.
    pub fn step(&mut self, event: HotkeyEvent) -> HotkeyCommand {
        match event {
            HotkeyEvent::Press => {
                self.pressed = true;
                match self.mode {
                    HotkeyMode::Hold if !self.active => {
                        self.active = true;
                        HotkeyCommand::Start
                    }
                    HotkeyMode::Toggle if !self.active => {
                        self.active = true;
                        HotkeyCommand::Start
                    }
                    _ => HotkeyCommand::None,
                }
            }
            HotkeyEvent::Release => {
                let was_pressed = self.pressed;
                self.pressed = false;
                if was_pressed && self.mode == HotkeyMode::Hold && self.active {
                    self.active = false;
                    return HotkeyCommand::Stop;
                }
                HotkeyCommand::None
            }
            HotkeyEvent::Toggle => {
                self.pressed = false;
                if self.active {
                    self.active = false;
                    HotkeyCommand::Stop
                } else {
                    self.active = true;
                    HotkeyCommand::Start
                }
            }
            HotkeyEvent::Cancel => {
                self.pressed = false;
                self.active = false;
                HotkeyCommand::Cancel
            }
            HotkeyEvent::Timeout => {
                // Stuck-key protection: release and commit if recording.
                self.pressed = false;
                if self.active {
                    self.active = false;
                    HotkeyCommand::Stop
                } else {
                    HotkeyCommand::None
                }
            }
        }
    }

    /// Force-reset state (used on suspend/resume or focus loss).
    pub fn reset(&mut self) {
        self.pressed = false;
        self.active = false;
    }
}

/// A source of global hotkey events.
pub trait Hotkeys: Send {
    /// Poll for the next event without blocking (or block briefly).
    fn next_event(&mut self) -> Option<HotkeyEvent>;
    /// Register the configured primary chord; returns an error on conflict.
    fn register(&mut self, chord: &str) -> std::result::Result<(), String>;
}

/// In-memory hotkey backend for tests and CLI/IPC-driven Wayland compositors.
#[derive(Debug, Default)]
pub struct FakeHotkeys {
    queue: std::collections::VecDeque<HotkeyEvent>,
    registered: Option<String>,
}

impl FakeHotkeys {
    /// Push an event into the fake queue.
    pub fn push(&mut self, event: HotkeyEvent) {
        self.queue.push_back(event);
    }

    /// Chord currently registered.
    pub fn registered(&self) -> Option<&str> {
        self.registered.as_deref()
    }
}

impl Hotkeys for FakeHotkeys {
    fn next_event(&mut self) -> Option<HotkeyEvent> {
        self.queue.pop_front()
    }

    fn register(&mut self, chord: &str) -> std::result::Result<(), String> {
        self.registered = Some(chord.to_string());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hold_never_sticks() {
        let mut sm = HotkeyStateMachine::new(HotkeyMode::Hold);
        assert_eq!(sm.step(HotkeyEvent::Press), HotkeyCommand::Start);
        assert_eq!(sm.step(HotkeyEvent::Cancel), HotkeyCommand::Cancel);
        assert!(!sm.is_active());
        assert_eq!(sm.step(HotkeyEvent::Release), HotkeyCommand::None);
    }

    #[test]
    fn timeout_releases_stuck_key() {
        let mut sm = HotkeyStateMachine::new(HotkeyMode::Hold);
        sm.step(HotkeyEvent::Press);
        assert_eq!(sm.step(HotkeyEvent::Timeout), HotkeyCommand::Stop);
        assert!(!sm.is_pressed());
        assert!(!sm.is_active());
    }
}
