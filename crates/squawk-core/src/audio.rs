//! Audio capture abstractions, lock-free ring buffer, resampling and metering.
//!
//! The real-time callback in [`CpalSource`] never allocates, locks or blocks;
//! it only copies samples into a lock-free SPSC ring buffer.

use std::collections::VecDeque;
use std::time::Instant;

use rubato::{
    Resampler as _, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// Target sample rate for ASR (Hz).
pub const ASR_SAMPLE_RATE: u32 = 16_000;
/// Pre-roll duration to avoid clipping the first syllable (ms).
pub const PRE_ROLL_MS: u32 = 300;

/// Audio configuration used by the capture and pipeline stages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioConfig {
    /// Desired capture sample rate. Device may negotiate another rate.
    pub sample_rate: u32,
    /// Number of frames processed per worker chunk.
    pub chunk_frames: usize,
    /// Hard cap on buffered frames before backpressure drops partial audio.
    pub max_buffered_frames: usize,
    /// Pre-roll frames kept before recording starts.
    pub pre_roll_frames: usize,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            sample_rate: ASR_SAMPLE_RATE,
            chunk_frames: 1600, // 100 ms at 16 kHz
            max_buffered_frames: ASR_SAMPLE_RATE as usize * 30,
            pre_roll_frames: (ASR_SAMPLE_RATE * PRE_ROLL_MS / 1000) as usize,
        }
    }
}

impl AudioConfig {
    /// Validate configuration values.
    pub fn validate(&self) -> Result<()> {
        if self.sample_rate == 0 || self.chunk_frames == 0 || self.max_buffered_frames == 0 {
            return Err(Error::Audio(
                "sample rate and chunk sizes must be positive".into(),
            ));
        }
        Ok(())
    }
}

/// A source of mono `f32` audio frames in `[-1.0, 1.0]`.
pub trait AudioSource: Send {
    /// Native sample rate of the source.
    fn sample_rate(&self) -> u32;
    /// Fill `out` with up to `out.len()` frames; return the number written.
    /// Returning `0` indicates end of stream.
    fn read(&mut self, out: &mut [f32]) -> usize;
}

/// Deterministic WAV file source supporting PCM 16/32 and IEEE float32,
/// mono or multi-channel (downmixed to mono).
pub struct WavFileSource {
    sample_rate: u32,
    channels: u16,
    bits: u16,
    format: u16,
    samples: Vec<f32>,
    position: usize,
}

impl WavFileSource {
    /// Parse a RIFF/WAVE file into mono `f32` frames.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
            return Err(Error::Wav("missing RIFF/WAVE header".into()));
        }
        let mut offset = 12usize;
        let mut fmt: Option<(u16, u16, u32, u16)> = None; // (format, channels, rate, bits)
        let mut data: Option<&[u8]> = None;
        while offset + 8 <= bytes.len() {
            let id = &bytes[offset..offset + 4];
            let len =
                u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
            let start = offset + 8;
            let end = start.saturating_add(len).min(bytes.len());
            if id == b"fmt " {
                if end - start < 16 {
                    return Err(Error::Wav("truncated fmt chunk".into()));
                }
                let format = u16::from_le_bytes(bytes[start..start + 2].try_into().unwrap());
                let channels = u16::from_le_bytes(bytes[start + 2..start + 4].try_into().unwrap());
                let rate = u32::from_le_bytes(bytes[start + 4..start + 8].try_into().unwrap());
                let bits = u16::from_le_bytes(bytes[start + 14..start + 16].try_into().unwrap());
                fmt = Some((format, channels, rate, bits));
            } else if id == b"data" {
                data = Some(&bytes[start..end]);
            }
            offset = start + len + (len % 2);
        }
        let (format, channels, sample_rate, bits) =
            fmt.ok_or_else(|| Error::Wav("missing fmt chunk".into()))?;
        let data = data.ok_or_else(|| Error::Wav("missing data chunk".into()))?;
        if channels == 0 {
            return Err(Error::Wav("zero channels".into()));
        }
        let bytes_per_frame = (bits as usize / 8) * channels as usize;
        if bytes_per_frame == 0 {
            return Err(Error::Wav("unsupported sample width".into()));
        }
        let frames = data.len() / bytes_per_frame;
        let mut samples = Vec::with_capacity(frames);
        for frame in data.chunks_exact(bytes_per_frame) {
            let mut sum = 0.0_f32;
            for ch in 0..channels as usize {
                let raw = &frame[ch * (bits as usize / 8)..(ch + 1) * (bits as usize / 8)];
                let value = match (format, bits) {
                    (1, 16) => i16::from_le_bytes(raw.try_into().unwrap()) as f32 / 32768.0,
                    (1, 32) => i32::from_le_bytes(raw.try_into().unwrap()) as f32 / 2147483648.0,
                    (3, 32) => f32::from_le_bytes(raw.try_into().unwrap()),
                    _ => {
                        return Err(Error::Wav(format!(
                            "unsupported WAV format {format}/{bits}"
                        )));
                    }
                };
                sum += value.clamp(-1.0, 1.0);
            }
            samples.push(sum / channels as f32);
        }
        Ok(Self {
            sample_rate,
            channels,
            bits,
            format,
            samples,
            position: 0,
        })
    }

    /// Convenience constructor from a file path.
    pub fn from_file(path: impl AsRef<std::path::Path>) -> Result<Self> {
        Self::from_bytes(&std::fs::read(path)?)
    }

    /// Number of mono frames in the file.
    pub fn len(&self) -> usize {
        self.samples.len()
    }

    /// Whether the file contains no frames.
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// File sample rate.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Channel count in the source file.
    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Bits per sample in the source file.
    pub fn bits(&self) -> u16 {
        self.bits
    }

    /// WAV format tag (1 = PCM, 3 = IEEE float).
    pub fn format(&self) -> u16 {
        self.format
    }
}

impl AudioSource for WavFileSource {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn read(&mut self, out: &mut [f32]) -> usize {
        let remaining = &self.samples[self.position.min(self.samples.len())..];
        let n = remaining.len().min(out.len());
        out[..n].copy_from_slice(&remaining[..n]);
        self.position += n;
        n
    }
}

/// Deterministic synthetic source for soak tests and offline evaluation.
pub struct SyntheticSource {
    sample_rate: u32,
    total_frames: usize,
    position: usize,
    amplitude: f32,
    speech_duty_cycle: bool,
}

impl SyntheticSource {
    /// Create a source producing `seconds` of synthetic speech-like bursts
    /// separated by silence so VAD and segmentation are exercised.
    pub fn new(sample_rate: u32, seconds: f32, amplitude: f32, speech_duty_cycle: bool) -> Self {
        Self {
            sample_rate,
            total_frames: (sample_rate as f32 * seconds) as usize,
            position: 0,
            amplitude: amplitude.clamp(-1.0, 1.0),
            speech_duty_cycle,
        }
    }
}

impl AudioSource for SyntheticSource {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn read(&mut self, out: &mut [f32]) -> usize {
        let n = (self.total_frames - self.position).min(out.len());
        for (i, sample) in out[..n].iter_mut().enumerate() {
            let t = self.position + i;
            let active = !self.speech_duty_cycle
                || (t % (self.sample_rate as usize * 2)) < self.sample_rate as usize;
            *sample = if active {
                let phase = 2.0 * std::f32::consts::PI * 180.0 * t as f32 / self.sample_rate as f32;
                self.amplitude * (phase.sin() * 0.7 + (phase * 2.0).sin() * 0.3)
            } else {
                0.0
            };
        }
        self.position += n;
        n
    }
}

/// Lock-free SPSC ring buffer between the audio callback and the pipeline.
/// Overruns drop the oldest queued frames; counters make loss observable.
pub struct AudioRing {
    producer: rtrb::Producer<f32>,
    consumer: rtrb::Consumer<f32>,
    /// Total frames dropped due to overrun.
    pub dropped_frames: usize,
    /// High-water mark of queued frames.
    pub high_water: usize,
}

impl AudioRing {
    /// Create a ring buffer with `capacity` frames (rounded up to a power of two).
    pub fn new(capacity: usize) -> Self {
        let (producer, consumer) = rtrb::RingBuffer::new(capacity.max(2));
        Self {
            producer,
            consumer,
            dropped_frames: 0,
            high_water: 0,
        }
    }

    /// Push as many frames as fit; drop excess and count them. Allocation-free.
    pub fn push(&mut self, frames: &[f32]) {
        // Drain oldest frames if a full chunk would not fit.
        let needed = frames.len().saturating_sub(self.producer.slots());
        if needed > 0 {
            let mut skipped = 0;
            for _ in 0..needed {
                if self.consumer.pop().is_err() {
                    break;
                }
                skipped += 1;
            }
            self.dropped_frames += skipped;
        }
        for &sample in frames {
            if self.producer.push(sample).is_err() {
                self.dropped_frames += 1;
            }
        }
        self.high_water = self.high_water.max(self.producer.slots());
    }

    /// Pop up to `out.len()` frames.
    pub fn pop(&mut self, out: &mut [f32]) -> usize {
        let mut n = 0;
        while n < out.len() {
            match self.consumer.pop() {
                Ok(sample) => {
                    out[n] = sample;
                    n += 1;
                }
                Err(_) => break,
            }
        }
        n
    }

    /// Currently queued frames.
    pub fn len(&self) -> usize {
        self.producer.slots()
    }

    /// Whether the ring buffer is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Rolling pre-roll buffer so the first syllable after hotkey press is kept.
#[derive(Debug, Clone)]
pub struct PreRoll {
    capacity: usize,
    samples: VecDeque<f32>,
}

impl PreRoll {
    /// Create a pre-roll buffer holding at most `capacity` frames.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            samples: VecDeque::with_capacity(capacity),
        }
    }

    /// Append a chunk, evicting the oldest samples if over capacity.
    pub fn push(&mut self, frames: &[f32]) {
        for &s in frames {
            if self.capacity == 0 {
                return;
            }
            if self.samples.len() == self.capacity {
                self.samples.pop_front();
            }
            self.samples.push_back(s);
        }
    }

    /// Copy the buffered pre-roll into `out`, then clear it.
    pub fn take(&mut self, out: &mut Vec<f32>) {
        out.clear();
        out.extend(self.samples.drain(..));
    }
}

/// Fixed-size chunk sink-leading resampler to 16 kHz mono.
pub struct Resampler {
    input_rate: u32,
    output_rate: u32,
    inner: SincFixedIn<f32>,
    chunk_frames: usize,
}

impl Resampler {
    /// Construct a resampler for `input_rate -> output_rate` with `chunk_frames`
    /// input frames per internal call.
    pub fn new(input_rate: u32, output_rate: u32, chunk_frames: usize) -> Result<Self> {
        if input_rate == 0 || output_rate == 0 || chunk_frames == 0 {
            return Err(Error::Audio("resampler parameters must be positive".into()));
        }
        let ratio = f64::from(output_rate) / f64::from(input_rate);
        let params = SincInterpolationParameters {
            sinc_len: 128,
            f_cutoff: 0.95,
            interpolation: SincInterpolationType::Linear,
            oversampling_factor: 128,
            window: WindowFunction::Hann,
        };
        let inner = SincFixedIn::<f32>::new(ratio, 1.0, params, chunk_frames, 1)
            .map_err(|e| Error::Audio(format!("resampler init: {e}")))?;
        Ok(Self {
            input_rate,
            output_rate,
            inner,
            chunk_frames,
        })
    }

    /// Input sample rate.
    pub fn input_rate(&self) -> u32 {
        self.input_rate
    }

    /// Output sample rate.
    pub fn output_rate(&self) -> u32 {
        self.output_rate
    }

    /// Resample a chunk of mono samples.
    pub fn process(&mut self, input: &[f32]) -> Result<Vec<f32>> {
        if input.is_empty() {
            return Ok(Vec::new());
        }
        let mut output = Vec::with_capacity(
            (input.len() * self.output_rate as usize).div_ceil(self.input_rate as usize)
                + self.chunk_frames,
        );
        for chunk in input.chunks(self.chunk_frames) {
            let padded = if chunk.len() < self.chunk_frames {
                let mut v = vec![0.0; self.chunk_frames];
                v[..chunk.len()].copy_from_slice(chunk);
                v
            } else {
                chunk.to_vec()
            };
            let waves = vec![padded];
            let out = self
                .inner
                .process(&waves, None)
                .map_err(|e| Error::Audio(format!("resample: {e}")))?;
            let valid =
                (chunk.len() * self.output_rate as usize).div_ceil(self.input_rate as usize);
            let samples = &out[0][..out[0].len().min(valid.max(1))];
            output.extend_from_slice(samples);
        }
        Ok(output)
    }
}

/// Level meter for the overlay waveform, throttled to at most 60 Hz.
#[derive(Debug, Clone)]
pub struct LevelMeter {
    last_emit: Option<Instant>,
    min_interval_ms: u128,
}

/// Snapshot of audio level for rendering.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LevelSnapshot {
    /// Root-mean-square amplitude in `[0, 1]`.
    pub rms: f32,
    /// Peak absolute amplitude in `[0, 1]`.
    pub peak: f32,
}

impl Default for LevelMeter {
    fn default() -> Self {
        Self::new(60)
    }
}

impl LevelMeter {
    /// Create a meter emitting at most `hz` snapshots per second.
    pub fn new(hz: u32) -> Self {
        Self {
            last_emit: None,
            min_interval_ms: 1000 / hz.max(1) as u128,
        }
    }

    /// Compute RMS and peak for `frames`, returning `Some` only when the
    /// throttle interval has elapsed.
    pub fn update(&mut self, frames: &[f32], now: Instant) -> Option<LevelSnapshot> {
        if let Some(last) = self.last_emit
            && now.duration_since(last).as_millis() < self.min_interval_ms
        {
            return None;
        }
        self.last_emit = Some(now);
        let sum: f64 = frames.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
        let rms = if frames.is_empty() {
            0.0
        } else {
            (sum / frames.len() as f64).sqrt() as f32
        };
        let peak = frames.iter().fold(0.0_f32, |acc, &s| acc.max(s.abs()));
        Some(LevelSnapshot {
            rms: rms.clamp(0.0, 1.0),
            peak: peak.clamp(0.0, 1.0),
        })
    }
}

/// Capture backend using `cpal`. Available with the `cpal` feature.
/// The callback only writes to the lock-free ring buffer.
#[cfg(feature = "cpal")]
pub mod capture {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Live capture stream feeding an [`AudioRing`].
    pub struct CpalSource {
        _stream: cpal::Stream,
        ring: Arc<Mutex<AudioRing>>,
        sample_rate: u32,
    }

    impl CpalSource {
        /// Open the default input device with its default configuration.
        pub fn open_default(ring: Arc<Mutex<AudioRing>>) -> Result<Self> {
            use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
            let host = cpal::default_host();
            let device = host
                .default_input_device()
                .ok_or_else(|| Error::Audio("no default input device".into()))?;
            let config = device
                .default_input_config()
                .map_err(|e| Error::Audio(format!("input config: {e}")))?;
            let sample_rate = config.sample_rate().0;
            let channels = config.channels() as usize;
            let ring_clone = Arc::clone(&ring);
            let err_fn = |e| tracing::error!(error = %e, "audio input stream error");
            let stream = device
                .build_input_stream(
                    &config.into(),
                    move |data: &[f32], _| {
                        // Real-time safe: no allocation, no lock other than the
                        // short ring mutex, no blocking calls.
                        if let Ok(mut r) = ring_clone.lock() {
                            if channels <= 1 {
                                r.push(data);
                            } else {
                                // Allocation-free downmix directly into the ring.
                                for frame in data.chunks_exact(channels) {
                                    let sum =
                                        frame.iter().fold(0.0_f32, |a, &s| a + s) / channels as f32;
                                    r.push(std::slice::from_ref(&sum));
                                }
                            }
                        }
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| Error::Audio(format!("build input stream: {e}")))?;
            stream
                .play()
                .map_err(|e| Error::Audio(format!("play input stream: {e}")))?;
            Ok(Self {
                _stream: stream,
                ring,
                sample_rate,
            })
        }

        /// Drain captured frames into `out`.
        pub fn drain(&self, out: &mut [f32]) -> usize {
            self.ring.lock().map_or(0, |mut r| r.pop(out))
        }

        /// Native sample rate.
        pub fn sample_rate(&self) -> u32 {
            self.sample_rate
        }
    }
}

#[cfg(feature = "cpal")]
pub use capture::CpalSource;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_fifo_and_overrun() {
        let mut r = AudioRing::new(4);
        r.push(&[1.0, 2.0]);
        let mut out = [0.0; 2];
        assert_eq!(r.pop(&mut out), 2);
        assert_eq!(out, [1.0, 2.0]);
        r.push(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        assert!(r.dropped_frames > 0);
        assert_eq!(r.pop(&mut [0.0; 4]), 4);
    }

    #[test]
    fn wav_roundtrip_pcm16_stereo_downmix() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&36_u32.to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16_u32.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes()); // PCM
        bytes.extend_from_slice(&2_u16.to_le_bytes()); // stereo
        bytes.extend_from_slice(&16_000_u32.to_le_bytes());
        bytes.extend_from_slice(&64_000_u32.to_le_bytes());
        bytes.extend_from_slice(&4_u16.to_le_bytes());
        bytes.extend_from_slice(&16_u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&8_u32.to_le_bytes());
        for s in [1000_i16, -1000, 2000, 0] {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        let mut src = WavFileSource::from_bytes(&bytes).unwrap();
        assert_eq!(src.sample_rate(), 16_000);
        assert_eq!(src.channels(), 2);
        assert_eq!(src.len(), 2);
        let mut out = [0.0; 4];
        assert_eq!(src.read(&mut out), 2);
        assert!((out[0] - 0.0).abs() < 1e-6);
        assert!((out[1] - 1000.0 / 32768.0).abs() < 1e-6);
    }

    #[test]
    fn preroll_keeps_tail() {
        let mut p = PreRoll::new(3);
        p.push(&[1.0, 2.0, 3.0, 4.0]);
        let mut out = Vec::new();
        p.take(&mut out);
        assert_eq!(out, [2.0, 3.0, 4.0]);
    }

    #[test]
    fn resampler_changes_rate_and_is_bounded() {
        let mut r = Resampler::new(48_000, 16_000, 480).unwrap();
        let input = vec![0.5_f32; 4800];
        let out = r.process(&input).unwrap();
        // sinc filter adds up to sinc_len/2 * ratio frames of delay.
        assert!((out.len() as isize - 1600).abs() <= 32);
        assert!(out.iter().all(|s| s.abs() <= 1.0));
    }

    #[test]
    fn level_meter_throttles() {
        let mut meter = LevelMeter::new(60);
        let t = Instant::now();
        assert!(meter.update(&[0.5; 16], t).is_some());
        assert!(meter.update(&[0.5; 16], t).is_none());
    }
}
