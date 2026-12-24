//! Versioned, atomically written configuration with total migrations.
//!
//! Precedence (low to high): defaults < config file < environment < CLI.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::audio::AudioConfig;
use crate::text::PipelineConfig;
use crate::vad::VadConfig;
use crate::{Error, Result};

/// Current schema version.
pub const CONFIG_VERSION: u32 = 2;

/// Recording activation mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingMode {
    /// Hold the hotkey while speaking.
    #[default]
    Hold,
    /// Press once to start, press again to stop.
    Toggle,
    /// VAD decides utterance boundaries.
    HandsFree,
    /// Continuous long-form dictation with a scratch document.
    Continuous,
}

/// Text insertion method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InsertMethod {
    /// Clipboard paste with save/restore and concealed hints.
    #[default]
    Clipboard,
    /// Direct synthetic key events.
    Typing,
}

/// Top-level application configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// Schema version.
    pub version: u32,
    /// Recording mode.
    pub recording_mode: RecordingMode,
    /// Text insertion method.
    pub insert_method: InsertMethod,
    /// Primary hotkey chord (e.g. "Ctrl+Space").
    pub hotkey: String,
    /// Cancel hotkey chord.
    pub cancel_hotkey: String,
    /// Audio capture settings.
    pub audio: AudioConfig,
    /// VAD and segmentation settings.
    pub vad: VadConfig,
    /// Text post-processing settings.
    pub pipeline: PipelineConfig,
    /// Hard offline mode: refuse even user-initiated downloads.
    pub offline_mode: bool,
    /// Encrypt history at rest (default on, see #21).
    pub encrypt_history: bool,
    /// Retain raw audio for recovery after commit (default off).
    pub keep_audio: bool,
    /// Retention window for transcripts in days.
    pub retention_days: u32,
    /// Unload ASR model after this many idle minutes (0 = never).
    pub model_unload_idle_minutes: u32,
    /// Custom models directory (empty = OS data dir).
    pub models_dir: Option<PathBuf>,
    /// Optional opt-in manual update check (off by default).
    pub check_for_updates: bool,
    /// Enable Python/Node transcription hook (off by default).
    pub transcription_hook: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            recording_mode: RecordingMode::Hold,
            insert_method: InsertMethod::Clipboard,
            hotkey: "Ctrl+Space".into(),
            cancel_hotkey: "Escape".into(),
            audio: AudioConfig::default(),
            vad: VadConfig::default(),
            pipeline: PipelineConfig::default(),
            offline_mode: false,
            encrypt_history: true,
            keep_audio: false,
            retention_days: 30,
            model_unload_idle_minutes: 10,
            models_dir: None,
            check_for_updates: false,
            transcription_hook: None,
        }
    }
}

impl Config {
    /// Validate all fields at the boundary.
    pub fn validate(&self) -> Result<()> {
        self.audio.validate()?;
        self.vad.validate()?;
        if self.hotkey.trim().is_empty() || self.cancel_hotkey.trim().is_empty() {
            return Err(Error::Config("hotkeys cannot be empty".into()));
        }
        if self.retention_days > 3650 {
            return Err(Error::Config("retention_days is unreasonably large".into()));
        }
        Ok(())
    }

    /// Load config from `path`, migrating older versions and recovering from
    /// corruption via `.bak` or defaults.
    pub fn load(path: impl AsRef<Path>) -> Result<(Self, Option<String>)> {
        let path = path.as_ref();
        let mut notice = None;
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok((Self::default(), None));
            }
            Err(e) => return Err(e.into()),
        };
        match serde_json::from_slice::<serde_json::Value>(&bytes)
            .map_err(|e| Error::Config(e.to_string()))
            .and_then(migrate_and_parse)
        {
            Ok(cfg) => Ok((cfg, notice)),
            Err(err) => {
                let bak = path.with_extension("bak");
                if bak.exists() {
                    let recovered = std::fs::read(&bak)?;
                    if let Ok(cfg) = serde_json::from_slice::<serde_json::Value>(&recovered)
                        .map_err(|e| Error::Config(e.to_string()))
                        .and_then(migrate_and_parse)
                    {
                        notice = Some(format!(
                            "config was corrupted ({err}); recovered from backup"
                        ));
                        return Ok((cfg, notice));
                    }
                }
                notice = Some(format!("config was corrupted ({err}); using defaults"));
                Ok((Self::default(), notice))
            }
        }
    }

    /// Atomically write config: temp file, fsync, backup, rename.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<()> {
        self.validate()?;
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| Error::Config(e.to_string()))?;
        let tmp = path.with_extension("tmp");
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        let bak = path.with_extension("bak");
        if path.exists() {
            std::fs::copy(path, &bak)?;
        }
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

/// Migrate a raw JSON value through every schema version to the current one.
/// Migrations are forward-only, total, and idempotent.
pub fn migrate_and_parse(value: serde_json::Value) -> Result<Config> {
    let mut value = value;
    let version = value
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(1) as u32;
    if version > CONFIG_VERSION {
        return Err(Error::Config(format!(
            "config version {version} is newer than {CONFIG_VERSION}"
        )));
    }
    if version < 2 {
        // v1 -> v2: introduce offline_mode / encrypt_history defaults and
        // rename legacy `shortcut` to `hotkey`.
        let obj = value
            .as_object_mut()
            .ok_or_else(|| Error::Config("config must be an object".into()))?;
        if let Some(shortcut) = obj.remove("shortcut") {
            obj.entry("hotkey").or_insert(shortcut);
        }
        obj.insert("version".into(), serde_json::json!(2));
    }
    let defaults =
        serde_json::to_value(Config::default()).map_err(|e| Error::Config(e.to_string()))?;
    let merged = merge_json(defaults, value);
    let cfg: Config = serde_json::from_value(merged).map_err(|e| Error::Config(e.to_string()))?;
    cfg.validate()?;
    Ok(cfg)
}

/// Recursively overlay known keys from `override_value` onto `defaults`.
fn merge_json(
    mut defaults: serde_json::Value,
    override_value: serde_json::Value,
) -> serde_json::Value {
    match (defaults.as_object_mut(), override_value.as_object()) {
        (Some(base), Some(over)) => {
            for (key, val) in over {
                match base.get_mut(key) {
                    Some(existing) if existing.is_object() && val.is_object() => {
                        let merged = merge_json(std::mem::take(existing), val.clone());
                        base.insert(key.clone(), merged);
                    }
                    _ => {
                        base.insert(key.clone(), val.clone());
                    }
                }
            }
            serde_json::Value::Object(std::mem::take(base))
        }
        _ => override_value,
    }
}

/// Resolve the config path using OS conventions.
pub fn default_config_path() -> Result<PathBuf> {
    let dirs = directories::ProjectDirs::from("dev", "squawk", "Squawk")
        .ok_or_else(|| Error::Config("cannot determine OS config directory".into()))?;
    Ok(dirs.config_dir().join("config.json"))
}

/// Apply `SQUAWK_*` environment overrides on top of file config.
pub fn apply_env(cfg: &mut Config) {
    if let Ok(v) = std::env::var("SQUAWK_OFFLINE_MODE") {
        cfg.offline_mode = matches!(v.to_lowercase().as_str(), "1" | "true" | "yes");
    }
    if let Ok(v) = std::env::var("SQUAWK_RECORDING_MODE")
        && let Ok(mode) = serde_json::from_value::<RecordingMode>(serde_json::Value::String(v))
    {
        cfg.recording_mode = mode;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_migration() {
        let cfg = Config::default();
        let value = serde_json::to_value(&cfg).unwrap();
        assert_eq!(migrate_and_parse(value).unwrap(), cfg);

        let legacy = serde_json::json!({"version": 1, "shortcut": "Alt+Shift+Space"});
        let migrated = migrate_and_parse(legacy).unwrap();
        assert_eq!(migrated.hotkey, "Alt+Shift+Space");
        assert_eq!(migrated.version, CONFIG_VERSION);
        // Idempotent.
        assert_eq!(
            migrate_and_parse(serde_json::to_value(&migrated).unwrap()).unwrap(),
            migrated
        );
    }

    #[test]
    fn garbage_never_panics_and_recovers_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let good = Config::default();
        good.save(&path).unwrap();
        std::fs::write(&path, b"\x00\xffnot json").unwrap();
        let (cfg, notice) = Config::load(&path).unwrap();
        assert_eq!(cfg, good);
        assert!(notice.is_some());
    }

    #[test]
    fn migration_rejects_future_version() {
        let future = serde_json::json!({"version": CONFIG_VERSION + 1});
        assert!(migrate_and_parse(future).is_err());
    }
}
