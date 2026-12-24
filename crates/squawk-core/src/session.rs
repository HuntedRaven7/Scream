//! Pure session state machine, backpressure policy and real-time-factor guard.
//!
//! All transitions are a pure function `(&State, Event) -> (State, Vec<Action>)`
//! so they can be exhaustively property-tested without threads or audio devices.

use serde::{Deserialize, Serialize};

/// Lifecycle state of a dictation session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    /// Not recording.
    Idle,
    /// Activating audio/VAD, waiting for the first frame.
    Arming,
    /// Capturing audio and producing partial/final transcripts.
    Listening,
    /// Flushing the final utterance through ASR.
    Finalizing,
    /// Inserting committed text into the target application.
    Inserting,
    /// Current take discarded by the user; returns to `Idle` on `Reset`.
    Cancelled,
    /// Unrecoverable error; returns to `Idle` on `Reset`.
    Error,
}

/// Input events to the state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// User started a take (hotkey press, toggle, or CLI `--start`).
    Start,
    /// Audio pipeline is ready.
    Armed,
    /// User stopped a take (hotkey release or CLI `--stop`).
    Stop,
    /// User cancelled the current take (Esc or `--cancel`).
    Cancel,
    /// Streaming partial text arrived.
    Partial(String),
    /// A final transcript segment was committed.
    Final(String),
    /// Text insertion completed.
    Inserted,
    /// Text insertion failed with a reason.
    InsertFailed(String),
    /// Arming or capture timed out.
    Timeout,
    /// Pipeline reported an error.
    Failed(String),
    /// Clear `Cancelled`/`Error` and return to `Idle`.
    Reset,
}

/// Side effects emitted by transitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Begin arming the audio pipeline.
    ArmAudio,
    /// Begin capturing.
    StartCapture,
    /// Release audio resources.
    StopCapture,
    /// Discard any partial text and queued audio.
    DiscardTake,
    /// Show partial preview text.
    ShowPartial(String),
    /// Commit final text to the output sink.
    CommitText(String),
    /// Insert accumulated text into the focused app.
    InsertText(String),
    /// Emit a user-visible error message.
    ReportError(String),
    /// Return to idle (clear overlays).
    ClearOverlay,
}

/// Pure session state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionMachine {
    state: State,
    /// Committed text awaiting insertion.
    pending_text: String,
    /// Most recent partial text.
    partial: String,
}

impl Default for SessionMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionMachine {
    /// Create a machine in `Idle`.
    pub fn new() -> Self {
        Self {
            state: State::Idle,
            pending_text: String::new(),
            partial: String::new(),
        }
    }

    /// Current state.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// Text committed during the current take.
    pub fn pending_text(&self) -> &str {
        &self.pending_text
    }

    /// Current partial preview text.
    pub fn partial(&self) -> &str {
        &self.partial
    }

    /// Apply `event`, returning `(new_state, actions)`.
    pub fn transition(&mut self, event: Event) -> (State, Vec<Action>) {
        let mut actions = Vec::new();
        match (&self.state, &event) {
            (State::Idle, Event::Start) => {
                self.state = State::Arming;
                actions.push(Action::ArmAudio);
            }
            (State::Arming, Event::Armed) => {
                self.state = State::Listening;
                actions.push(Action::StartCapture);
            }
            (State::Arming, Event::Stop) => {
                self.discard();
                self.state = State::Idle;
                actions.push(Action::DiscardTake);
                actions.push(Action::ClearOverlay);
            }
            (State::Arming, Event::Cancel) => {
                self.discard();
                self.state = State::Cancelled;
                actions.push(Action::DiscardTake);
                actions.push(Action::ClearOverlay);
            }
            (State::Arming, Event::Timeout | Event::Failed(_)) => {
                let reason = match event {
                    Event::Failed(msg) => msg.clone(),
                    _ => "audio arming timed out".into(),
                };
                self.discard();
                self.state = State::Error;
                actions.push(Action::ReportError(reason));
                actions.push(Action::ClearOverlay);
            }
            (State::Listening, Event::Partial(text)) => {
                self.partial = text.clone();
                actions.push(Action::ShowPartial(text.clone()));
            }
            (State::Listening, Event::Final(text)) => {
                self.partial.clear();
                if !text.is_empty() {
                    self.pending_text.push_str(text);
                    actions.push(Action::CommitText(text.clone()));
                }
            }
            (State::Listening, Event::Stop) => {
                self.state = State::Finalizing;
                self.partial.clear();
                actions.push(Action::StopCapture);
                actions.push(Action::ClearOverlay);
            }
            (State::Listening, Event::Cancel) => {
                self.discard();
                self.state = State::Cancelled;
                actions.push(Action::StopCapture);
                actions.push(Action::DiscardTake);
                actions.push(Action::ClearOverlay);
            }
            (State::Listening, Event::Timeout | Event::Failed(_)) => {
                let text = std::mem::take(&mut self.pending_text);
                let reason = match event {
                    Event::Failed(msg) => msg.clone(),
                    _ => "recording timed out".into(),
                };
                self.partial.clear();
                if !text.is_empty() {
                    self.state = State::Inserting;
                    actions.push(Action::InsertText(text));
                    actions.push(Action::ReportError(reason));
                } else {
                    self.state = State::Error;
                    actions.push(Action::ReportError(reason));
                }
                actions.push(Action::StopCapture);
                actions.push(Action::ClearOverlay);
            }
            (State::Finalizing, Event::Final(text)) => {
                if !text.is_empty() {
                    self.pending_text.push_str(text);
                    actions.push(Action::CommitText(text.clone()));
                }
                self.state = State::Inserting;
                let text = std::mem::take(&mut self.pending_text);
                if !text.is_empty() {
                    actions.push(Action::InsertText(text));
                }
            }
            (State::Finalizing, Event::Inserted) => {
                self.state = State::Inserting;
                let text = std::mem::take(&mut self.pending_text);
                if !text.is_empty() {
                    actions.push(Action::InsertText(text));
                }
            }
            (State::Finalizing, Event::Stop) => {
                self.state = State::Inserting;
                let text = std::mem::take(&mut self.pending_text);
                if !text.is_empty() {
                    actions.push(Action::InsertText(text));
                } else {
                    actions.push(Action::ClearOverlay);
                }
            }
            (State::Finalizing, Event::Cancel) => {
                self.discard();
                self.state = State::Cancelled;
                actions.push(Action::StopCapture);
                actions.push(Action::DiscardTake);
                actions.push(Action::ClearOverlay);
            }
            (State::Finalizing, Event::Failed(msg)) => {
                self.state = State::Error;
                actions.push(Action::DiscardTake);
                actions.push(Action::ReportError(msg.clone()));
                actions.push(Action::ClearOverlay);
            }
            (State::Inserting, Event::Inserted) => {
                self.state = State::Idle;
                actions.push(Action::ClearOverlay);
            }
            (State::Inserting, Event::InsertFailed(msg)) => {
                self.state = State::Error;
                actions.push(Action::ReportError(msg.clone()));
            }
            (State::Inserting, Event::Cancel) => {
                self.discard();
                self.state = State::Cancelled;
                actions.push(Action::DiscardTake);
                actions.push(Action::ClearOverlay);
            }
            (State::Cancelled | State::Error, Event::Reset) => {
                self.discard();
                self.state = State::Idle;
            }
            // Cancel is always honored, even from terminal states.
            (_, Event::Cancel) => {
                self.discard();
                self.state = State::Cancelled;
                actions.push(Action::StopCapture);
                actions.push(Action::DiscardTake);
                actions.push(Action::ClearOverlay);
            }
            // All other events are ignored in the current state.
            (state, _) => {
                tracing::trace!(?state, "ignored event in current state");
            }
        }
        (self.state.clone(), actions)
    }

    fn discard(&mut self) {
        self.pending_text.clear();
        self.partial.clear();
    }
}

/// Backpressure policy when ASR cannot keep up with incoming audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackpressurePolicy {
    /// Grow the on-disk queue; never drop committed audio.
    SpoolToDisk,
    /// Stop accepting new audio and surface a warning.
    PauseCapture,
}

/// Monitors real-time factor (RTF) over a rolling window and suggests a
/// faster model when sustained throughput is insufficient.
#[derive(Debug, Clone)]
pub struct RtfGuard {
    /// RTF above which a warning is raised.
    pub threshold: f32,
    /// Consecutive slow windows required before suggesting a smaller model.
    pub slow_windows: usize,
    consecutive_slow: usize,
}

impl Default for RtfGuard {
    fn default() -> Self {
        Self {
            threshold: 0.8,
            slow_windows: 3,
            consecutive_slow: 0,
        }
    }
}

impl RtfGuard {
    /// Feed one measured window (audio seconds, decode seconds).
    /// Returns `true` when the configured threshold has been sustained.
    pub fn observe(&mut self, audio_seconds: f32, decode_seconds: f32) -> bool {
        let rtf = if audio_seconds > 0.0 {
            decode_seconds / audio_seconds
        } else {
            0.0
        };
        if rtf > self.threshold {
            self.consecutive_slow += 1;
        } else {
            self.consecutive_slow = 0;
        }
        self.consecutive_slow >= self.slow_windows
    }

    /// Reset the rolling counter.
    pub fn reset(&mut self) {
        self.consecutive_slow = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn happy_path_transitions() {
        let mut sm = SessionMachine::new();
        assert_eq!(sm.transition(Event::Start).0, State::Arming);
        assert_eq!(sm.transition(Event::Armed).0, State::Listening);
        sm.transition(Event::Partial("hel".into()));
        let (state, actions) = sm.transition(Event::Final("hello world".into()));
        assert_eq!(state, State::Listening);
        assert!(actions.contains(&Action::CommitText("hello world".into())));
        let (state, _) = sm.transition(Event::Stop);
        assert_eq!(state, State::Finalizing);
        let (state, actions) = sm.transition(Event::Inserted);
        assert_eq!(state, State::Inserting);
        assert!(actions.contains(&Action::InsertText("hello world".into())));
        assert_eq!(sm.transition(Event::Inserted).0, State::Idle);
    }

    #[test]
    fn cancel_is_always_honored() {
        for start in [
            State::Idle,
            State::Arming,
            State::Listening,
            State::Finalizing,
            State::Inserting,
        ] {
            let mut sm = SessionMachine::new();
            sm.state = start;
            sm.pending_text = "secret".into();
            let (state, _) = sm.transition(Event::Cancel);
            assert_eq!(state, State::Cancelled);
            assert!(sm.pending_text().is_empty());
        }
    }

    #[test]
    fn rtf_guard_requires_sustained_slow_windows() {
        let mut guard = RtfGuard::default();
        assert!(!guard.observe(10.0, 9.0));
        assert!(!guard.observe(10.0, 9.0));
        assert!(guard.observe(10.0, 9.0));
        guard.reset();
        assert!(!guard.observe(10.0, 1.0));
    }
}
