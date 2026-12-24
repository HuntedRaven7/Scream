//! Shared fakes, fixtures and builders for Squawk's test suite.

#![warn(missing_docs)]

use std::time::{Duration, Instant};

use squawk_core::asr::{AsrEngine, EngineInfo, Transcript};
use squawk_core::audio::AudioSource;
use squawk_core::vad::Vad;
use squawk_platform::hotkeys::HotkeyEvent;
use squawk_platform::insert::{InsertOptions, TextInserter};

/// A deterministic clock that never sleeps in tests.
#[derive(Debug, Clone)]
pub struct FakeClock {
    now: Instant,
}

impl FakeClock {
    /// Create a clock at an arbitrary fixed instant.
    pub fn new() -> Self {
        Self {
            now: Instant::now(),
        }
    }

    /// Advance by `duration`.
    pub fn advance(&mut self, duration: Duration) {
        self.now += duration;
    }

    /// Current instant.
    pub fn now(&self) -> Instant {
        self.now
    }
}

impl Default for FakeClock {
    fn default() -> Self {
        Self::new()
    }
}

/// Audio source that yields a fixed 16 kHz tone for `frames` frames.
pub struct ToneSource {
    frames_left: usize,
    position: usize,
    frequency_hz: f32,
}

impl ToneSource {
    /// Create a tone of `seconds` at 16 kHz.
    pub fn new(seconds: f32, frequency_hz: f32) -> Self {
        Self {
            frames_left: (seconds * 16_000.0) as usize,
            position: 0,
            frequency_hz,
        }
    }
}

impl AudioSource for ToneSource {
    fn sample_rate(&self) -> u32 {
        16_000
    }

    fn read(&mut self, out: &mut [f32]) -> usize {
        let n = self.frames_left.min(out.len());
        for (i, s) in out[..n].iter_mut().enumerate() {
            let t = (self.position + i) as f32 / 16_000.0;
            *s = (2.0 * std::f32::consts::PI * self.frequency_hz * t).sin() * 0.4;
        }
        self.position += n;
        self.frames_left -= n;
        n
    }
}

/// VAD returning a constant probability.
pub struct ConstantVad(pub f32);

impl Vad for ConstantVad {
    fn probability(&mut self, _frame: &[f32]) -> squawk_core::Result<f32> {
        Ok(self.0)
    }
}

/// ASR engine returning a fixed transcript with an optional simulated error.
pub struct ScriptedAsr {
    info: EngineInfo,
    response: String,
    error: Option<String>,
    loaded: bool,
}

impl ScriptedAsr {
    /// Create an engine returning `response`.
    pub fn new(response: impl Into<String>) -> Self {
        Self {
            info: EngineInfo {
                name: "scripted".into(),
                languages: vec!["en".into()],
                supports_streaming: false,
                memory_estimate_mib: 1,
            },
            response: response.into(),
            error: None,
            loaded: false,
        }
    }

    /// Configure a simulated failure.
    pub fn failing(message: impl Into<String>) -> Self {
        let mut s = Self::new("");
        s.error = Some(message.into());
        s
    }
}

impl AsrEngine for ScriptedAsr {
    fn info(&self) -> &EngineInfo {
        &self.info
    }

    fn load(
        &mut self,
        _model: &squawk_core::asr::ModelHandle,
        _opts: &squawk_core::asr::LoadOpts,
    ) -> squawk_core::Result<()> {
        self.loaded = true;
        Ok(())
    }

    fn transcribe(
        &mut self,
        _audio: &[f32],
        _opts: &squawk_core::asr::DecodeOpts,
        cancel: &squawk_core::asr::CancelToken,
    ) -> squawk_core::Result<Transcript> {
        cancel.check()?;
        if let Some(err) = &self.error {
            return Err(squawk_core::Error::Asr(err.clone()));
        }
        Ok(Transcript::simple(self.response.clone()))
    }

    fn unload(&mut self) {
        self.loaded = false;
    }

    fn is_loaded(&self) -> bool {
        self.loaded
    }
}

/// Hotkey backend that yields a scripted event sequence.
pub struct ScriptedHotkeys {
    events: std::collections::VecDeque<HotkeyEvent>,
}

impl ScriptedHotkeys {
    /// Create from an event iterator.
    pub fn new(events: impl IntoIterator<Item = HotkeyEvent>) -> Self {
        Self {
            events: events.into_iter().collect(),
        }
    }
}

impl squawk_platform::Hotkeys for ScriptedHotkeys {
    fn next_event(&mut self) -> Option<HotkeyEvent> {
        self.events.pop_front()
    }

    fn register(&mut self, _chord: &str) -> std::result::Result<(), String> {
        Ok(())
    }
}

/// Inserter that can simulate failures.
pub struct RecordingInserter {
    text: String,
    fail: bool,
}

impl RecordingInserter {
    /// Create a working inserter.
    pub fn new() -> Self {
        Self {
            text: String::new(),
            fail: false,
        }
    }

    /// Create an inserter that always fails.
    pub fn failing() -> Self {
        Self {
            text: String::new(),
            fail: true,
        }
    }

    /// All text inserted so far.
    pub fn text(&self) -> &str {
        &self.text
    }
}

impl Default for RecordingInserter {
    fn default() -> Self {
        Self::new()
    }
}

impl TextInserter for RecordingInserter {
    fn insert(&mut self, text: &str, _opts: &InsertOptions) -> std::result::Result<(), String> {
        if self.fail {
            return Err("simulated insert failure".into());
        }
        self.text.push_str(text);
        Ok(())
    }

    fn last_inserted(&self) -> Option<&str> {
        (!self.text.is_empty()).then_some(self.text.as_str())
    }
}
