//! Composable, deterministic text post-processing pipeline.
//!
//! Each stage is a pure function over `&str` with explicit context, so the
//! whole pipeline can be property-tested on arbitrary Unicode. Code mode is a
//! first-class v1 mode for developers: voice commands and filler removal are
//! disabled, and spoken symbol names are expanded.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

/// Editing commands recognized from spoken phrases.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceCommand {
    /// Delete the last emitted utterance.
    DeleteThat,
    /// Scratch the current take.
    ScratchThat,
    /// Select the last sentence in the target app.
    SelectLastSentence,
    /// Insert a newline.
    NewLine,
}

/// Context passed to the pipeline.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcessContext {
    /// Focused application name, if detectable.
    pub app: Option<String>,
    /// IDE/terminal-oriented dictation mode.
    pub code_mode: bool,
}

/// Configuration for deterministic post-processing stages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineConfig {
    /// Remove filler words (`um`, `uh`, ...). Off in code mode.
    pub remove_fillers: bool,
    /// Recognize spoken punctuation and editing commands. Off in code mode.
    pub voice_commands: bool,
    /// Convert spelled-out numbers to digits.
    pub inverse_text_normalization: bool,
    /// Capitalize sentence starts and the standalone pronoun "i".
    pub auto_capitalize: bool,
    /// Append a trailing space after committed text.
    pub trailing_space: bool,
    /// User replacement rules, applied longest-key-first and case-aware.
    pub replacements: BTreeMap<String, String>,
    /// Spoken trigger to expanded text.
    pub snippets: BTreeMap<String, String>,
    /// Expand spoken symbol names ("colon", "open brace") in code mode.
    pub code_symbols: bool,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self {
            remove_fillers: true,
            voice_commands: true,
            inverse_text_normalization: true,
            auto_capitalize: true,
            trailing_space: true,
            replacements: BTreeMap::new(),
            snippets: BTreeMap::new(),
            code_symbols: true,
        }
    }
}

/// Output of [`process`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Processed {
    /// Final text ready for insertion.
    pub text: String,
    /// Editing commands extracted from the utterance.
    pub commands: Vec<VoiceCommand>,
}

/// Run all configured stages in order.
pub fn process(input: &str, config: &PipelineConfig, ctx: &ProcessContext) -> Processed {
    let mut text = normalize(input);
    let mut commands = Vec::new();

    if config.remove_fillers && !ctx.code_mode {
        text = remove_fillers(&text);
    }
    if config.voice_commands && !ctx.code_mode {
        let (rest, cmds) = extract_commands(&text);
        text = rest;
        commands = cmds;
    }
    if config.inverse_text_normalization {
        text = inverse_numbers(&text);
    }
    if ctx.code_mode && config.code_symbols {
        text = expand_code_symbols(&text);
    }
    if config.auto_capitalize {
        text = capitalize(&text);
    }
    if !config.replacements.is_empty() {
        text = apply_replacements(&text, &config.replacements);
    }
    if !config.snippets.is_empty() && !ctx.code_mode {
        text = apply_snippets(&text, &config.snippets);
    }
    text = normalize(&text);
    if config.trailing_space && !text.is_empty() && !text.ends_with('\n') && !text.ends_with(' ') {
        text.push(' ');
    }
    Processed { text, commands }
}

/// Collapse whitespace and strip zero-width/bidi control characters.
pub fn normalize(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut last_space = false;
    for ch in input.chars() {
        if ch.is_control() && ch != '\n' && ch != '\t' {
            continue;
        }
        if ch == '\n' {
            out.push('\n');
            last_space = false;
        } else if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    out.trim().to_string()
}

const FILLERS: &[&str] = &["um", "uh", "erm", "er", "ah"];

/// Remove standalone filler words while preserving punctuation and casing.
pub fn remove_fillers(input: &str) -> String {
    let mut out = Vec::new();
    for word in input.split_inclusive(char::is_whitespace) {
        let trimmed = word.trim();
        let lower = trimmed
            .trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase();
        if FILLERS.contains(&lower.as_str()) {
            continue;
        }
        out.push(word);
    }
    normalize(&out.concat())
}

/// Recognize exact spoken command phrases; returns remaining text and commands.
pub fn extract_commands(input: &str) -> (String, Vec<VoiceCommand>) {
    let lower = input.trim().to_lowercase();
    match lower.as_str() {
        "delete that" => return (String::new(), vec![VoiceCommand::DeleteThat]),
        "scratch that" => return (String::new(), vec![VoiceCommand::ScratchThat]),
        "select last sentence" => return (String::new(), vec![VoiceCommand::SelectLastSentence]),
        "new line" | "newline" => return ("\n".into(), vec![VoiceCommand::NewLine]),
        _ => {}
    }
    let mut out = input.to_string();
    let replacements: &[(&str, &str)] = &[
        (" period", "."),
        (" comma", ","),
        (" question mark", "?"),
        (" exclamation mark", "!"),
        (" colon", ":"),
        (" semicolon", ";"),
        (" new line", "\n"),
    ];
    for (phrase, symbol) in replacements {
        if lower.ends_with(phrase) {
            let cut = out.len() - phrase.len();
            out.truncate(cut);
            out.push_str(symbol);
            break;
        }
    }
    (out.trim().to_string(), Vec::new())
}

const UNITS: &[&str] = &[
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const TENS: &[&str] = &[
    "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];

fn word_to_number(words: &[&str]) -> Option<i64> {
    let mut total = 0_i64;
    let mut current = 0_i64;
    for &word in words {
        if let Some(idx) = UNITS.iter().position(|&u| u == word) {
            current += idx as i64;
        } else if let Some(idx) = TENS.iter().position(|&t| !t.is_empty() && t == word) {
            current += (idx * 10) as i64;
        } else if word == "hundred" {
            current = (current.max(1)) * 100;
        } else if word == "thousand" {
            total += current.max(1) * 1000;
            current = 0;
        } else {
            return None;
        }
    }
    Some(total + current)
}

/// Convert simple spoken number phrases to digits.
pub fn inverse_numbers(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut number_words: Vec<String> = Vec::new();
    let mut pending_suffix = String::new();
    for token in input.split_inclusive(char::is_whitespace) {
        let trimmed = token.trim();
        let suffix_len = trimmed
            .chars()
            .rev()
            .take_while(|c| !c.is_alphanumeric())
            .count();
        let byte_suffix = if suffix_len == 0 {
            trimmed.len()
        } else {
            trimmed
                .char_indices()
                .rev()
                .nth(suffix_len - 1)
                .map_or(0, |(i, _)| i)
        };
        let (word_part, suffix) = trimmed.split_at(byte_suffix);
        let word = word_part.to_lowercase();
        if matches!(
            word.as_str(),
            "zero"
                | "one"
                | "two"
                | "three"
                | "four"
                | "five"
                | "six"
                | "seven"
                | "eight"
                | "nine"
                | "ten"
                | "eleven"
                | "twelve"
                | "thirteen"
                | "fourteen"
                | "fifteen"
                | "sixteen"
                | "seventeen"
                | "eighteen"
                | "nineteen"
                | "twenty"
                | "thirty"
                | "forty"
                | "fifty"
                | "sixty"
                | "seventy"
                | "eighty"
                | "ninety"
                | "hundred"
                | "thousand"
        ) {
            number_words.push(word);
            pending_suffix.push_str(suffix);
            continue;
        }
        if !number_words.is_empty() {
            flush_numbers(&mut out, &number_words, &pending_suffix);
            number_words.clear();
            pending_suffix.clear();
        }
        out.push_str(token);
    }
    if !number_words.is_empty() {
        flush_numbers(&mut out, &number_words, &pending_suffix);
    }
    out
}

fn flush_numbers(out: &mut String, words: &[String], suffix: &str) {
    let refs: Vec<&str> = words.iter().map(String::as_str).collect();
    match word_to_number(&refs) {
        Some(n) => out.push_str(&n.to_string()),
        None => out.push_str(&words.join(" ")),
    }
    out.push_str(suffix);
}

/// Expand spoken symbol names used in code dictation.
pub fn expand_code_symbols(input: &str) -> String {
    let map: &[(&str, &str)] = &[
        (" open brace ", " { "),
        (" close brace ", " } "),
        (" open bracket ", " [ "),
        (" close bracket ", " ] "),
        (" open paren ", " ( "),
        (" close paren ", " ) "),
        (" less than ", " < "),
        (" greater than ", " > "),
        (" arrow ", " -> "),
        (" equals ", " = "),
        (" colon ", ": "),
        (" semicolon ", "; "),
        (" comma ", ", "),
        (" dot ", "."),
    ];
    let mut text = format!(" {input} ");
    for (phrase, symbol) in map {
        text = text.replace(phrase, symbol);
    }
    normalize(&text)
}

/// Capitalize sentence starts and standalone "i".
pub fn capitalize(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut start_of_sentence = true;
    for word in input.split_inclusive(char::is_whitespace) {
        let trimmed = word.trim();
        if trimmed == "i" {
            out.push_str(&word.replacen('i', "I", 1));
        } else if start_of_sentence {
            let mut chars = word.chars();
            if let Some(first) = chars.next() {
                out.extend(first.to_uppercase());
                out.push_str(chars.as_str());
            }
        } else {
            out.push_str(word);
        }
        if trimmed.ends_with('.')
            || trimmed.ends_with('?')
            || trimmed.ends_with('!')
            || trimmed.ends_with('\n')
        {
            start_of_sentence = true;
        } else if !trimmed.is_empty() {
            start_of_sentence = false;
        }
    }
    out
}

/// Apply case-aware replacements, longest key first.
pub fn apply_replacements(input: &str, replacements: &BTreeMap<String, String>) -> String {
    let mut keys: Vec<&String> = replacements.keys().collect();
    keys.sort_by_key(|k| std::cmp::Reverse(k.len()));
    let mut out = input.to_string();
    for key in keys {
        if key.is_empty() {
            continue;
        }
        let value = &replacements[key];
        out = out.replace(key, value);
        // Also match a capitalized form of the key (Unicode-safe).
        if let Some(first) = key.chars().next() {
            let mut cap_key = first.to_uppercase().to_string();
            cap_key.push_str(&key[first.len_utf8()..]);
            if cap_key != *key {
                let mut cap_value = String::new();
                for c in value.chars().take(1) {
                    cap_value.extend(c.to_uppercase());
                }
                cap_value.push_str(&value[value.chars().next().map_or(0, char::len_utf8)..]);
                out = out.replace(&cap_key, &cap_value);
            }
        }
    }
    out
}

/// Expand spoken snippet triggers.
pub fn apply_snippets(input: &str, snippets: &BTreeMap<String, String>) -> String {
    let mut out = input.to_string();
    let mut keys: Vec<&String> = snippets.keys().collect();
    keys.sort_by_key(|k| std::cmp::Reverse(k.len()));
    for key in keys {
        if !key.is_empty() {
            out = out.replace(key.as_str(), &snippets[key]);
        }
    }
    out
}

/// Maximum output accepted from a user transcription hook.
pub const MAX_HOOK_OUTPUT: usize = 64 * 1024;

/// Run an optional user-provided transcription hook (stdin -> stdout) with
/// a strict timeout and bounded output. The hook is invoked directly (no shell)
/// and is off by default; failures fall back to the deterministic pipeline.
pub fn run_transcription_hook(
    executable: &std::path::Path,
    input: &str,
    timeout: Duration,
) -> std::result::Result<String, String> {
    let mut child = Command::new(executable)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("hook spawn failed: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(input.as_bytes())
            .map_err(|e| format!("hook stdin failed: {e}"))?;
    }
    let started = Instant::now();
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "hook stdout unavailable".to_string())?;
    let mut output = Vec::new();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                let mut rest = Vec::new();
                stdout.read_to_end(&mut rest).map_err(|e| e.to_string())?;
                output.extend(rest);
                break;
            }
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("hook timed out".into());
            }
            Ok(None) => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(format!("hook wait failed: {e}")),
        }
    }
    if output.len() > MAX_HOOK_OUTPUT {
        return Err("hook output exceeded size limit".into());
    }
    String::from_utf8(output).map_err(|e| format!("hook output is not UTF-8: {e}"))
}

/// Split `text` into chunks of at most `max_chars`, never splitting a
/// grapheme cluster. Invariant: `chunks.concat() == text`.
pub fn chunk_text(text: &str, max_chars: usize) -> Vec<String> {
    if max_chars == 0 || text.is_empty() {
        return if text.is_empty() {
            Vec::new()
        } else {
            vec![text.to_string()]
        };
    }
    let mut chunks = Vec::new();
    let mut current = String::new();
    for grapheme in text.graphemes(true) {
        if current.chars().count() + grapheme.chars().count() > max_chars && !current.is_empty() {
            chunks.push(std::mem::take(&mut current));
        }
        current.push_str(grapheme);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_pipeline() {
        let out = process(
            "um hello world twenty three period",
            &PipelineConfig::default(),
            &ProcessContext::default(),
        );
        assert_eq!(out.text, "Hello world 23. ");
    }

    #[test]
    fn code_mode_disables_commands_and_fillers() {
        let out = process(
            "um colon new line",
            &PipelineConfig::default(),
            &ProcessContext {
                code_mode: true,
                app: None,
            },
        );
        assert!(out.commands.is_empty());
        assert!(out.text.contains(':'));
        assert!(out.text.to_lowercase().contains("um")); // filler removal disabled in code mode
    }

    #[test]
    fn dictionary_and_snippets() {
        let mut config = PipelineConfig::default();
        config.replacements.insert("squawk".into(), "Squawk".into());
        config
            .snippets
            .insert("my address".into(), "123 Example St".into());
        let out = process(
            "open squawk at my address",
            &config,
            &ProcessContext::default(),
        );
        assert!(out.text.contains("Squawk"));
        assert!(out.text.contains("123 Example St"));
    }

    #[test]
    fn commands_extracted() {
        let out = process(
            "delete that",
            &PipelineConfig::default(),
            &ProcessContext::default(),
        );
        assert_eq!(out.commands, vec![VoiceCommand::DeleteThat]);
        assert_eq!(out.text, "");
    }

    #[cfg(unix)]
    #[test]
    fn transcription_hook_runs_and_is_bounded() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("hook.sh");
        std::fs::write(&script, "#!/bin/sh\nprintf 'hook:'\ncat\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let out = run_transcription_hook(&script, "hello", Duration::from_secs(2)).unwrap();
        assert_eq!(out, "hook:hello");
    }

    #[cfg(unix)]
    #[test]
    fn transcription_hook_timeout_is_enforced() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("slow.sh");
        std::fs::write(&script, "#!/bin/sh\nsleep 5\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(run_transcription_hook(&script, "hello", Duration::from_millis(100)).is_err());
    }

    #[test]
    fn chunker_preserves_unicode() {
        let s = "👨‍👩‍👧‍👦áb你好";
        for max in 1..20 {
            let chunks = chunk_text(s, max);
            assert_eq!(chunks.concat(), s);
            // A single grapheme cluster is never split, so it may exceed small `max`.
            assert!(max < 7 || chunks.iter().all(|c| c.chars().count() <= max));
        }
    }
}
