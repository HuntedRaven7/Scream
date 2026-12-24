//! Whisper-style normalization and WER/CER scoring for ASR evaluation.

use serde::{Deserialize, Serialize};

/// One (audio, reference text) evaluation item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalItem {
    /// Display name for the clip.
    pub id: String,
    /// Path to a 16 kHz mono WAV file.
    pub audio: String,
    /// Ground-truth transcript.
    pub reference: String,
}

/// Manifest of evaluation items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalManifest {
    /// Manifest format version.
    pub version: u32,
    /// Evaluation items.
    pub items: Vec<EvalItem>,
}

/// Aggregate evaluation report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvalReport {
    /// Number of evaluated clips.
    pub clips: usize,
    /// Word error rate (0..=1+).
    pub wer: f64,
    /// Character error rate.
    pub cer: f64,
    /// Real-time factor (decode seconds / audio seconds).
    pub rtf: f64,
    /// Total reference words.
    pub reference_words: usize,
    /// Total substitutions + deletions + insertions.
    pub errors: usize,
}

/// Normalize text before scoring (lowercase, strip punctuation, collapse space).
pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_space = false;
    for ch in text.to_lowercase().chars() {
        if ch.is_alphanumeric() || ch == '\'' {
            out.push(ch);
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    out.trim().to_string()
}

/// Levenshtein edit distance over slices of comparable tokens.
pub fn edit_distance<T: Eq>(a: &[T], b: &[T]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0; b.len() + 1];
    for (i, x) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let cost = usize::from(x != y);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

/// Compute WER and CER from paired reference/hypothesis strings.
pub fn score(references: &[String], hypotheses: &[String]) -> (f64, f64, usize, usize) {
    let mut ref_words = 0;
    let mut word_errors = 0;
    let mut ref_chars = 0;
    let mut char_errors = 0;
    for (r, h) in references.iter().zip(hypotheses) {
        let r = normalize(r);
        let h = normalize(h);
        let rw: Vec<&str> = r.split_whitespace().collect();
        let hw: Vec<&str> = h.split_whitespace().collect();
        ref_words += rw.len();
        word_errors += edit_distance(&rw, &hw);
        let rc: Vec<char> = r.chars().collect();
        let hc: Vec<char> = h.chars().collect();
        ref_chars += rc.len();
        char_errors += edit_distance(&rc, &hc);
    }
    let wer = if ref_words == 0 {
        0.0
    } else {
        word_errors as f64 / ref_words as f64
    };
    let cer = if ref_chars == 0 {
        0.0
    } else {
        char_errors as f64 / ref_chars as f64
    };
    (wer, cer, ref_words, word_errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_match_zero_error() {
        let (wer, cer, words, errors) = score(&["Hello, world!".into()], &["hello world".into()]);
        assert_eq!((wer, cer, words, errors), (0.0, 0.0, 2, 0));
    }

    #[test]
    fn one_substitution_and_one_deletion() {
        let (wer, _, words, errors) =
            score(&["the quick brown fox".into()], &["the quick red".into()]);
        assert_eq!(words, 4);
        assert_eq!(errors, 2);
        assert!((wer - 0.5).abs() < 1e-9);
    }
}
