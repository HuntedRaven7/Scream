//! Local history, dictionary, snippets and per-app profiles.
//!
//! Encryption at rest is **on by default** with a 256-bit key held in the OS
//! keychain (or a `0600` local key file on headless Linux). Store-layer
//! encryption uses ChaCha20-Poly1305 with a fresh random nonce per row.
//!
//! Search behavior: with encryption enabled, transcripts are decrypted in
//! memory for search so the FTS5 index never leaks plaintext to disk. With
//! encryption explicitly disabled, an FTS5 virtual table is maintained for
//! fast full-text search. See `docs/adr/0003-history-encryption.md`.

use std::path::Path;

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use rand::RngCore;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroize;

use crate::{Error, Result};

/// 256-bit key for store-layer encryption.
#[derive(Clone)]
pub struct Key([u8; 32]);

impl Key {
    /// Generate a new random key.
    pub fn generate() -> Self {
        let mut bytes = [0_u8; 32];
        rand::rng().fill_bytes(&mut bytes);
        Self(bytes)
    }

    /// Construct from 32 raw bytes (e.g. loaded from the OS keychain).
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Derive a deterministic key from a local secret string (for tests and
    /// explicit passphrase opt-in; production uses [`Key::generate`]).
    pub fn from_secret(secret: &str) -> Self {
        Self(Sha256::digest(secret.as_bytes()).into())
    }

    /// Raw key bytes.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key([redacted])")
    }
}

/// A stored transcript entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptEntry {
    /// Row ID.
    pub id: i64,
    /// Session ID.
    pub session_id: i64,
    /// Creation time in Unix milliseconds.
    pub created_ms: u64,
    /// Transcript text.
    pub text: String,
    /// Source application, if known.
    pub app: Option<String>,
    /// True when a segment was silently dropped by a hallucination guard.
    pub flagged: bool,
}

/// A dictionary replacement rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DictionaryEntry {
    /// Spoken phrase.
    pub from: String,
    /// Replacement text.
    pub to: String,
}

/// Per-application dictation overrides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppProfile {
    /// Focused application name.
    pub app: String,
    /// Use IDE/terminal-oriented code mode for this app.
    pub code_mode: bool,
    /// Preferred insertion method (`clipboard` or `typing`).
    pub insert_method: String,
}

impl AppProfile {
    /// Convert to a [`crate::text::ProcessContext`].
    pub fn context(&self) -> crate::text::ProcessContext {
        crate::text::ProcessContext {
            app: Some(self.app.clone()),
            code_mode: self.code_mode,
        }
    }
}

/// A spoken snippet trigger and expansion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snippet {
    /// Spoken trigger.
    pub trigger: String,
    /// Expanded text.
    pub expansion: String,
}

/// SQLite-backed local history store.
pub struct HistoryStore {
    conn: Connection,
    key: Option<Key>,
}

impl HistoryStore {
    /// Open (or create) the store at `path`, encrypted when `key` is `Some`.
    pub fn open(path: impl AsRef<Path>, key: Option<Key>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path).map_err(|e| Error::Storage(e.to_string()))?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")
            .map_err(|e| Error::Storage(e.to_string()))?;
        let store = Self { conn, key };
        store.init_schema()?;
        Ok(store)
    }

    fn init_schema(&self) -> Result<()> {
        let transcripts = if self.key.is_some() {
            "CREATE TABLE IF NOT EXISTS transcripts (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id INTEGER NOT NULL,
                created_ms INTEGER NOT NULL,
                payload BLOB NOT NULL
            );"
        } else {
            "CREATE TABLE IF NOT EXISTS transcripts (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id INTEGER NOT NULL,
                created_ms INTEGER NOT NULL,
                text TEXT NOT NULL,
                app TEXT,
                flagged INTEGER NOT NULL DEFAULT 0
            );
            CREATE VIRTUAL TABLE IF NOT EXISTS transcripts_fts USING fts5(text, content='transcripts', content_rowid='id');
            CREATE TRIGGER IF NOT EXISTS transcripts_ai AFTER INSERT ON transcripts BEGIN
                INSERT INTO transcripts_fts(rowid, text) VALUES (new.id, new.text);
            END;
            CREATE TRIGGER IF NOT EXISTS transcripts_ad AFTER DELETE ON transcripts BEGIN
                INSERT INTO transcripts_fts(transcripts_fts, rowid, text) VALUES('delete', old.id, old.text);
            END;"
        };
        self.conn
            .execute_batch(&format!(
                "CREATE TABLE IF NOT EXISTS sessions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                started_ms INTEGER NOT NULL,
                ended_ms INTEGER
            );
            {transcripts}
            CREATE TABLE IF NOT EXISTS dictionary (
                phrase TEXT PRIMARY KEY,
                replacement TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS snippets (
                trigger TEXT PRIMARY KEY,
                expansion TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS app_profiles (
                app TEXT PRIMARY KEY,
                code_mode INTEGER NOT NULL DEFAULT 0,
                insert_method TEXT NOT NULL DEFAULT 'clipboard'
            );"
            ))
            .map_err(|e| Error::Storage(e.to_string()))?;
        Ok(())
    }

    /// Whether encryption is active for this store.
    pub fn is_encrypted(&self) -> bool {
        self.key.is_some()
    }

    fn seal(&self, entry: &TranscriptEntry) -> Result<Vec<u8>> {
        let key = self
            .key
            .as_ref()
            .ok_or_else(|| Error::Storage("store is not encrypted".into()))?;
        let json = serde_json::to_vec(entry).map_err(|e| Error::Storage(e.to_string()))?;
        let cipher = ChaCha20Poly1305::new_from_slice(key.as_bytes())
            .map_err(|e| Error::Storage(e.to_string()))?;
        let mut nonce_bytes = [0_u8; 12];
        rand::rng().fill_bytes(&mut nonce_bytes);
        let ciphertext = cipher
            .encrypt(Nonce::from_slice(&nonce_bytes), json.as_slice())
            .map_err(|e| Error::Storage(format!("encrypt: {e}")))?;
        let mut out = Vec::with_capacity(12 + ciphertext.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    fn open_sealed(&self, payload: &[u8]) -> Result<TranscriptEntry> {
        let key = self
            .key
            .as_ref()
            .ok_or_else(|| Error::Storage("store is not encrypted".into()))?;
        if payload.len() < 28 {
            return Err(Error::Storage("truncated encrypted record".into()));
        }
        let cipher = ChaCha20Poly1305::new_from_slice(key.as_bytes())
            .map_err(|e| Error::Storage(e.to_string()))?;
        let plaintext = cipher
            .decrypt(Nonce::from_slice(&payload[..12]), &payload[12..])
            .map_err(|_| Error::Storage("wrong key or corrupted record".into()))?;
        serde_json::from_slice(&plaintext).map_err(|e| Error::Storage(e.to_string()))
    }

    /// Create a session row and return its ID.
    pub fn start_session(&self, now_ms: u64) -> Result<i64> {
        self.conn
            .execute(
                "INSERT INTO sessions (started_ms) VALUES (?1)",
                params![now_ms as i64],
            )
            .map_err(|e| Error::Storage(e.to_string()))?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Store a transcript entry; returns its row ID.
    pub fn insert(&self, entry: &TranscriptEntry) -> Result<i64> {
        if self.key.is_some() {
            let mut sealed = entry.clone();
            sealed.id = 0;
            let payload = self.seal(&sealed)?;
            self.conn
                .execute(
                    "INSERT INTO transcripts (session_id, created_ms, payload) VALUES (?1, ?2, ?3)",
                    params![entry.session_id, entry.created_ms as i64, payload],
                )
                .map_err(|e| Error::Storage(e.to_string()))?;
        } else {
            self.conn.execute(
                "INSERT INTO transcripts (session_id, created_ms, text, app, flagged) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![entry.session_id, entry.created_ms as i64, entry.text, entry.app, i64::from(entry.flagged)],
            ).map_err(|e| Error::Storage(e.to_string()))?;
        }
        Ok(self.conn.last_insert_rowid())
    }

    /// Search transcripts case-insensitively (decrypted in memory when encrypted).
    pub fn search(&self, query: &str) -> Result<Vec<TranscriptEntry>> {
        let mut rows = Vec::new();
        if self.key.is_some() {
            let mut stmt = self
                .conn
                .prepare("SELECT payload FROM transcripts ORDER BY id DESC")
                .map_err(|e| Error::Storage(e.to_string()))?;
            let iter = stmt
                .query_map([], |row| row.get::<_, Vec<u8>>(0))
                .map_err(|e| Error::Storage(e.to_string()))?;
            for payload in iter {
                let entry =
                    self.open_sealed(&payload.map_err(|e| Error::Storage(e.to_string()))?)?;
                if entry.text.to_lowercase().contains(&query.to_lowercase()) {
                    rows.push(entry);
                }
            }
        } else if query.trim().is_empty() {
            let mut stmt = self.conn.prepare(
                "SELECT id, session_id, created_ms, text, app, flagged FROM transcripts ORDER BY id DESC",
            ).map_err(|e| Error::Storage(e.to_string()))?;
            let iter = stmt
                .query_map([], row_to_entry)
                .map_err(|e| Error::Storage(e.to_string()))?;
            for row in iter {
                rows.push(row.map_err(|e| Error::Storage(e.to_string()))?);
            }
        } else {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT t.id, t.session_id, t.created_ms, t.text, t.app, t.flagged
                 FROM transcripts t JOIN transcripts_fts f ON f.rowid = t.id
                 WHERE transcripts_fts MATCH ?1 ORDER BY t.id DESC",
                )
                .map_err(|e| Error::Storage(e.to_string()))?;
            let pattern = format!("\"{}\"*", query.replace('"', ""));
            let iter = stmt
                .query_map(params![pattern], row_to_entry)
                .map_err(|e| Error::Storage(e.to_string()))?;
            for row in iter {
                rows.push(row.map_err(|e| Error::Storage(e.to_string()))?);
            }
        }
        Ok(rows)
    }

    /// Delete all transcripts and VACUUM the database so deleted data is not
    /// left in free pages.
    pub fn delete_all(&self) -> Result<()> {
        self.conn
            .execute_batch("DELETE FROM transcripts; DELETE FROM sessions; VACUUM;")
            .map_err(|e| Error::Storage(e.to_string()))?;
        Ok(())
    }

    /// Purge transcripts older than `retention_days`.
    pub fn purge_older_than(&self, now_ms: u64, retention_days: u32) -> Result<usize> {
        let cutoff = now_ms.saturating_sub(u64::from(retention_days) * 86_400_000);
        let removed = self
            .conn
            .execute(
                "DELETE FROM transcripts WHERE created_ms < ?1",
                params![cutoff as i64],
            )
            .map_err(|e| Error::Storage(e.to_string()))?;
        if removed > 0 {
            self.conn
                .execute_batch("VACUUM;")
                .map_err(|e| Error::Storage(e.to_string()))?;
        }
        Ok(removed)
    }

    /// Upsert a dictionary replacement.
    pub fn set_dictionary(&self, entry: &DictionaryEntry) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO dictionary (phrase, replacement) VALUES (?1, ?2)
             ON CONFLICT(phrase) DO UPDATE SET replacement = excluded.replacement",
                params![entry.from, entry.to],
            )
            .map_err(|e| Error::Storage(e.to_string()))?;
        Ok(())
    }

    /// Return all dictionary entries.
    pub fn dictionary(&self) -> Result<Vec<DictionaryEntry>> {
        let mut stmt = self
            .conn
            .prepare("SELECT phrase, replacement FROM dictionary ORDER BY phrase")
            .map_err(|e| Error::Storage(e.to_string()))?;
        let iter = stmt
            .query_map([], |row| {
                Ok(DictionaryEntry {
                    from: row.get(0)?,
                    to: row.get(1)?,
                })
            })
            .map_err(|e| Error::Storage(e.to_string()))?;
        iter.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| Error::Storage(e.to_string()))
    }

    /// Delete a dictionary replacement.
    pub fn delete_dictionary(&self, phrase: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM dictionary WHERE phrase = ?1", params![phrase])
            .map_err(|e| Error::Storage(e.to_string()))?;
        Ok(())
    }

    /// Upsert a snippet.
    pub fn set_snippet(&self, snippet: &Snippet) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO snippets (trigger, expansion) VALUES (?1, ?2)
             ON CONFLICT(trigger) DO UPDATE SET expansion = excluded.expansion",
                params![snippet.trigger, snippet.expansion],
            )
            .map_err(|e| Error::Storage(e.to_string()))?;
        Ok(())
    }

    /// Return all snippets.
    pub fn snippets(&self) -> Result<Vec<Snippet>> {
        let mut stmt = self
            .conn
            .prepare("SELECT trigger, expansion FROM snippets ORDER BY trigger")
            .map_err(|e| Error::Storage(e.to_string()))?;
        let iter = stmt
            .query_map([], |row| {
                Ok(Snippet {
                    trigger: row.get(0)?,
                    expansion: row.get(1)?,
                })
            })
            .map_err(|e| Error::Storage(e.to_string()))?;
        iter.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| Error::Storage(e.to_string()))
    }

    /// Delete a snippet.
    pub fn delete_snippet(&self, trigger: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM snippets WHERE trigger = ?1", params![trigger])
            .map_err(|e| Error::Storage(e.to_string()))?;
        Ok(())
    }

    /// Upsert a per-app dictation profile.
    pub fn set_profile(&self, profile: &AppProfile) -> Result<()> {
        self.conn.execute(
            "INSERT INTO app_profiles (app, code_mode, insert_method) VALUES (?1, ?2, ?3)
             ON CONFLICT(app) DO UPDATE SET code_mode = excluded.code_mode, insert_method = excluded.insert_method",
            params![profile.app, i64::from(profile.code_mode), profile.insert_method],
        ).map_err(|e| Error::Storage(e.to_string()))?;
        Ok(())
    }

    /// Look up a per-app dictation profile.
    pub fn profile(&self, app: &str) -> Result<Option<AppProfile>> {
        let mut stmt = self
            .conn
            .prepare("SELECT app, code_mode, insert_method FROM app_profiles WHERE app = ?1")
            .map_err(|e| Error::Storage(e.to_string()))?;
        stmt.query_row(params![app], |row| {
            Ok(AppProfile {
                app: row.get(0)?,
                code_mode: row.get::<_, i64>(1)? != 0,
                insert_method: row.get(2)?,
            })
        })
        .optional()
        .map_err(|e| Error::Storage(e.to_string()))
    }

    /// Export all transcripts as JSON (explicit user action).
    pub fn export_json(&self) -> Result<String> {
        serde_json::to_string_pretty(&self.search("")?).map_err(|e| Error::Storage(e.to_string()))
    }
}

fn row_to_entry(row: &rusqlite::Row<'_>) -> std::result::Result<TranscriptEntry, rusqlite::Error> {
    Ok(TranscriptEntry {
        id: row.get(0)?,
        session_id: row.get(1)?,
        created_ms: row.get::<_, i64>(2)? as u64,
        text: row.get(3)?,
        app: row.get(4)?,
        flagged: row.get::<_, i64>(5)? != 0,
    })
}

/// Load or create the local encryption key with a `0600` file fallback for
/// headless Linux systems without an OS secret service.
pub fn load_or_create_key(path: impl AsRef<Path>) -> Result<Key> {
    let path = path.as_ref();
    if path.exists() {
        let bytes = std::fs::read(path)?;
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| Error::Storage("invalid history key length".into()))?;
        return Ok(Key::from_bytes(arr));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let key = Key::generate();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        use std::io::Write;
        file.write_all(key.as_bytes())?;
        file.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, key.as_bytes())?;
    }
    Ok(key)
}

/// Look up a stored value (used by keychain-backed key storage tests).
pub fn key_from_hex(s: &str) -> Result<Key> {
    let bytes = hex::decode(s).map_err(|e| Error::Storage(e.to_string()))?;
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| Error::Storage("invalid key hex".into()))?;
    Ok(Key::from_bytes(arr))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(text: &str) -> TranscriptEntry {
        TranscriptEntry {
            id: 0,
            session_id: 1,
            created_ms: 1000,
            text: text.into(),
            app: None,
            flagged: false,
        }
    }

    #[test]
    fn encrypted_store_roundtrip_wrong_key_and_search() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.db");
        let key = Key::from_secret("right");
        let store = HistoryStore::open(&path, Some(key.clone())).unwrap();
        assert!(store.is_encrypted());
        store.insert(&entry("Hello Squawk dictation")).unwrap();
        store.insert(&entry("Another note about Rust")).unwrap();
        assert_eq!(store.search("squawk").unwrap().len(), 1);
        assert_eq!(store.search("").unwrap().len(), 2);
        drop(store);
        let bad = HistoryStore::open(&path, Some(Key::from_secret("wrong"))).unwrap();
        assert!(bad.search("").is_err());
    }

    #[test]
    fn plaintext_store_fts_and_dictionary() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.db");
        let store = HistoryStore::open(&path, None).unwrap();
        store.insert(&entry("local first voice dictation")).unwrap();
        assert_eq!(store.search("voice").unwrap().len(), 1);
        store
            .set_dictionary(&DictionaryEntry {
                from: "squawk".into(),
                to: "Squawk".into(),
            })
            .unwrap();
        assert_eq!(store.dictionary().unwrap().len(), 1);
        store
            .set_snippet(&Snippet {
                trigger: "addr".into(),
                expansion: "123 Main".into(),
            })
            .unwrap();
        assert_eq!(store.snippets().unwrap().len(), 1);
        store.delete_all().unwrap();
        assert!(store.search("").unwrap().is_empty());
    }
}
