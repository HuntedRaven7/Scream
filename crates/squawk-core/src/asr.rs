//! Local speech recognition trait, deterministic fake, hallucination guards,
//! and an offline external-engine adapter (e.g. whisper.cpp's `whisper-cli`).
//!
//! No backend in this crate may contact the network. The only network-capable
//! crate in the workspace is `squawk-models`, used for explicit model downloads.

use std::collections::HashSet;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Error, Result};

/// Capabilities and resource footprint of an ASR backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineInfo {
    /// Human-readable engine name.
    pub name: String,
    /// Supported language codes.
    pub languages: Vec<String>,
    /// Whether partial streaming results are available.
    pub supports_streaming: bool,
    /// Estimated resident memory in MiB.
    pub memory_estimate_mib: u32,
}

/// Options applied when loading a model.
#[derive(Debug, Clone, Default)]
pub struct LoadOpts {
    /// Number of CPU threads to use.
    pub threads: Option<usize>,
    /// Preferred accelerator (`cpu`, `metal`, `vulkan`, `cuda`).
    pub accelerator: Option<String>,
    /// Whisper-only initial prompt for technical vocabulary.
    pub initial_prompt: Option<String>,
}

/// Options applied to a single transcription.
#[derive(Debug, Clone, Default)]
pub struct DecodeOpts {
    /// Language hint (ISO-639-1).
    pub language: Option<String>,
    /// Whether to emit punctuation and casing.
    pub punctuation: bool,
    /// Previous transcript used as context carry-over.
    pub context: Option<String>,
}

/// Cooperative cancellation token checked between decode steps.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    /// Create a new, uncancelled token.
    pub fn new() -> Self {
        Self::default()
    }

    /// Request cancellation.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Whether cancellation was requested.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Return `Err(Error::Cancelled)` if cancelled.
    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// One timed transcript segment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptSegment {
    /// Start time in milliseconds from the start of the audio chunk.
    pub start_ms: u64,
    /// End time in milliseconds.
    pub end_ms: u64,
    /// Recognized text.
    pub text: String,
    /// Confidence in `[0, 1]`, if the engine provides it.
    pub confidence: Option<f32>,
}

/// Complete transcription result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transcript {
    /// Full text.
    pub text: String,
    /// Timed segments.
    pub segments: Vec<TranscriptSegment>,
    /// Detected language, if known.
    pub language: Option<String>,
    /// True when the engine reported no speech.
    pub no_speech: bool,
    /// True when a local hallucination filter dropped the result.
    pub filtered: bool,
}

impl Transcript {
    /// Construct a single-segment transcript.
    pub fn simple(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            segments: Vec::new(),
            language: None,
            no_speech: false,
            filtered: false,
        }
    }
}

/// A streaming partial result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartialUpdate {
    /// Cumulative text so far.
    pub text: String,
    /// Monotonic update number.
    pub sequence: u64,
}

/// A local ASR engine.
pub trait AsrEngine: Send {
    /// Engine capabilities.
    fn info(&self) -> &EngineInfo;
    /// Load `model` into the engine; a failed load leaves the engine unloaded.
    fn load(&mut self, model: &ModelHandle, opts: &LoadOpts) -> Result<()>;
    /// Transcribe 16 kHz mono `f32` samples.
    fn transcribe(
        &mut self,
        audio: &[f32],
        opts: &DecodeOpts,
        cancel: &CancelToken,
    ) -> Result<Transcript>;
    /// Release model memory.
    fn unload(&mut self);
    /// Whether a model is loaded.
    fn is_loaded(&self) -> bool;
}

/// Optional extension for engines producing live partial text.
pub trait StreamingAsr: AsrEngine {
    /// Push audio and return any new partial updates.
    fn push(&mut self, audio: &[f32]) -> Result<Vec<PartialUpdate>>;
    /// Finish streaming and return the final transcript.
    fn finish(&mut self) -> Result<Transcript>;
}

/// A local model file on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelHandle {
    /// Stable catalog/model identifier.
    pub id: String,
    /// Path to the model file(s).
    pub path: PathBuf,
    /// Engine family (`whisper`, `parakeet`, `sherpa`, `fake`).
    pub family: String,
    /// Optional language hint.
    pub language: Option<String>,
}

/// Deterministic, test-only engine keyed by a hash of the audio.
#[derive(Debug)]
pub struct FakeAsr {
    info: EngineInfo,
    loaded: bool,
    /// Optional canned response; otherwise a deterministic phrase is generated.
    pub canned: Option<String>,
    /// Simulated failure text.
    pub fail_with: Option<String>,
}

impl Default for FakeAsr {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeAsr {
    /// Create a fake engine.
    pub fn new() -> Self {
        Self {
            info: EngineInfo {
                name: "fake".into(),
                languages: vec!["en".into()],
                supports_streaming: true,
                memory_estimate_mib: 1,
            },
            loaded: false,
            canned: None,
            fail_with: None,
        }
    }

    /// Create a fake engine that always returns `text`.
    pub fn with_canned(text: impl Into<String>) -> Self {
        Self {
            canned: Some(text.into()),
            ..Self::new()
        }
    }
}

impl AsrEngine for FakeAsr {
    fn info(&self) -> &EngineInfo {
        &self.info
    }

    fn load(&mut self, _model: &ModelHandle, _opts: &LoadOpts) -> Result<()> {
        self.loaded = true;
        Ok(())
    }

    fn transcribe(
        &mut self,
        audio: &[f32],
        _opts: &DecodeOpts,
        cancel: &CancelToken,
    ) -> Result<Transcript> {
        cancel.check()?;
        if !self.loaded {
            return Err(Error::Asr("fake engine not loaded".into()));
        }
        if let Some(msg) = &self.fail_with {
            return Err(Error::Asr(msg.clone()));
        }
        let hash = Sha256::digest(bytemuck_short(audio));
        let text = self
            .canned
            .clone()
            .unwrap_or_else(|| format!("transcript {}", hex::encode(&hash[..4])));
        Ok(Transcript::simple(text))
    }

    fn unload(&mut self) {
        self.loaded = false;
    }

    fn is_loaded(&self) -> bool {
        self.loaded
    }
}

impl StreamingAsr for FakeAsr {
    fn push(&mut self, audio: &[f32]) -> Result<Vec<PartialUpdate>> {
        self.loaded
            .then_some(())
            .ok_or_else(|| Error::Asr("fake engine not loaded".into()))?;
        let hash = Sha256::digest(bytemuck_short(audio));
        Ok(vec![PartialUpdate {
            text: format!("partial {}", hex::encode(&hash[..4])),
            sequence: 1,
        }])
    }

    fn finish(&mut self) -> Result<Transcript> {
        Ok(Transcript::simple(
            self.canned.clone().unwrap_or_else(|| "final".into()),
        ))
    }
}

fn bytemuck_short(audio: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(audio.len() * 4);
    for sample in audio {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

/// Removes Whisper-style hallucination artifacts: no-speech, extreme
/// compression ratios, and repeated n-gram loops.
#[derive(Debug, Clone)]
pub struct HallucinationGuard {
    /// Minimum number of characters for a non-empty transcript.
    pub min_chars: usize,
    /// Maximum ratio of output characters to audio seconds.
    pub max_chars_per_second: f32,
    /// N-gram length used to detect repetition loops.
    pub ngram_words: usize,
    /// Minimum repeated n-gram occurrences to reject.
    pub repeat_threshold: usize,
}

impl Default for HallucinationGuard {
    fn default() -> Self {
        Self {
            min_chars: 2,
            max_chars_per_second: 40.0,
            ngram_words: 4,
            repeat_threshold: 4,
        }
    }
}

impl HallucinationGuard {
    /// Apply the guard; returns the (possibly cleared) transcript with `filtered`
    /// set when a hallucination was detected.
    pub fn apply(&self, mut transcript: Transcript, audio_seconds: f32) -> Transcript {
        if transcript.no_speech || transcript.text.trim().is_empty() {
            return transcript;
        }
        let words: Vec<&str> = transcript.text.split_whitespace().collect();
        let repeated = self.has_repetition_loop(&words);
        let too_dense = audio_seconds > 0.0
            && (transcript.text.len() as f32 / audio_seconds) > self.max_chars_per_second;
        let too_short = transcript.text.trim().len() < self.min_chars;
        if repeated || too_dense || too_short {
            tracing::debug!(reason = %"hallucination guard", "dropped low-confidence segment");
            transcript.filtered = true;
            transcript.text.clear();
            transcript.segments.clear();
        }
        transcript
    }

    fn has_repetition_loop(&self, words: &[&str]) -> bool {
        if words.len() < self.ngram_words * self.repeat_threshold {
            return false;
        }
        let mut seen: HashSet<String> = HashSet::new();
        for window in words.windows(self.ngram_words) {
            let key = window.join(" ").to_lowercase();
            if !seen.insert(key) {
                return true;
            }
        }
        false
    }
}

/// Offline external-engine adapter for locally installed `whisper-cli`
/// (whisper.cpp) or a compatible executable that reads a WAV file path and
/// outputs plain text on stdout. No network access is used.
pub struct ExternalCliAsr {
    info: EngineInfo,
    executable: PathBuf,
    model_path: Option<PathBuf>,
    extra_args: Vec<String>,
}

impl ExternalCliAsr {
    /// Create an adapter around a local binary.
    pub fn new(executable: impl Into<PathBuf>, name: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            info: EngineInfo {
                name,
                languages: vec!["en".into()],
                supports_streaming: false,
                memory_estimate_mib: 512,
            },
            executable: executable.into(),
            model_path: None,
            extra_args: Vec::new(),
        }
    }

    /// Additional arguments passed to the local executable.
    pub fn with_args(mut self, args: Vec<String>) -> Self {
        self.extra_args = args;
        self
    }
}

impl AsrEngine for ExternalCliAsr {
    fn info(&self) -> &EngineInfo {
        &self.info
    }

    fn load(&mut self, model: &ModelHandle, _opts: &LoadOpts) -> Result<()> {
        if !self.executable.exists() {
            return Err(Error::Asr(format!(
                "local engine not found: {}",
                self.executable.display()
            )));
        }
        if !model.path.exists() {
            return Err(Error::Model(format!(
                "model not found: {}",
                model.path.display()
            )));
        }
        self.model_path = Some(model.path.clone());
        Ok(())
    }

    fn transcribe(
        &mut self,
        audio: &[f32],
        _opts: &DecodeOpts,
        cancel: &CancelToken,
    ) -> Result<Transcript> {
        cancel.check()?;
        let model = self
            .model_path
            .as_ref()
            .ok_or_else(|| Error::Asr("engine not loaded".into()))?;
        let dir = tempfile::tempdir()?;
        let wav = dir.path().join("input.wav");
        write_wav_mono_f32(&wav, audio)?;
        cancel.check()?;
        let mut cmd = Command::new(&self.executable);
        cmd.arg("-m")
            .arg(model)
            .arg("-f")
            .arg(&wav)
            .args(&self.extra_args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let output = cmd
            .output()
            .map_err(|e| Error::Asr(format!("local engine spawn: {e}")))?;
        cancel.check()?;
        if !output.status.success() {
            return Err(Error::Asr(format!("local engine exited {}", output.status)));
        }
        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Ok(Transcript::simple(text))
    }

    fn unload(&mut self) {
        self.model_path = None;
    }

    fn is_loaded(&self) -> bool {
        self.model_path.is_some()
    }
}

/// Write a 16 kHz mono PCM16 WAV file (used for engine input and fixtures).
pub fn write_wav_mono_f32(path: &std::path::Path, samples: &[f32]) -> Result<()> {
    use std::io::Write;
    let data_len = (samples.len() * 2) as u32;
    let mut file = std::fs::File::create(path)?;
    file.write_all(b"RIFF")?;
    file.write_all(&(36 + data_len).to_le_bytes())?;
    file.write_all(b"WAVEfmt ")?;
    file.write_all(&16_u32.to_le_bytes())?;
    file.write_all(&1_u16.to_le_bytes())?;
    file.write_all(&1_u16.to_le_bytes())?;
    file.write_all(&16_000_u32.to_le_bytes())?;
    file.write_all(&32_000_u32.to_le_bytes())?;
    file.write_all(&2_u16.to_le_bytes())?;
    file.write_all(&16_u16.to_le_bytes())?;
    file.write_all(b"data")?;
    file.write_all(&data_len.to_le_bytes())?;
    for &s in samples {
        let sample = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        file.write_all(&sample.to_le_bytes())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_engine_is_deterministic_and_cancellable() {
        let mut asr = FakeAsr::new();
        asr.load(
            &ModelHandle {
                id: "fake".into(),
                path: "fake.bin".into(),
                family: "fake".into(),
                language: None,
            },
            &LoadOpts::default(),
        )
        .unwrap();
        let a = asr
            .transcribe(
                &[0.1, 0.2, 0.3],
                &DecodeOpts::default(),
                &CancelToken::new(),
            )
            .unwrap();
        let b = asr
            .transcribe(
                &[0.1, 0.2, 0.3],
                &DecodeOpts::default(),
                &CancelToken::new(),
            )
            .unwrap();
        assert_eq!(a, b);
        let cancel = CancelToken::new();
        cancel.cancel();
        assert!(matches!(
            asr.transcribe(&[], &DecodeOpts::default(), &cancel),
            Err(Error::Cancelled)
        ));
    }

    #[test]
    fn guard_drops_repetition_loops() {
        let guard = HallucinationGuard::default();
        let t = Transcript::simple(
            "thank you for watching thank you for watching thank you for watching thank you for watching",
        );
        let out = guard.apply(t, 10.0);
        assert!(out.filtered);
        assert!(out.text.is_empty());
    }

    #[test]
    fn guard_accepts_normal_speech() {
        let guard = HallucinationGuard::default();
        let t = Transcript::simple("Let us write a local dictation engine in Rust.");
        let out = guard.apply(t, 5.0);
        assert!(!out.filtered);
        assert!(!out.text.is_empty());
    }
}
