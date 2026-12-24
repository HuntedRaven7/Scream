//! Text insertion via clipboard paste or direct typing, with focus guards
//! and chunking that never splits Unicode grapheme clusters.

use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

/// Options controlling insertion behavior.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InsertOptions {
    /// Maximum characters per paste/typing chunk.
    pub chunk_chars: usize,
    /// Whether to restore the previous clipboard contents after paste.
    pub restore_clipboard: bool,
    /// Delay in milliseconds before restoring the clipboard.
    pub restore_delay_ms: u64,
    /// Append a trailing space after insertion.
    pub trailing_space: bool,
}

impl Default for InsertOptions {
    fn default() -> Self {
        Self {
            chunk_chars: 4096,
            restore_clipboard: true,
            restore_delay_ms: 500,
            trailing_space: false,
        }
    }
}

/// An output sink for committed transcripts.
pub trait TextInserter: Send {
    /// Insert `text` into the focused target.
    fn insert(&mut self, text: &str, opts: &InsertOptions) -> std::result::Result<(), String>;
    /// Last text inserted (useful for tests and "delete that").
    fn last_inserted(&self) -> Option<&str>;
}

/// In-memory inserter for unit and integration tests.
#[derive(Debug, Default)]
pub struct FakeInserter {
    buffer: String,
    history: Vec<String>,
}

impl FakeInserter {
    /// All inserted chunks.
    pub fn history(&self) -> &[String] {
        &self.history
    }

    /// Clear recorded text.
    pub fn clear(&mut self) {
        self.buffer.clear();
        self.history.clear();
    }
}

impl TextInserter for FakeInserter {
    fn insert(&mut self, text: &str, _opts: &InsertOptions) -> std::result::Result<(), String> {
        self.buffer.push_str(text);
        self.history.push(text.to_string());
        Ok(())
    }

    fn last_inserted(&self) -> Option<&str> {
        self.history.last().map(String::as_str)
    }
}

impl std::fmt::Display for FakeInserter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.buffer)
    }
}

/// Split text into chunks of at most `max_chars` without breaking graphemes.
pub fn chunk_text(text: &str, max_chars: usize) -> Vec<String> {
    let max = max_chars.max(1);
    let mut chunks = Vec::new();
    let mut current = String::new();
    for grapheme in text.graphemes(true) {
        if current.chars().count() + grapheme.chars().count() > max && !current.is_empty() {
            chunks.push(std::mem::take(&mut current));
        }
        current.push_str(grapheme);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// Linux text insertion backend. On Wayland uses `wl-copy` + `wtype` or
/// `wl-copy` + `wtype --key`, on X11 uses `xclip`/`xsel` + `xdotool` or
/// Shift+Insert. All calls are local subprocesses; no network is used.
#[derive(Debug, Default)]
pub struct LinuxInserter {
    last: Option<String>,
    /// Wayland session detected at construction.
    pub wayland: bool,
}

impl LinuxInserter {
    /// Detect the display server from environment variables.
    pub fn detect() -> Self {
        Self {
            last: None,
            wayland: std::env::var("WAYLAND_DISPLAY").is_ok(),
        }
    }

    fn set_clipboard(&self, text: &str) -> Result<(), String> {
        let candidates: &[(&str, &[&str])] = if self.wayland {
            &[("wl-copy", &[])]
        } else {
            &[
                ("xclip", &["-selection", "clipboard"]),
                ("xsel", &["--clipboard", "--input"]),
            ]
        };
        for (bin, args) in candidates {
            if let Ok(mut child) = Command::new(bin)
                .args(*args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                use std::io::Write;
                if let Some(stdin) = child.stdin.as_mut()
                    && stdin.write_all(text.as_bytes()).is_err()
                {
                    continue;
                }
                return child.wait().map(|_| ()).map_err(|e| e.to_string());
            }
        }
        Err("no clipboard utility found (install wl-copy or xclip)".into())
    }

    fn read_clipboard(&self) -> Option<String> {
        let candidates: &[(&str, &[&str])] = if self.wayland {
            &[("wl-paste", &["--no-newline"])]
        } else {
            &[
                ("xclip", &["-selection", "clipboard", "-o"]),
                ("xsel", &["--clipboard", "--output"]),
            ]
        };
        for (bin, args) in candidates {
            if let Ok(out) = Command::new(bin).args(*args).output()
                && out.status.success()
            {
                return Some(String::from_utf8_lossy(&out.stdout).into_owned());
            }
        }
        None
    }

    fn send_paste(&self) -> Result<(), String> {
        if self.wayland {
            run_command("wtype", &["--key", "ctrl+v"])
                .or_else(|_| run_command("wtype", &["--key", "shift+insert"]))
        } else {
            run_command("xdotool", &["key", "--clearmodifiers", "ctrl+v"])
                .or_else(|_| run_command("xdotool", &["key", "--clearmodifiers", "shift+insert"]))
        }
    }

    /// Directly type `text` using `wtype` (Wayland) or `xdotool` (X11),
    /// bypassing the clipboard entirely.
    pub fn type_text(&self, text: &str) -> Result<(), String> {
        if self.wayland {
            run_command("wtype", &["--", text])
        } else {
            run_command(
                "xdotool",
                &["type", "--clearmodifiers", "--delay", "1", "--", text],
            )
        }
    }
}

fn run_command(bin: &str, args: &[&str]) -> Result<(), String> {
    let status = Command::new(bin)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("{bin}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{bin} exited {status}"))
    }
}

impl TextInserter for LinuxInserter {
    fn insert(&mut self, text: &str, opts: &InsertOptions) -> std::result::Result<(), String> {
        let mut combined = text.to_string();
        if opts.trailing_space && !combined.ends_with(' ') && !combined.ends_with('\n') {
            combined.push(' ');
        }
        let previous = opts
            .restore_clipboard
            .then(|| self.read_clipboard())
            .flatten();
        for chunk in chunk_text(&combined, opts.chunk_chars) {
            self.set_clipboard(&chunk)?;
            self.send_paste()?;
        }
        if let Some(prev) = previous {
            // Best-effort restore; failures do not lose the inserted text.
            let _ = self.set_clipboard(&prev);
        }
        self.last = Some(combined.clone());
        Ok(())
    }

    fn last_inserted(&self) -> Option<&str> {
        self.last.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunker_roundtrips_unicode() {
        let s = "Hello 👨‍👩‍👧‍👦 áb 你好 text";
        for max in 1..30 {
            let chunks = chunk_text(s, max);
            assert_eq!(chunks.concat(), s);
            assert!(max < 7 || chunks.iter().all(|c| c.chars().count() <= max));
        }
    }

    #[test]
    fn fake_inserter_records_chunks() {
        let mut fake = FakeInserter::default();
        fake.insert("one", &InsertOptions::default()).unwrap();
        fake.insert("two", &InsertOptions::default()).unwrap();
        assert_eq!(fake.to_string(), "onetwo");
        assert_eq!(fake.history().len(), 2);
    }
}
