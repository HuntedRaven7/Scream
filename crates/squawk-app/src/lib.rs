//! # Squawk desktop shell (Tauri 2)
//!
//! Thin IPC layer over `squawk-core`, `squawk-models` and `squawk-platform`.
//! All security-sensitive operations are delegated to the core crates; no
//! plugin with broad filesystem, shell or network scope is enabled.

#![warn(missing_docs)]

use std::path::PathBuf;
use std::sync::Mutex;

use squawk_core::config::{self, Config};
use squawk_core::history::{HistoryStore, TranscriptEntry, load_or_create_key};
use squawk_core::text::{PipelineConfig, ProcessContext, process};
use squawk_models::catalog::{Catalog, ModelRole};
use squawk_models::store::{
    InstalledModel, ModelDefaults, ModelStore, default_models_dir, load_defaults, save_defaults,
};
use tauri::{Emitter, State};

/// The bundled, hash-pinned model catalog.
const BUNDLED_CATALOG: &str = include_str!("../../../models/catalog.toml");

/// Shared application state.
pub struct AppState {
    /// Path to the user's config file.
    pub config_path: PathBuf,
    /// Path to the local history database.
    pub history_path: PathBuf,
    /// Path to the local history encryption key.
    pub key_path: PathBuf,
    /// Default model role assignments file.
    pub defaults_path: PathBuf,
    /// Mutable configuration.
    pub config: Mutex<Config>,
}

impl AppState {
    /// Initialize state in OS config/data directories.
    pub fn new() -> Result<Self, String> {
        let cfg_path = config::default_config_path().map_err(|e| e.to_string())?;
        let (cfg, _) = Config::load(&cfg_path).map_err(|e| e.to_string())?;
        let data_dir = default_models_dir()
            .map_err(|e| e.to_string())?
            .parent()
            .map_or_else(|| PathBuf::from("."), std::path::Path::to_path_buf);
        Ok(Self {
            config_path: cfg_path,
            history_path: data_dir.join("history.db"),
            key_path: data_dir.join("history.key"),
            defaults_path: data_dir.join("model-defaults.json"),
            config: Mutex::new(cfg),
        })
    }

    fn history(&self, cfg: &Config) -> Result<HistoryStore, String> {
        let key = cfg
            .encrypt_history
            .then(|| load_or_create_key(&self.key_path))
            .transpose()
            .map_err(|e| e.to_string())?;
        HistoryStore::open(&self.history_path, key).map_err(|e| e.to_string())
    }

    fn catalog(&self, cfg: &Config) -> Result<Catalog, String> {
        if let Some(dir) = &cfg.models_dir {
            let path = dir.join("catalog.toml");
            if path.exists() {
                return Catalog::from_file(path).map_err(|e| e.to_string());
            }
        }
        Catalog::from_toml(BUNDLED_CATALOG).map_err(|e| e.to_string())
    }

    fn model_store(&self, cfg: &Config) -> Result<ModelStore, String> {
        let dir = cfg
            .models_dir
            .clone()
            .unwrap_or_else(default_models_dir_checked);
        ModelStore::open(dir).map_err(|e| e.to_string())
    }
}

fn default_models_dir_checked() -> PathBuf {
    default_models_dir().unwrap_or_else(|_| PathBuf::from("models"))
}

/// Return the bundled model catalog.
#[tauri::command]
fn get_catalog(state: State<'_, AppState>) -> Result<Catalog, String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    state.catalog(&cfg)
}

/// Return the current configuration.
#[tauri::command]
fn get_config(state: State<'_, AppState>) -> Result<Config, String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    Ok(cfg.clone())
}

/// Save a validated configuration atomically.
#[tauri::command]
fn save_config(config: Config, state: State<'_, AppState>) -> Result<(), String> {
    config.save(&state.config_path).map_err(|e| e.to_string())?;
    let mut current = state.config.lock().map_err(|e| e.to_string())?;
    *current = config;
    Ok(())
}

/// List verified installed models.
#[tauri::command]
fn list_installed_models(state: State<'_, AppState>) -> Result<Vec<InstalledModel>, String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    let catalog = state.catalog(&cfg)?;
    state
        .model_store(&cfg)?
        .installed(&catalog)
        .map_err(|e| e.to_string())
}

/// Import a local model file for air-gapped machines.
#[tauri::command]
fn import_model(
    path: String,
    sha256: Option<String>,
    state: State<'_, AppState>,
) -> Result<InstalledModel, String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    state
        .model_store(&cfg)?
        .import(path, sha256.as_deref())
        .map_err(|e| e.to_string())
}

/// Download a catalog model with resumable, hash-verified transfer.
/// Progress events are emitted on `model-download-progress` (throttled to <= 10/s).
#[tauri::command]
fn download_model(
    id: String,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    let catalog = state.catalog(&cfg)?;
    let entry = catalog
        .get(&id)
        .ok_or_else(|| format!("unknown model: {id}"))?;
    let store = state.model_store(&cfg)?;
    let mut last_emit = std::time::Instant::now() - std::time::Duration::from_millis(120);
    let emit_app = app.clone();
    let emit_id = id.clone();
    let mut on_progress = move |p: squawk_models::DownloadProgress| {
        if last_emit.elapsed() >= std::time::Duration::from_millis(100) {
            last_emit = std::time::Instant::now();
            let _ = emit_app.emit(
                "model-download-progress",
                serde_json::json!({
                    "id": emit_id,
                    "bytes_done": p.bytes_done,
                    "total_bytes": p.total_bytes,
                }),
            );
        }
    };
    store
        .install(entry, Some(&mut on_progress))
        .map_err(|e| e.to_string())?;
    let _ = app.emit(
        "model-download-progress",
        serde_json::json!({
            "id": id,
            "bytes_done": entry.total_size(),
            "total_bytes": entry.total_size(),
            "done": true,
        }),
    );
    Ok(())
}

/// Delete all files belonging to a catalog model.
#[tauri::command]
fn delete_model(id: String, state: State<'_, AppState>) -> Result<(), String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    let catalog = state.catalog(&cfg)?;
    let entry = catalog
        .get(&id)
        .ok_or_else(|| format!("unknown model: {id}"))?;
    state
        .model_store(&cfg)?
        .delete(entry)
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Verify every catalog artifact present on disk.
#[tauri::command]
fn verify_models(state: State<'_, AppState>) -> Result<Vec<(String, bool)>, String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    let catalog = state.catalog(&cfg)?;
    let store = state.model_store(&cfg)?;
    catalog
        .models
        .iter()
        .map(|entry| {
            Ok((
                entry.id.clone(),
                store.verify(entry).map_err(|e| e.to_string())?,
            ))
        })
        .collect()
}

/// Assign a model to a role (`final`, `streaming`, `vad`).
#[tauri::command]
fn set_default_model(
    role: String,
    id: Option<String>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let parsed = match role.as_str() {
        "final" => ModelRole::Final,
        "streaming" => ModelRole::Streaming,
        "vad" => ModelRole::Vad,
        _ => return Err(format!("unknown model role: {role}")),
    };
    let mut defaults = load_defaults(&state.defaults_path).map_err(|e| e.to_string())?;
    defaults.set(parsed, id);
    save_defaults(&state.defaults_path, &defaults).map_err(|e| e.to_string())
}

/// Return saved default model assignments.
#[tauri::command]
fn get_default_models(state: State<'_, AppState>) -> Result<ModelDefaults, String> {
    load_defaults(&state.defaults_path).map_err(|e| e.to_string())
}

/// Run the deterministic text pipeline on a string.
#[tauri::command]
fn process_text(
    text: String,
    code_mode: bool,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    let ctx = ProcessContext {
        code_mode,
        app: None,
    };
    Ok(process(&text, &cfg.pipeline, &ctx).text)
}

/// Search local history.
#[tauri::command]
fn history_search(
    query: String,
    state: State<'_, AppState>,
) -> Result<Vec<TranscriptEntry>, String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    state
        .history(&cfg)?
        .search(&query)
        .map_err(|e| e.to_string())
}

/// Delete all local transcripts and vacuum the database.
#[tauri::command]
fn history_delete_all(state: State<'_, AppState>) -> Result<(), String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    state.history(&cfg)?.delete_all().map_err(|e| e.to_string())
}

/// Query the headless daemon over the owner-only local socket.
#[tauri::command]
fn daemon_status() -> Result<String, String> {
    #[cfg(unix)]
    {
        use std::io::{BufRead, BufReader, Write};
        let dir = std::env::var("XDG_RUNTIME_DIR")
            .unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
        let path = std::path::Path::new(&dir).join("squawk.sock");
        let mut stream = std::os::unix::net::UnixStream::connect(path)
            .map_err(|e| format!("daemon not running: {e}"))?;
        stream
            .write_all(b"{\"command\":\"status\"}\n")
            .map_err(|e| e.to_string())?;
        let mut line = String::new();
        BufReader::new(stream)
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        Ok(line.trim().to_string())
    }
    #[cfg(not(unix))]
    {
        Ok("daemon status requires Unix IPC in this build".into())
    }
}

/// Build and run the Tauri application.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let state = AppState::new().expect("initialize Squawk application state");
    tauri::Builder::default()
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            get_catalog,
            get_config,
            save_config,
            list_installed_models,
            import_model,
            download_model,
            delete_model,
            verify_models,
            set_default_model,
            get_default_models,
            process_text,
            history_search,
            history_delete_all,
            daemon_status,
        ])
        .run(tauri::generate_context!())
        .expect("run Squawk application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_catalog_is_valid() {
        let catalog = Catalog::from_toml(BUNDLED_CATALOG).unwrap();
        assert!(!catalog.models.is_empty());
        let _ = PipelineConfig::default();
    }
}
