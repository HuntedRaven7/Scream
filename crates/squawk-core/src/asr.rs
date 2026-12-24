//! Local speech recognition trait, deterministic fake, hallucination guards,
//! an offline external-engine adapter (e.g. whisper.cpp's `whisper-cli`), and
//! optional in-process backends (`asr-whisper`, `asr-ort`).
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

/// In-process whisper.cpp backend using `whisper-rs` (opt-in `asr-whisper`).
#[cfg(feature = "asr-whisper")]
pub use whisper_backend::WhisperCpp;

#[cfg(feature = "asr-whisper")]
mod whisper_backend {
    use std::ffi::c_int;
    use std::path::Path;

    use whisper_rs::{
        FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
    };

    use super::{
        AsrEngine, CancelToken, DecodeOpts, EngineInfo, LoadOpts, ModelHandle, Transcript,
        TranscriptSegment,
    };
    use crate::{Error, Result};

    /// In-process whisper.cpp engine backed by `whisper-rs`.
    ///
    /// Loads a GGML model from `ModelHandle::path`, creates a reusable
    /// `WhisperState`, and runs full (non-streaming) transcription on 16 kHz
    /// mono `f32` audio. No network access is used. `LoadOpts::initial_prompt`,
    /// `LoadOpts::threads`, `LoadOpts::accelerator`, `DecodeOpts::language` and
    /// `DecodeOpts::context` are applied; `DecodeOpts::punctuation` is not
    /// controllable in whisper.cpp (it always emits punctuation).
    ///
    /// GPU execution requires the matching Cargo feature on `whisper-rs`
    /// (`metal`, `vulkan` or `cuda`); if a requested accelerator is unavailable
    /// in the compiled build or fails to initialize, the engine falls back to
    /// CPU and reports that via [`Self::accelerator`].
    pub struct WhisperCpp {
        info: EngineInfo,
        ctx: Option<WhisperContext>,
        state: Option<WhisperState>,
        threads: usize,
        initial_prompt: Option<String>,
        default_language: Option<String>,
        accelerator: String,
    }

    impl Default for WhisperCpp {
        fn default() -> Self {
            Self::new()
        }
    }

    impl WhisperCpp {
        /// Create an unloaded whisper.cpp engine.
        pub fn new() -> Self {
            Self {
                info: EngineInfo {
                    name: "whisper-cpp".into(),
                    languages: vec![
                        "en".into(),
                        "de".into(),
                        "es".into(),
                        "fr".into(),
                        "it".into(),
                        "pt".into(),
                        "nl".into(),
                        "pl".into(),
                        "ru".into(),
                        "zh".into(),
                        "ja".into(),
                        "ko".into(),
                    ],
                    supports_streaming: false,
                    memory_estimate_mib: 512,
                },
                ctx: None,
                state: None,
                threads: default_threads(),
                initial_prompt: None,
                default_language: None,
                accelerator: "cpu".into(),
            }
        }

        /// Accelerator actually requested for the loaded model (`cpu`, `metal`,
        /// `vulkan` or `cuda`), after any CPU fallback.
        pub fn accelerator(&self) -> &str {
            &self.accelerator
        }
    }

    impl AsrEngine for WhisperCpp {
        fn info(&self) -> &EngineInfo {
            &self.info
        }

        fn load(&mut self, model: &ModelHandle, opts: &LoadOpts) -> Result<()> {
            // A failed load must leave the engine unloaded.
            self.unload();
            if !model.path.is_file() {
                return Err(Error::Model(format!(
                    "whisper model not found: {}",
                    model.path.display()
                )));
            }
            // Redirect native whisper.cpp/GGML logging away from stdout/stderr so
            // no transcript or audio details can leak into terminal output.
            whisper_rs::install_logging_hooks();

            let requested = opts
                .accelerator
                .as_deref()
                .unwrap_or("cpu")
                .to_ascii_lowercase();
            let want_gpu = matches!(requested.as_str(), "gpu" | "metal" | "vulkan" | "cuda");
            let (ctx, accelerator) = if want_gpu {
                match open_context(&model.path, true) {
                    Ok(ctx) => (ctx, requested),
                    // whisper.cpp may fail GPU init when the matching GPU backend
                    // was not compiled in; retry on CPU.
                    Err(_) => (open_context(&model.path, false)?, "cpu".to_owned()),
                }
            } else {
                (open_context(&model.path, false)?, "cpu".to_owned())
            };
            // `WhisperState` holds an Arc to the inner context; keeping `ctx`
            // as well makes ownership and unload ordering explicit.
            let state = ctx
                .create_state()
                .map_err(|e| Error::Model(format!("whisper state init failed: {e}")))?;

            self.threads = opts
                .threads
                .unwrap_or_else(default_threads)
                .clamp(1, c_int::MAX as usize);
            self.initial_prompt = opts.initial_prompt.as_deref().and_then(sanitize_c_text);
            self.default_language = model.language.as_deref().and_then(sanitize_c_text);
            self.accelerator = accelerator;
            self.ctx = Some(ctx);
            self.state = Some(state);
            Ok(())
        }

        fn transcribe(
            &mut self,
            audio: &[f32],
            opts: &DecodeOpts,
            cancel: &CancelToken,
        ) -> Result<Transcript> {
            cancel.check()?;
            let Some(state) = self.state.as_mut() else {
                return Err(Error::Asr("whisper engine not loaded".into()));
            };
            if audio.is_empty() {
                return Ok(Transcript {
                    text: String::new(),
                    segments: Vec::new(),
                    language: None,
                    no_speech: true,
                    filtered: false,
                });
            }

            let language = opts
                .language
                .as_deref()
                .or(self.default_language.as_deref())
                .and_then(sanitize_c_text);
            if let Some(lang) = language.as_deref() {
                if !lang.eq_ignore_ascii_case("auto") && whisper_rs::get_lang_id(lang).is_none() {
                    return Err(Error::Asr("unsupported whisper language code".into()));
                }
            }
            let prompt = match (
                self.initial_prompt.as_deref(),
                opts.context.as_deref().and_then(sanitize_c_text),
            ) {
                (Some(initial), Some(context)) => Some(format!("{initial} {context}")),
                (Some(initial), None) => Some(initial.to_owned()),
                (None, Some(context)) => Some(context),
                (None, None) => None,
            };

            let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 5 });
            params.set_n_threads(self.threads as c_int);
            params.set_print_progress(false);
            params.set_print_realtime(false);
            params.set_print_timestamps(false);
            params.set_print_special(false);
            match language.as_deref() {
                Some(lang) if !lang.eq_ignore_ascii_case("auto") => params.set_language(Some(lang)),
                _ => params.set_detect_language(true),
            }
            if let Some(prompt) = prompt.as_deref() {
                params.set_initial_prompt(prompt);
            }
            // Cooperative abort inside whisper.cpp's decode loop as well as
            // between segments below.
            let abort_cancel = cancel.clone();
            params.set_abort_callback_safe(move || abort_cancel.is_cancelled());

            state
                .full(params, audio)
                .map_err(|e| Error::Asr(format!("whisper decode failed: {e}")))?;
            cancel.check()?;

            let n_segments = state.full_n_segments();
            let mut segments = Vec::new();
            let mut parts: Vec<String> = Vec::new();
            let mut all_no_speech = true;
            for i in 0..n_segments {
                cancel.check()?;
                let Some(segment) = state.get_segment(i) else {
                    continue;
                };
                let text = segment
                    .to_str_lossy()
                    .map_err(|e| Error::Asr(format!("whisper segment text failed: {e}")))?;
                let text = text.trim();
                let no_speech_prob = segment.no_speech_probability();
                all_no_speech &= no_speech_prob >= 0.6;
                if text.is_empty() {
                    continue;
                }
                parts.push(text.to_owned());
                segments.push(TranscriptSegment {
                    // whisper.cpp reports segment timestamps in centiseconds.
                    start_ms: segment.start_timestamp().max(0) as u64 * 10,
                    end_ms: segment.end_timestamp().max(0) as u64 * 10,
                    text: text.to_owned(),
                    confidence: None,
                });
            }
            let no_speech = n_segments > 0 && all_no_speech;
            Ok(Transcript {
                text: if no_speech {
                    String::new()
                } else {
                    parts.join(" ")
                },
                segments: if no_speech { Vec::new() } else { segments },
                language: whisper_rs::get_lang_str(state.full_lang_id_from_state())
                    .map(str::to_owned),
                no_speech,
                filtered: false,
            })
        }

        fn unload(&mut self) {
            // Drop the state before the context it borrows from.
            self.state = None;
            self.ctx = None;
            self.initial_prompt = None;
            self.default_language = None;
            self.accelerator = "cpu".into();
        }

        fn is_loaded(&self) -> bool {
            self.state.is_some() && self.ctx.is_some()
        }
    }

    fn default_threads() -> usize {
        std::thread::available_parallelism()
            .map_or(4, std::num::NonZeroUsize::get)
            .clamp(1, c_int::MAX as usize)
    }

    fn context_params(use_gpu: bool) -> WhisperContextParameters<'static> {
        let mut params = WhisperContextParameters::default();
        params.use_gpu(use_gpu);
        params.flash_attn(false);
        params
    }

    fn open_context(path: &Path, use_gpu: bool) -> Result<WhisperContext> {
        WhisperContext::new_with_params(path, context_params(use_gpu))
            .map_err(|e| Error::Model(format!("whisper model init failed: {e}")))
    }

    /// `whisper-rs` converts prompt/language strings to `CString` and panics on
    /// embedded NUL bytes; sanitize them before crossing the FFI boundary.
    fn sanitize_c_text(value: &str) -> Option<String> {
        let cleaned: String = value.chars().filter(|&c| c != '\0').collect();
        let cleaned = cleaned.trim();
        (!cleaned.is_empty()).then(|| cleaned.to_owned())
    }
}

/// Single-session ONNX ASR backend using `ort` (opt-in `asr-ort`).
#[cfg(feature = "asr-ort")]
pub use onnx_backend::{OnnxAsrConfig, OnnxOutputKind, ParakeetOnnx};

#[cfg(feature = "asr-ort")]
mod onnx_backend {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use ort::session::{RunOptions, Session};
    use ort::value::{TensorElementType, TensorRef};

    use super::{
        AsrEngine, CancelToken, DecodeOpts, EngineInfo, LoadOpts, ModelHandle, Transcript,
    };
    use crate::vad::ort_environment;
    use crate::{Error, Result};

    /// I/O contract accepted by [`ParakeetOnnx`].
    ///
    /// Parakeet/NeMo and sherpa-onnx exports differ in tensor names, layouts,
    /// and whether text decoding is part of the ONNX graph. `ParakeetOnnx`
    /// supports *one* f32 waveform input shaped `[1, N]` (16 kHz mono) and
    /// either a string output containing decoded text or a float
    /// `[T, V]` / `[1, T, V]` posterior output paired with a vocabulary file.
    /// Any other signature is rejected at load time with `Error::Model` rather
    /// than guessed at.
    #[derive(Debug, Clone, Default)]
    pub struct OnnxAsrConfig {
        /// Explicit waveform input tensor name. When `None`, the graph must
        /// have exactly one input.
        pub waveform_input: Option<String>,
        /// Explicit string output tensor name. When `None` and
        /// `logits_output` is `None`, the graph must have exactly one output.
        pub text_output: Option<String>,
        /// Explicit float posterior output tensor name; requires `vocab_path`.
        pub logits_output: Option<String>,
        /// Newline-delimited vocabulary used to decode float posterior output.
        ///
        /// Accepts one label per line or sherpa-onnx `tokens.txt` lines of the
        /// form `<label> <id>`; token IDs index the resulting vocabulary.
        pub vocab_path: Option<PathBuf>,
    }

    /// Output signature detected when loading an ONNX ASR session.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum OnnxOutputKind {
        /// A string tensor containing decoded text.
        Text,
        /// A float posterior tensor decoded with a caller-supplied vocabulary
        /// using conservative greedy CTC collapse (unverified Parakeet accuracy).
        Logits,
    }

    /// In-process ONNX Runtime ASR adapter (Parakeet / sherpa-style exports).
    ///
    /// This is a conservative single-session adapter: it loads one `.onnx`
    /// (or `.ort`) file from `ModelHandle::path`, validates the waveform input
    /// and output signature, runs CPU inference with cooperative cancellation
    /// via `ort::session::RunOptions`, and decodes either a string tensor or
    /// float posteriors with an explicit vocabulary. It does **not** implement
    /// full encoder/decoder/joiner RNN-T decoding or claim Parakeet v3 WER;
    /// unsupported graph signatures fail fast with a descriptive error.
    ///
    /// Uses the shared process-wide `ort` environment from `crate::vad`
    /// (telemetry disabled), since `ort` allows only one `Environment` per
    /// process and `asr-ort` implies `silero-ort`.
    /// `LoadOpts::initial_prompt`, `DecodeOpts::language`, `DecodeOpts::context`
    /// and `DecodeOpts::punctuation` are not supported by this adapter.
    pub struct ParakeetOnnx {
        info: EngineInfo,
        config: OnnxAsrConfig,
        session: Option<Session>,
        input_name: Option<String>,
        output_name: Option<String>,
        output_kind: Option<OnnxOutputKind>,
        vocab: Vec<String>,
        blank_index: Option<usize>,
    }

    impl Default for ParakeetOnnx {
        fn default() -> Self {
            Self::new()
        }
    }

    impl ParakeetOnnx {
        /// Create an adapter with the default conservative I/O contract.
        pub fn new() -> Self {
            Self::with_config(OnnxAsrConfig::default())
        }

        /// Create an adapter with an explicit ONNX I/O configuration.
        pub fn with_config(config: OnnxAsrConfig) -> Self {
            Self {
                info: EngineInfo {
                    name: "parakeet-onnx".into(),
                    languages: vec!["en".into()],
                    supports_streaming: false,
                    memory_estimate_mib: 1024,
                },
                config,
                session: None,
                input_name: None,
                output_name: None,
                output_kind: None,
                vocab: Vec::new(),
                blank_index: None,
            }
        }

        /// Output signature detected when the model was loaded.
        pub fn output_kind(&self) -> Option<OnnxOutputKind> {
            self.output_kind
        }

        /// Execution provider; this build uses CPU only.
        pub fn accelerator(&self) -> &'static str {
            "cpu"
        }
    }

    impl AsrEngine for ParakeetOnnx {
        fn info(&self) -> &EngineInfo {
            &self.info
        }

        fn load(&mut self, model: &ModelHandle, opts: &LoadOpts) -> Result<()> {
            // A failed load must leave the engine unloaded.
            self.unload();
            validate_model_file(&model.path)?;
            if self.config.text_output.is_some() && self.config.logits_output.is_some() {
                return Err(Error::Model(
                    "onnx config cannot set both text_output and logits_output".into(),
                ));
            }
            if self.config.logits_output.is_some() && self.config.vocab_path.is_none() {
                return Err(Error::Model(
                    "onnx logits_output requires vocab_path".into(),
                ));
            }
            if let Some(accelerator) = opts.accelerator.as_deref() {
                let accelerator = accelerator.to_ascii_lowercase();
                if !accelerator.is_empty() && !matches!(accelerator.as_str(), "cpu" | "auto") {
                    // Only the CPU execution provider is compiled in for asr-ort.
                    tracing::debug!(reason = %"onnx cpu fallback", "accelerator unavailable");
                }
            }

            let (vocab, blank_index) = match self.config.vocab_path.as_deref() {
                Some(path) => load_vocab(path)?,
                None => (Vec::new(), None),
            };
            let env = ort_environment()
                .map_err(|e| Error::Model(format!("onnx environment init failed: {e}")))?;
            let mut builder = Session::builder(env)
                .map_err(|e| Error::Model(format!("onnx session builder: {e}")))?;
            if let Some(threads) = opts.threads {
                let threads = threads.clamp(1, i32::MAX as usize);
                builder = builder
                    .with_intra_threads(threads)
                    .map_err(|e| Error::Model(format!("onnx thread config: {e}")))?;
            }
            let session = builder
                .commit_from_file(&model.path)
                .map_err(|e| Error::Model(format!("onnx model load failed: {e}")))?;
            let (input_name, output_name, output_kind) =
                inspect_signature(&session, &self.config, &vocab)?;

            self.input_name = Some(input_name);
            self.output_name = Some(output_name);
            self.output_kind = Some(output_kind);
            self.vocab = vocab;
            self.blank_index = blank_index;
            self.session = Some(session);
            Ok(())
        }

        fn transcribe(
            &mut self,
            audio: &[f32],
            _opts: &DecodeOpts,
            cancel: &CancelToken,
        ) -> Result<Transcript> {
            cancel.check()?;
            let Some(session) = self.session.as_mut() else {
                return Err(Error::Asr("parakeet/onnx engine not loaded".into()));
            };
            if audio.is_empty() {
                return Ok(Transcript {
                    text: String::new(),
                    segments: Vec::new(),
                    language: None,
                    no_speech: true,
                    filtered: false,
                });
            }
            let input_name = self
                .input_name
                .as_deref()
                .ok_or_else(|| Error::Asr("parakeet/onnx engine not loaded".into()))?;
            let output_name = self
                .output_name
                .as_deref()
                .ok_or_else(|| Error::Asr("parakeet/onnx engine not loaded".into()))?;
            let kind = self
                .output_kind
                .ok_or_else(|| Error::Asr("parakeet/onnx engine not loaded".into()))?;

            let tensor = TensorRef::from_array_view(([1_i64, audio.len() as i64], audio))
                .map_err(|e| Error::Asr(format!("onnx input tensor: {e}")))?;
            let run_options = Arc::new(
                RunOptions::new().map_err(|e| Error::Asr(format!("onnx run options: {e}")))?,
            );
            // Watch the cancel token during inference and signal ONNX Runtime
            // to terminate between kernels.
            let done = Arc::new(AtomicBool::new(false));
            let watcher_cancel = cancel.clone();
            let watcher_options = Arc::clone(&run_options);
            let watcher_done = Arc::clone(&done);
            let watcher = std::thread::spawn(move || {
                while !watcher_done.load(Ordering::Relaxed) {
                    if watcher_cancel.is_cancelled() {
                        let _ = watcher_options.terminate();
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
            });
            let result =
                session.run_with_options(ort::inputs! { input_name => tensor }, &*run_options);
            done.store(true, Ordering::Relaxed);
            let _ = watcher.join();
            cancel.check()?;
            let outputs = result.map_err(|e| Error::Asr(format!("onnx inference failed: {e}")))?;
            let value = outputs
                .get(output_name)
                .ok_or_else(|| Error::Asr("onnx output missing".into()))?;

            let text = match kind {
                OnnxOutputKind::Text => value
                    .try_extract_strings()
                    .map(|(_, strings)| {
                        strings
                            .into_iter()
                            .map(|s| s.trim().to_owned())
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .map_err(|e| Error::Asr(format!("onnx text output: {e}")))?,
                OnnxOutputKind::Logits => {
                    let (_, data) = value
                        .try_extract_tensor::<f32>()
                        .map_err(|e| Error::Asr(format!("onnx logits output: {e}")))?;
                    if self.vocab.is_empty() || data.len() % self.vocab.len() != 0 {
                        return Err(Error::Asr(format!(
                            "onnx logits size {} is incompatible with vocabulary size {}",
                            data.len(),
                            self.vocab.len()
                        )));
                    }
                    decode_logits(data, &self.vocab, self.blank_index)
                }
            };
            let no_speech = text.trim().is_empty();
            Ok(Transcript {
                no_speech,
                ..Transcript::simple(text)
            })
        }

        fn unload(&mut self) {
            self.session = None;
            self.input_name = None;
            self.output_name = None;
            self.output_kind = None;
            self.vocab.clear();
            self.blank_index = None;
        }

        fn is_loaded(&self) -> bool {
            self.session.is_some()
        }
    }

    fn validate_model_file(path: &Path) -> Result<()> {
        if !path.is_file() {
            return Err(Error::Model(format!(
                "onnx model not found: {}",
                path.display()
            )));
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !ext.eq_ignore_ascii_case("onnx") && !ext.eq_ignore_ascii_case("ort") {
            return Err(Error::Model(format!(
                "onnx model must have .onnx or .ort extension: {}",
                path.display()
            )));
        }
        let meta = std::fs::metadata(path)?;
        if meta.len() == 0 {
            return Err(Error::Model("onnx model file is empty".into()));
        }
        Ok(())
    }

    fn inspect_signature(
        session: &Session,
        config: &OnnxAsrConfig,
        vocab: &[String],
    ) -> Result<(String, String, OnnxOutputKind)> {
        let inputs = session.inputs();
        let input = match config.waveform_input.as_deref() {
            Some(name) => inputs
                .iter()
                .find(|i| i.name() == name)
                .ok_or_else(|| Error::Model(format!("onnx waveform input '{name}' not found")))?,
            None if inputs.len() == 1 => &inputs[0],
            None => {
                return Err(Error::Model(
                    "onnx ASR requires waveform_input when the graph has multiple inputs".into(),
                ));
            }
        };
        let input_shape = input.dtype().tensor_shape();
        if input.dtype().tensor_type() != Some(TensorElementType::Float)
            || !input_shape.is_some_and(|s| s.len() == 2 && matches!(s[0], 1 | -1))
        {
            return Err(unsupported_signature(input.dtype(), None));
        }

        let outputs = session.outputs();
        let output = match config
            .text_output
            .as_deref()
            .or(config.logits_output.as_deref())
        {
            Some(name) => outputs
                .iter()
                .find(|o| o.name() == name)
                .ok_or_else(|| Error::Model(format!("onnx output '{name}' not found")))?,
            None if outputs.len() == 1 => &outputs[0],
            None => {
                return Err(Error::Model(
                    "onnx ASR requires text_output or logits_output when the graph has multiple outputs"
                        .into(),
                ));
            }
        };
        let kind = match output.dtype().tensor_type() {
            Some(TensorElementType::String) if config.logits_output.is_none() => {
                OnnxOutputKind::Text
            }
            Some(TensorElementType::Float) if config.text_output.is_none() && !vocab.is_empty() => {
                let shape = output.dtype().tensor_shape();
                if !shape.is_some_and(|s| (2..=3).contains(&s.len())) {
                    return Err(unsupported_signature(input.dtype(), Some(output.dtype())));
                }
                OnnxOutputKind::Logits
            }
            _ => return Err(unsupported_signature(input.dtype(), Some(output.dtype()))),
        };
        Ok((input.name().to_owned(), output.name().to_owned(), kind))
    }

    fn unsupported_signature(
        input: &ort::value::ValueType,
        output: Option<&ort::value::ValueType>,
    ) -> Error {
        Error::Model(format!(
            "unsupported ONNX ASR I/O signature: input {input}, output {}; expected f32 [1, N] waveform and a string output or [T, V]/[1, T, V] float posteriors with vocab_path (configure OnnxAsrConfig)",
            output.map_or("none".into(), |o| o.to_string())
        ))
    }

    fn load_vocab(path: &Path) -> Result<(Vec<String>, Option<usize>)> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| Error::Model(format!("onnx vocab read failed: {e}")))?;
        let mut indexed: Vec<(usize, String)> = Vec::new();
        let mut sequential: Vec<String> = Vec::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.split_whitespace();
            let label = parts.next().unwrap_or("").to_owned();
            match parts.next().and_then(|id| id.parse::<usize>().ok()) {
                Some(id) => indexed.push((id, label)),
                None => sequential.push(label),
            }
        }
        let vocab = if indexed.is_empty() {
            sequential
        } else {
            let max_id = indexed.iter().map(|(id, _)| *id).max().unwrap_or(0);
            let mut vocab = vec![String::new(); max_id + 1];
            for (id, label) in indexed {
                vocab[id] = label;
            }
            vocab
        };
        if vocab.is_empty() {
            return Err(Error::Model("onnx vocabulary is empty".into()));
        }
        let blank_index = vocab.iter().position(|token| is_blank_token(token));
        Ok((vocab, blank_index))
    }

    fn is_blank_token(token: &str) -> bool {
        matches!(token, "<blk>" | "<blank>" | "[blank]" | "<pad>" | "_")
    }

    fn decode_logits(data: &[f32], vocab: &[String], blank_index: Option<usize>) -> String {
        let width = vocab.len();
        let frames = data.len() / width;
        let mut last_id: Option<usize> = None;
        let mut tokens: Vec<&str> = Vec::new();
        for frame in 0..frames {
            let row = &data[frame * width..(frame + 1) * width];
            let mut best_id = 0;
            let mut best_value = f32::NEG_INFINITY;
            for (id, &value) in row.iter().enumerate() {
                if value > best_value {
                    best_value = value;
                    best_id = id;
                }
            }
            if Some(best_id) == blank_index || is_blank_token(&vocab[best_id]) {
                continue;
            }
            if last_id == Some(best_id) {
                continue;
            }
            last_id = Some(best_id);
            let token = vocab[best_id].as_str();
            if !matches!(token, "<sos>" | "<eos>" | "<unk>" | "<s>" | "</s>") {
                tokens.push(token);
            }
        }
        let text = if tokens.iter().any(|token| token.contains('▁')) {
            tokens.concat().replace('▁', " ")
        } else {
            tokens.join(" ")
        };
        text.split_whitespace().collect::<Vec<_>>().join(" ")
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

    #[cfg(feature = "asr-whisper")]
    #[test]
    fn whisper_rejects_missing_model_and_stays_unloaded() {
        let mut asr = WhisperCpp::new();
        let model = ModelHandle {
            id: "missing".into(),
            path: PathBuf::from("/nonexistent/ggml-tiny.bin"),
            family: "ggml-tiny".into(),
            language: None,
        };
        assert!(matches!(
            asr.load(&model, &LoadOpts::default()),
            Err(Error::Model(_))
        ));
        assert!(!asr.is_loaded());
        assert_eq!(asr.accelerator(), "cpu");
        let cancel = CancelToken::new();
        assert!(matches!(
            asr.transcribe(&[0.0; 16], &DecodeOpts::default(), &cancel),
            Err(Error::Asr(_))
        ));
    }

    #[cfg(feature = "asr-ort")]
    #[test]
    fn parakeet_rejects_invalid_model_and_stays_unloaded() {
        let mut asr = ParakeetOnnx::new();
        let model = ModelHandle {
            id: "missing".into(),
            path: PathBuf::from("/nonexistent/model.onnx"),
            family: "parakeet".into(),
            language: None,
        };
        assert!(matches!(
            asr.load(&model, &LoadOpts::default()),
            Err(Error::Model(_))
        ));
        assert!(!asr.is_loaded());
        assert_eq!(asr.accelerator(), "cpu");
        let cancel = CancelToken::new();
        assert!(matches!(
            asr.transcribe(&[0.0; 16], &DecodeOpts::default(), &cancel),
            Err(Error::Asr(_))
        ));
    }

    #[cfg(feature = "asr-ort")]
    #[test]
    fn parakeet_rejects_conflicting_config() {
        let mut asr = ParakeetOnnx::with_config(OnnxAsrConfig {
            text_output: Some("text".into()),
            logits_output: Some("logits".into()),
            ..OnnxAsrConfig::default()
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("model.onnx");
        std::fs::write(&path, b"not a real onnx graph").unwrap();
        let model = ModelHandle {
            id: "dummy".into(),
            path,
            family: "parakeet".into(),
            language: None,
        };
        assert!(matches!(
            asr.load(&model, &LoadOpts::default()),
            Err(Error::Model(_))
        ));
        assert!(!asr.is_loaded());
    }
}
