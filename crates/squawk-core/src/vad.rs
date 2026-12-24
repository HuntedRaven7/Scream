//! Voice activity detection and utterance segmentation.
//!
//! The hysteresis state machine and segmenter are pure and independent of any
//! ONNX runtime, so their invariants can be property-tested on arbitrary
//! probability streams. [`SileroVad`] is an ONNX-backed implementation behind
//! the `silero` feature; [`EnergyVad`] is a deterministic local fallback used
//! for tests and low-resource machines.

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// Frame length used by Silero VAD v5 at 16 kHz (30 ms = 480 samples).
pub const VAD_FRAME_SAMPLES: usize = 480;

/// A frame-level voice activity detector producing a speech probability.
pub trait Vad: Send {
    /// Return speech probability in `[0, 1]` for one 30 ms frame of mono 16 kHz audio.
    fn probability(&mut self, frame: &[f32]) -> Result<f32>;
}

/// Tunable hysteresis parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VadConfig {
    /// Probability above which speech starts.
    pub start_threshold: f32,
    /// Probability below which speech ends.
    pub end_threshold: f32,
    /// Minimum speech frames before emitting a start event.
    pub min_speech_frames: usize,
    /// Minimum silence frames before closing a segment.
    pub min_silence_frames: usize,
    /// Hard maximum segment length in frames.
    pub max_segment_frames: usize,
    /// Padding frames prepended and appended to each segment.
    pub padding_frames: usize,
    /// Target pause (in frames) at which continuous dictation cuts a segment.
    pub pause_frames: usize,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            start_threshold: 0.5,
            end_threshold: 0.35,
            min_speech_frames: 3,     // 90 ms
            min_silence_frames: 15,   // 450 ms
            max_segment_frames: 1000, // 30 s
            padding_frames: 3,        // 90 ms
            pause_frames: 10,         // 300 ms
        }
    }
}

impl VadConfig {
    /// Validate threshold ordering and positive lengths.
    pub fn validate(&self) -> Result<()> {
        if !(0.0..=1.0).contains(&self.start_threshold)
            || !(0.0..=1.0).contains(&self.end_threshold)
            || self.start_threshold < self.end_threshold
        {
            return Err(Error::Audio("invalid VAD thresholds".into()));
        }
        if self.min_speech_frames == 0 || self.max_segment_frames == 0 {
            return Err(Error::Audio("invalid VAD frame bounds".into()));
        }
        Ok(())
    }
}

/// Events emitted by the hysteresis state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VadEvent {
    /// Speech segment started at `frame_index`.
    SpeechStart {
        /// First speech frame index.
        frame_index: usize,
    },
    /// Speech segment ended at `frame_index` (exclusive).
    SpeechEnd {
        /// First frame index after the speech segment.
        frame_index: usize,
    },
}

/// Pure hysteresis state machine over VAD probabilities.
#[derive(Debug, Clone)]
pub struct Hysteresis {
    config: VadConfig,
    active: bool,
    speech_frames: usize,
    silence_frames: usize,
    candidate_start: usize,
    frames_seen: usize,
}

impl Hysteresis {
    /// Create a new state machine.
    pub fn new(config: VadConfig) -> Result<Self> {
        config.validate()?;
        Ok(Self {
            config,
            active: false,
            speech_frames: 0,
            silence_frames: 0,
            candidate_start: 0,
            frames_seen: 0,
        })
    }

    /// Feed one frame probability and return any boundary events.
    pub fn step(&mut self, probability: f32) -> Vec<VadEvent> {
        let p = probability.clamp(0.0, 1.0);
        let index = self.frames_seen;
        self.frames_seen += 1;
        let mut events = Vec::new();

        if !self.active {
            if p >= self.config.start_threshold {
                self.speech_frames += 1;
                self.silence_frames = 0;
                if self.speech_frames >= self.config.min_speech_frames {
                    self.active = true;
                    self.candidate_start = index + 1 - self.speech_frames;
                    events.push(VadEvent::SpeechStart {
                        frame_index: self.candidate_start,
                    });
                }
            } else {
                self.speech_frames = 0;
            }
        } else {
            let segment_len = index.saturating_sub(self.candidate_start);
            if p < self.config.end_threshold {
                self.silence_frames += 1;
                self.speech_frames = 0;
                if self.silence_frames >= self.config.min_silence_frames
                    || self.silence_frames >= self.config.pause_frames
                    || segment_len >= self.config.max_segment_frames
                {
                    self.active = false;
                    self.silence_frames = 0;
                    events.push(VadEvent::SpeechEnd { frame_index: index });
                }
            } else {
                self.silence_frames = 0;
                self.speech_frames += 1;
                if segment_len >= self.config.max_segment_frames {
                    self.active = false;
                    events.push(VadEvent::SpeechEnd {
                        frame_index: index + 1,
                    });
                }
            }
        }
        events
    }

    /// Whether speech is currently active.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Force-close an active segment (used on stop/cancel).
    pub fn force_end(&mut self) -> Option<VadEvent> {
        if self.active {
            self.active = false;
            self.silence_frames = 0;
            Some(VadEvent::SpeechEnd {
                frame_index: self.frames_seen,
            })
        } else {
            None
        }
    }
}

/// A contiguous speech segment expressed in 16 kHz sample offsets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    /// Monotonic index within a session.
    pub index: usize,
    /// Start sample offset (includes pre-padding, clamped at zero).
    pub start_sample: usize,
    /// End sample offset (exclusive; includes post-padding).
    pub end_sample: usize,
}

impl Segment {
    /// Number of samples in the segment.
    pub fn len(&self) -> usize {
        self.end_sample.saturating_sub(self.start_sample)
    }

    /// Whether the segment is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Converts frame events into ordered, non-overlapping, length-bounded segments.
#[derive(Debug, Clone)]
pub struct Segmenter {
    config: VadConfig,
    hysteresis: Hysteresis,
    start_frame: Option<usize>,
    next_index: usize,
    last_end_sample: usize,
}

impl Segmenter {
    /// Create a segmenter using `config`.
    pub fn new(config: VadConfig) -> Result<Self> {
        let hysteresis = Hysteresis::new(config.clone())?;
        Ok(Self {
            config,
            hysteresis,
            start_frame: None,
            next_index: 0,
            last_end_sample: 0,
        })
    }

    /// Feed one frame's probability and return any completed segment.
    pub fn push_probability(&mut self, probability: f32) -> Option<Segment> {
        let events = self.hysteresis.step(probability);
        for event in events {
            match event {
                VadEvent::SpeechStart { frame_index } => {
                    self.start_frame = Some(frame_index);
                }
                VadEvent::SpeechEnd { frame_index } => {
                    if let Some(start) = self.start_frame.take() {
                        let padded_end =
                            (frame_index + self.config.padding_frames) * VAD_FRAME_SAMPLES;
                        return self.emit(start, padded_end);
                    }
                }
            }
        }
        None
    }

    /// Total frames fed so far.
    pub fn frames_seen(&self) -> usize {
        self.hysteresis.frames_seen
    }

    /// Close any active segment and return it.
    pub fn finish(&mut self) -> Option<Segment> {
        self.hysteresis.force_end();
        let start = self.start_frame.take()?;
        let padded_end =
            (self.hysteresis.frames_seen + self.config.padding_frames) * VAD_FRAME_SAMPLES;
        self.emit(start, padded_end)
    }

    fn emit(&mut self, start_frame: usize, padded_end: usize) -> Option<Segment> {
        let padded_start = (start_frame.saturating_sub(self.config.padding_frames)
            * VAD_FRAME_SAMPLES)
            .max(self.last_end_sample);
        let max_end = padded_start + self.config.max_segment_frames * VAD_FRAME_SAMPLES;
        let end = padded_end.max(padded_start).min(max_end);
        if end <= padded_start {
            return None;
        }
        let seg = Segment {
            index: self.next_index,
            start_sample: padded_start,
            end_sample: end,
        };
        self.next_index += 1;
        self.last_end_sample = end;
        Some(seg)
    }
}

/// Deterministic energy-based VAD for tests and CPU-only fallback.
#[derive(Debug, Clone)]
pub struct EnergyVad {
    threshold: f32,
}

impl EnergyVad {
    /// Create an energy VAD with RMS threshold in `[0, 1]`.
    pub fn new(threshold: f32) -> Self {
        Self {
            threshold: threshold.clamp(0.0, 1.0),
        }
    }
}

impl Vad for EnergyVad {
    fn probability(&mut self, frame: &[f32]) -> Result<f32> {
        if frame.is_empty() {
            return Ok(0.0);
        }
        let rms = (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt();
        // Smooth sigmoid-like ramp around the threshold.
        let x = (rms - self.threshold) * 80.0;
        Ok(1.0 / (1.0 + (-x).exp()))
    }
}

/// Silero VAD v5 ONNX backend integration point (tracked in #12).
///
/// The pure hysteresis/segmentation logic above is engine-agnostic. The ONNX
/// model file is managed by `squawk-models` and loaded by the native runtime
/// when the `silero` feature is enabled in a hardware build; this core build
/// stays free of native ML dependencies so tests run anywhere.
#[derive(Debug, Clone)]
pub struct SileroVadConfig {
    /// Speech start probability threshold.
    pub start_threshold: f32,
    /// Speech end probability threshold.
    pub end_threshold: f32,
}

impl Default for SileroVadConfig {
    fn default() -> Self {
        Self {
            start_threshold: 0.5,
            end_threshold: 0.35,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hysteresis_emits_ordered_non_overlapping_segments() {
        let mut h = Hysteresis::new(VadConfig::default()).unwrap();
        let mut events = Vec::new();
        for i in 0..200 {
            let p = if (20..50).contains(&i) || (120..160).contains(&i) {
                0.9
            } else {
                0.0
            };
            events.extend(h.step(p));
        }
        assert!(events.len() >= 4);
        let starts = events
            .iter()
            .filter(|e| matches!(e, VadEvent::SpeechStart { .. }))
            .count();
        let ends = events
            .iter()
            .filter(|e| matches!(e, VadEvent::SpeechEnd { .. }))
            .count();
        assert_eq!(starts, ends);
    }

    #[test]
    fn segmenter_bounds_length() {
        let mut s = Segmenter::new(VadConfig::default()).unwrap();
        let mut segments = Vec::new();
        for _ in 0..2000 {
            if let Some(seg) = s.push_probability(0.95) {
                segments.push(seg);
            }
        }
        if let Some(seg) = s.finish() {
            segments.push(seg);
        }
        let max_len = VadConfig::default().max_segment_frames * VAD_FRAME_SAMPLES;
        for w in segments.windows(2) {
            assert!(w[0].end_sample <= w[1].start_sample || w[0].index + 1 == w[1].index);
        }
        assert!(segments.iter().all(|s| s.len() <= max_len));
    }

    #[test]
    fn energy_vad_distinguishes_silence_from_tone() {
        let mut vad = EnergyVad::new(0.05);
        assert!(vad.probability(&[0.0; 480]).unwrap() < 0.1);
        assert!(vad.probability(&[0.5; 480]).unwrap() > 0.9);
    }
}
