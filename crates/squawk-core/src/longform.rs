//! Long-form continuous dictation session runner with bounded memory and
//! crash-safe journaling (see #15).
//!
//! Audio is cut at VAD pauses, each segment is written to disk, transcribed,
//! committed to the journal and then pruned. Five hours of dictation therefore
//! uses O(segment) memory and O(uncommitted audio) disk.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::asr::{
    AsrEngine, CancelToken, DecodeOpts, HallucinationGuard, ModelHandle, write_wav_mono_f32,
};
use crate::journal::{JournalRecord, JournalWriter, prune_committed_audio, recover, replay};
use crate::text::{PipelineConfig, ProcessContext, process};
use crate::{Error, Result};

/// Maximum segment length accepted by the runner (30 s at 16 kHz).
pub const MAX_SEGMENT_SAMPLES: usize = 30 * 16_000;

/// Long-form session settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LongFormConfig {
    /// Retain segment audio after commit (off by default).
    pub keep_audio: bool,
    /// Maximum characters of carried-over context passed to the ASR engine.
    pub context_chars: usize,
    /// Carry context between adjacent segments.
    pub carry_context: bool,
}

impl Default for LongFormConfig {
    fn default() -> Self {
        Self {
            keep_audio: false,
            context_chars: 200,
            carry_context: true,
        }
    }
}

/// A running long-form dictation session.
pub struct LongFormSession {
    dir: PathBuf,
    journal: JournalWriter,
    config: LongFormConfig,
    next_segment: usize,
    committed_text: String,
    hallucination_guard: HallucinationGuard,
}

impl LongFormSession {
    /// Open a new session in `dir` (creates `segments/`).
    pub fn open(dir: impl AsRef<Path>, config: LongFormConfig) -> Result<Self> {
        let dir = dir.as_ref();
        std::fs::create_dir_all(dir.join("segments"))?;
        let mut journal = JournalWriter::open(dir)?;
        journal.append(&JournalRecord::SessionStart {
            started_ms: now_millis(),
        })?;
        Ok(Self {
            dir: dir.to_path_buf(),
            journal,
            config,
            next_segment: 0,
            committed_text: String::new(),
            hallucination_guard: HallucinationGuard::default(),
        })
    }

    /// Session directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// All committed text so far.
    pub fn committed_text(&self) -> &str {
        &self.committed_text
    }

    /// Number of segments processed.
    pub fn segments_processed(&self) -> usize {
        self.next_segment
    }

    /// Process one audio segment (16 kHz mono f32, <= 30 s), returning the
    /// committed text if the segment was not dropped.
    pub fn push_segment(
        &mut self,
        samples: &[f32],
        engine: &mut dyn AsrEngine,
        model: &ModelHandle,
        pipeline: &PipelineConfig,
        ctx: &ProcessContext,
        cancel: &CancelToken,
    ) -> Result<Option<String>> {
        cancel.check()?;
        if samples.is_empty() {
            return Ok(None);
        }
        if samples.len() > MAX_SEGMENT_SAMPLES {
            return Err(Error::Audio("segment exceeds 30 s hard maximum".into()));
        }
        let index = self.next_segment;
        self.next_segment += 1;
        let relative = format!("segments/{index:05}.wav");
        write_wav_mono_f32(&self.dir.join(&relative), samples)?;
        self.journal.append(&JournalRecord::SegmentCaptured {
            index,
            audio_path: relative.clone(),
            samples: samples.len(),
        })?;

        let decode_opts = DecodeOpts {
            language: model.language.clone(),
            punctuation: true,
            context: self.config.carry_context.then(|| {
                let tail = self
                    .committed_text
                    .chars()
                    .rev()
                    .take(self.config.context_chars)
                    .collect::<String>();
                tail.chars().rev().collect()
            }),
        };
        let transcript = engine.transcribe(samples, &decode_opts, cancel)?;
        let audio_seconds = samples.len() as f32 / 16_000.0;
        let guarded = self.hallucination_guard.apply(transcript, audio_seconds);
        let text = process(&guarded.text, pipeline, ctx).text;

        if guarded.filtered || text.trim().is_empty() {
            self.journal.append(&JournalRecord::SegmentDropped {
                index,
                reason: if guarded.filtered {
                    "hallucination_guard"
                } else {
                    "empty"
                }
                .into(),
            })?;
            if !self.config.keep_audio {
                let _ = std::fs::remove_file(self.dir.join(&relative));
            }
            return Ok(None);
        }

        self.journal.append(&JournalRecord::SegmentCommitted {
            index,
            text: text.clone(),
        })?;
        self.committed_text.push_str(&text);
        if !self.config.keep_audio {
            let records = self.journal.recover()?;
            prune_committed_audio(&self.dir, &records)?;
        }
        Ok(Some(text))
    }

    /// End the session cleanly.
    pub fn finish(&mut self) -> Result<()> {
        self.journal.append(&JournalRecord::SessionEnd {
            ended_ms: now_millis(),
        })
    }
}

/// Result of recovering a crashed long-form session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveredSession {
    /// Committed transcript text.
    pub text: String,
    /// Uncommitted segment audio paths to re-transcribe.
    pub uncommitted: Vec<(usize, PathBuf)>,
    /// True when the journal ended with a clean `SessionEnd`.
    pub clean_end: bool,
}

/// Recover committed text and uncommitted segment audio from `dir`.
pub fn recover_session(dir: impl AsRef<Path>) -> Result<RecoveredSession> {
    let records = recover(dir)?;
    let state = replay(&records);
    Ok(RecoveredSession {
        text: state.text,
        uncommitted: state.uncommitted,
        clean_end: state.clean_end,
    })
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asr::FakeAsr;
    use crate::asr::LoadOpts;

    #[test]
    fn session_commits_segments_and_prunes_audio() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = LongFormSession::open(dir.path(), LongFormConfig::default()).unwrap();
        let mut asr = FakeAsr::with_canned("hello world");
        let model = ModelHandle {
            id: "fake".into(),
            path: "fake".into(),
            family: "fake".into(),
            language: None,
        };
        asr.load(&model, &LoadOpts::default()).unwrap();
        let cfg = PipelineConfig::default();
        let ctx = ProcessContext::default();
        let cancel = CancelToken::new();
        let out = session
            .push_segment(&[0.1; 16_000], &mut asr, &model, &cfg, &ctx, &cancel)
            .unwrap();
        assert_eq!(out.as_deref(), Some("Hello world "));
        assert_eq!(session.committed_text(), "Hello world ");
        assert!(!dir.path().join("segments/00000.wav").exists());
        session.finish().unwrap();
        let recovered = recover_session(dir.path()).unwrap();
        assert_eq!(recovered.text, "Hello world ");
        assert!(recovered.uncommitted.is_empty());
        assert!(recovered.clean_end);
    }

    #[test]
    fn recovery_finds_uncommitted_audio_after_crash() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = LongFormSession::open(
            dir.path(),
            LongFormConfig {
                keep_audio: true,
                ..LongFormConfig::default()
            },
        )
        .unwrap();
        let mut asr = FakeAsr::with_canned("first segment");
        let model = ModelHandle {
            id: "fake".into(),
            path: "fake".into(),
            family: "fake".into(),
            language: None,
        };
        asr.load(&model, &LoadOpts::default()).unwrap();
        let cancel = CancelToken::new();
        session
            .push_segment(
                &[0.1; 8000],
                &mut asr,
                &model,
                &PipelineConfig::default(),
                &ProcessContext::default(),
                &cancel,
            )
            .unwrap();
        // Simulate a crash with an uncommitted second segment captured.
        let records = session.journal.recover().unwrap();
        let mut bytes = Vec::new();
        for r in &records {
            bytes.extend_from_slice(&crate::journal::encode_record(r).unwrap());
        }
        bytes.extend_from_slice(
            &crate::journal::encode_record(&JournalRecord::SegmentCaptured {
                index: 1,
                audio_path: "segments/00001.wav".into(),
                samples: 8000,
            })
            .unwrap(),
        );
        std::fs::write(dir.path().join("journal.bin"), bytes).unwrap();
        let recovered = recover_session(dir.path()).unwrap();
        assert_eq!(recovered.text, "First segment ");
        assert_eq!(recovered.uncommitted.len(), 1);
        assert!(!recovered.clean_end);
    }

    #[test]
    fn oversized_segment_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = LongFormSession::open(dir.path(), LongFormConfig::default()).unwrap();
        let mut asr = FakeAsr::new();
        let model = ModelHandle {
            id: "fake".into(),
            path: "fake".into(),
            family: "fake".into(),
            language: None,
        };
        let err = session.push_segment(
            &vec![0.0; MAX_SEGMENT_SAMPLES + 1],
            &mut asr,
            &model,
            &PipelineConfig::default(),
            &ProcessContext::default(),
            &CancelToken::new(),
        );
        assert!(err.is_err());
    }
}
