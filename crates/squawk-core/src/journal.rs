//! Append-only crash-safe session journal and bounded segment storage.
//!
//! Each record is `[magic:4][length:4][crc32:4][json:length]`. Recovery returns
//! the longest valid prefix, so a crash at any byte produces a consistent state.
//! Raw audio is stored in per-segment files and deleted after commit unless
//! `keep_audio` is enabled.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

const MAGIC: &[u8; 4] = b"SQJ1";
const MAX_RECORD_BYTES: usize = 8 * 1024 * 1024;

/// A journaled event in a long-form dictation session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum JournalRecord {
    /// Session started at Unix epoch milliseconds.
    SessionStart {
        /// Unix epoch milliseconds at session start.
        started_ms: u64,
    },
    /// A speech segment was captured to `audio_path`.
    SegmentCaptured {
        /// Monotonic segment index.
        index: usize,
        /// Relative path to the audio file inside the session directory.
        audio_path: String,
        /// Number of 16 kHz mono samples.
        samples: usize,
    },
    /// A segment was transcribed and committed.
    SegmentCommitted {
        /// Monotonic segment index.
        index: usize,
        /// Committed text (stored encrypted by the history layer when enabled).
        text: String,
    },
    /// A segment was dropped (cancelled or hallucination-filtered).
    SegmentDropped {
        /// Monotonic segment index.
        index: usize,
        /// Reason code, never containing transcript text.
        reason: String,
    },
    /// Session ended cleanly.
    SessionEnd {
        /// Unix epoch milliseconds at session end.
        ended_ms: u64,
    },
}

impl JournalRecord {
    /// Segment index, if this record refers to a segment.
    pub fn segment_index(&self) -> Option<usize> {
        match self {
            Self::SegmentCaptured { index, .. }
            | Self::SegmentCommitted { index, .. }
            | Self::SegmentDropped { index, .. } => Some(*index),
            _ => None,
        }
    }
}

/// Frames a record with magic, length and CRC32.
pub fn encode_record(record: &JournalRecord) -> Result<Vec<u8>> {
    let body = serde_json::to_vec(record).map_err(|e| Error::Journal(e.to_string()))?;
    if body.len() > MAX_RECORD_BYTES {
        return Err(Error::Journal("journal record too large".into()));
    }
    let crc = crc32fast::hash(&body);
    let mut out = Vec::with_capacity(12 + body.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

/// Reads the longest valid prefix of framed records from `bytes`.
/// Trailing truncated or corrupted bytes are reported as `trailing_bytes`.
pub fn decode_prefix(bytes: &[u8]) -> (Vec<JournalRecord>, usize) {
    let mut records = Vec::new();
    let mut offset = 0usize;
    while offset + 12 <= bytes.len() {
        if &bytes[offset..offset + 4] != MAGIC {
            break;
        }
        let len = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let crc = u32::from_le_bytes(bytes[offset + 8..offset + 12].try_into().unwrap());
        if len > MAX_RECORD_BYTES || offset + 12 + len > bytes.len() {
            break;
        }
        let body = &bytes[offset + 12..offset + 12 + len];
        if crc32fast::hash(body) != crc {
            break;
        }
        match serde_json::from_slice::<JournalRecord>(body) {
            Ok(record) => records.push(record),
            Err(_) => break,
        }
        offset += 12 + len;
    }
    (records, bytes.len() - offset)
}

/// Append-only journal writer.
pub struct JournalWriter {
    file: File,
    dir: PathBuf,
    records_written: usize,
}

impl JournalWriter {
    /// Create or reopen a journal in `dir`.
    pub fn open(dir: impl AsRef<Path>) -> Result<Self> {
        let dir = dir.as_ref();
        std::fs::create_dir_all(dir)?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("journal.bin"))?;
        let existing = std::fs::read(dir.join("journal.bin")).unwrap_or_default();
        let (records, trailing) = decode_prefix(&existing);
        if trailing > 0 {
            // Truncate torn tail left by a crash so subsequent appends stay valid.
            let valid_len = existing.len() - trailing;
            file = OpenOptions::new()
                .write(true)
                .open(dir.join("journal.bin"))?;
            file.set_len(valid_len as u64)?;
            file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("journal.bin"))?;
        }
        Ok(Self {
            file,
            dir: dir.to_path_buf(),
            records_written: records.len(),
        })
    }

    /// Append one record and flush to disk.
    pub fn append(&mut self, record: &JournalRecord) -> Result<()> {
        let bytes = encode_record(record)?;
        self.file.write_all(&bytes)?;
        self.file.flush()?;
        self.records_written += 1;
        Ok(())
    }

    /// Recover the valid prefix from disk.
    pub fn recover(&self) -> Result<Vec<JournalRecord>> {
        recover(&self.dir)
    }

    /// Number of valid records written in this session.
    pub fn records_written(&self) -> usize {
        self.records_written
    }

    /// Session directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

/// Recover all valid records from a session directory.
pub fn recover(dir: impl AsRef<Path>) -> Result<Vec<JournalRecord>> {
    let bytes = std::fs::read(dir.as_ref().join("journal.bin")).unwrap_or_default();
    Ok(decode_prefix(&bytes).0)
}

/// Reconstructs transcript text and uncommitted segment audio paths from a journal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecoveryState {
    /// Committed text in segment order.
    pub text: String,
    /// Segment indices whose audio was captured but never committed.
    pub uncommitted: Vec<(usize, PathBuf)>,
    /// Whether the journal ended with a clean `SessionEnd`.
    pub clean_end: bool,
}

/// Build a [`RecoveryState`] from journal records.
pub fn replay(records: &[JournalRecord]) -> RecoveryState {
    let mut state = RecoveryState::default();
    let mut committed: Vec<usize> = Vec::new();
    let mut captured: Vec<(usize, PathBuf)> = Vec::new();
    for record in records {
        match record {
            JournalRecord::SegmentCaptured {
                index, audio_path, ..
            } => {
                captured.push((*index, PathBuf::from(audio_path)));
            }
            JournalRecord::SegmentCommitted { index, text } => {
                committed.push(*index);
                state.text.push_str(text);
            }
            JournalRecord::SessionEnd { .. } => state.clean_end = true,
            _ => {}
        }
    }
    state.uncommitted = captured
        .into_iter()
        .filter(|(index, _)| !committed.contains(index))
        .collect();
    state
}

/// Delete committed segment audio files to keep disk usage bounded.
pub fn prune_committed_audio(dir: impl AsRef<Path>, records: &[JournalRecord]) -> Result<usize> {
    let mut committed: Vec<usize> = Vec::new();
    for record in records {
        if let JournalRecord::SegmentCommitted { index, .. } = record {
            committed.push(*index);
        }
    }
    let mut deleted = 0;
    for record in records {
        if let JournalRecord::SegmentCaptured {
            index, audio_path, ..
        } = record
            && committed.contains(index)
        {
            let path = dir.as_ref().join(audio_path);
            if path.exists() {
                std::fs::remove_file(path)?;
                deleted += 1;
            }
        }
    }
    Ok(deleted)
}

/// Read a WAV fixture or recovered segment as raw PCM bytes for re-transcription.
pub fn read_segment_wav(dir: impl AsRef<Path>, relative: &str) -> Result<Vec<u8>> {
    // Path traversal guard: only plain filenames inside segments/.
    let name = Path::new(relative)
        .file_name()
        .ok_or_else(|| Error::Journal("invalid segment path".into()))?;
    Ok(std::fs::read(dir.as_ref().join("segments").join(name))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crash_at_any_byte_yields_prefix() {
        let records = vec![
            JournalRecord::SessionStart { started_ms: 1 },
            JournalRecord::SegmentCaptured {
                index: 0,
                audio_path: "segments/00000.wav".into(),
                samples: 160,
            },
            JournalRecord::SegmentCommitted {
                index: 0,
                text: "hello world".into(),
            },
        ];
        let mut bytes = Vec::new();
        for r in &records {
            bytes.extend_from_slice(&encode_record(r).unwrap());
        }
        for cut in 0..=bytes.len() {
            let (decoded, trailing) = decode_prefix(&bytes[..cut]);
            assert_eq!(decoded.len(), records[..decoded.len()].len());
            assert_eq!(decoded, records[..decoded.len()]);
            assert_eq!(
                trailing,
                cut - decoded
                    .iter()
                    .map(|r| encode_record(r).unwrap().len())
                    .sum::<usize>()
            );
        }
    }

    #[test]
    fn replay_detects_uncommitted_segments() {
        let records = vec![
            JournalRecord::SegmentCaptured {
                index: 0,
                audio_path: "segments/00000.wav".into(),
                samples: 100,
            },
            JournalRecord::SegmentCaptured {
                index: 1,
                audio_path: "segments/00001.wav".into(),
                samples: 100,
            },
            JournalRecord::SegmentCommitted {
                index: 0,
                text: "one ".into(),
            },
        ];
        let state = replay(&records);
        assert_eq!(state.text, "one ");
        assert_eq!(state.uncommitted.len(), 1);
        assert_eq!(state.uncommitted[0].0, 1);
        assert!(!state.clean_end);
    }
}
