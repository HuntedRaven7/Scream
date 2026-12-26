//! # Squawk desktop shell (Tauri 2)
//!
//! Thin IPC layer over `squawk-core`, `squawk-models` and `squawk-platform`.
//! All security-sensitive operations are delegated to the core crates; no
//! plugin with broad filesystem, shell or network scope is enabled.

#![warn(missing_docs)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use squawk_core::config::{self, Config};
use squawk_core::history::{
    AppProfile, DictionaryEntry, HistoryStore, Snippet, TranscriptEntry, load_or_create_key,
};
use squawk_core::text::{ProcessContext, process};
use squawk_models::ReleaseInfo;
use squawk_models::catalog::{Catalog, ModelRole};
use squawk_models::store::{
    InstalledModel, ModelDefaults, ModelStore, default_models_dir, load_defaults, save_defaults,
};
use tauri::{Emitter, Manager, State};

/// The bundled, hash-pinned model catalog and its detached Ed25519 signature.
const BUNDLED_CATALOG: &str = include_str!("../../../models/catalog.toml");
const BUNDLED_CATALOG_SIG: &str = include_str!("../../../models/catalog.toml.sig");
const CATALOG_PUBLIC_KEY: &str = include_str!("../../../models/catalog.pub");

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
    /// Flag used to stop the dedicated capture thread.
    pub capture_stop: Arc<AtomicBool>,
    /// Lock-free ring shared between the audio callback and the capture thread.
    pub capture_ring: Arc<Mutex<squawk_core::audio::AudioRing>>,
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
            capture_stop: Arc::new(AtomicBool::new(false)),
            capture_ring: Arc::new(Mutex::new(squawk_core::audio::AudioRing::new(
                squawk_core::audio::ASR_SAMPLE_RATE as usize,
            ))),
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
                // User-supplied catalogs must be signed by the same key.
                return Catalog::load_signed_file(path, CATALOG_PUBLIC_KEY.trim())
                    .map_err(|e| e.to_string());
            }
        }
        Catalog::from_signed_toml(
            BUNDLED_CATALOG.as_bytes(),
            BUNDLED_CATALOG_SIG.trim(),
            CATALOG_PUBLIC_KEY.trim(),
        )
        .map_err(|e| e.to_string())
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

/// List custom dictionary replacements.
#[tauri::command]
fn dictionary_list(state: State<'_, AppState>) -> Result<Vec<DictionaryEntry>, String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    state.history(&cfg)?.dictionary().map_err(|e| e.to_string())
}

/// Upsert a custom dictionary replacement.
#[tauri::command]
fn dictionary_set(from: String, to: String, state: State<'_, AppState>) -> Result<(), String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    state
        .history(&cfg)?
        .set_dictionary(&DictionaryEntry { from, to })
        .map_err(|e| e.to_string())
}

/// Delete a custom dictionary replacement.
#[tauri::command]
fn dictionary_delete(phrase: String, state: State<'_, AppState>) -> Result<(), String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    state
        .history(&cfg)?
        .delete_dictionary(&phrase)
        .map_err(|e| e.to_string())
}

/// List spoken snippets.
#[tauri::command]
fn snippets_list(state: State<'_, AppState>) -> Result<Vec<Snippet>, String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    state.history(&cfg)?.snippets().map_err(|e| e.to_string())
}

/// Upsert a spoken snippet.
#[tauri::command]
fn snippets_set(
    trigger: String,
    expansion: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    state
        .history(&cfg)?
        .set_snippet(&Snippet { trigger, expansion })
        .map_err(|e| e.to_string())
}

/// Delete a spoken snippet.
#[tauri::command]
fn snippets_delete(trigger: String, state: State<'_, AppState>) -> Result<(), String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    state
        .history(&cfg)?
        .delete_snippet(&trigger)
        .map_err(|e| e.to_string())
}

/// Publish a streaming partial transcript to the overlay (throttled by caller).
#[tauri::command]
fn emit_partial(text: String, app: tauri::AppHandle) -> Result<(), String> {
    app.emit("partial-text", serde_json::json!({ "text": text }))
        .map_err(|e| e.to_string())
}

/// Publish a committed final transcript to the overlay.
#[tauri::command]
fn emit_final(text: String, app: tauri::AppHandle) -> Result<(), String> {
    app.emit("final-text", serde_json::json!({ "text": text }))
        .map_err(|e| e.to_string())
}

/// Recover committed text and uncommitted audio from the last session journal.
#[tauri::command]
fn recover_session(
    state: State<'_, AppState>,
) -> Result<squawk_core::longform::RecoveredSession, String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    let dir = state
        .model_store(&cfg)?
        .dir()
        .parent()
        .map_or_else(|| PathBuf::from("."), std::path::Path::to_path_buf)
        .join("sessions")
        .join("current");
    squawk_core::longform::recover_session(dir).map_err(|e| e.to_string())
}

/// Look up the per-app dictation profile.
#[tauri::command]
fn profile_get(app: String, state: State<'_, AppState>) -> Result<Option<AppProfile>, String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    state
        .history(&cfg)?
        .profile(&app)
        .map_err(|e| e.to_string())
}

/// Upsert a per-app dictation profile.
#[tauri::command]
fn profile_set(profile: AppProfile, state: State<'_, AppState>) -> Result<(), String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    state
        .history(&cfg)?
        .set_profile(&profile)
        .map_err(|e| e.to_string())
}

/// Start live microphone capture on a dedicated thread, publishing throttled
/// `audio-level` events (<= 60 Hz) for the overlay. The cpal callback itself
/// only writes to the lock-free ring.
#[tauri::command]
fn start_capture(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    use squawk_core::audio::{CpalSource, LevelMeter};
    state.capture_stop.store(false, Ordering::SeqCst);
    let ring = Arc::clone(&state.capture_ring);
    let stop = Arc::clone(&state.capture_stop);
    // `cpal::Stream` is not `Send` on macOS, so the stream is created and
    // owned entirely inside the dedicated capture thread.
    let (tx, rx) = std::sync::mpsc::channel::<std::result::Result<u32, String>>();
    std::thread::spawn(move || {
        let source = match CpalSource::open_default(ring) {
            Ok(s) => s,
            Err(e) => {
                let _ = tx.send(Err(e.to_string()));
                return;
            }
        };
        let sample_rate = source.sample_rate();
        if tx.send(Ok(sample_rate)).is_err() {
            return;
        }
        let mut meter = LevelMeter::default();
        let mut buf = vec![0.0_f32; 1600];
        while !stop.load(Ordering::Relaxed) {
            let n = source.drain(&mut buf);
            if n > 0 {
                if let Some(level) = meter.update(&buf[..n], std::time::Instant::now()) {
                    let _ = app.emit("audio-level", serde_json::json!(level));
                }
            } else {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        tracing::info!(sample_rate, "capture thread stopped");
    });
    rx.recv().map_err(|e| e.to_string())??;
    Ok(())
}

/// Stop live microphone capture.
#[tauri::command]
fn stop_capture(state: State<'_, AppState>) {
    state.capture_stop.store(true, Ordering::SeqCst);
}

/// Opt-in manual check for a newer release on `stable` or `nightly`.
/// Never runs in the background and is blocked by hard offline mode.
#[tauri::command]
fn check_for_updates(
    channel: String,
    state: State<'_, AppState>,
) -> Result<Option<ReleaseInfo>, String> {
    let parsed = match channel.as_str() {
        "stable" => squawk_models::UpdateChannel::Stable,
        "nightly" => squawk_models::UpdateChannel::Nightly,
        _ => return Err(format!("unknown update channel: {channel}")),
    };
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    squawk_models::updater::check_latest_release(
        "HuntedRaven7/Squawk",
        parsed,
        env!("CARGO_PKG_VERSION"),
        cfg.offline_mode,
    )
    .map_err(|e| e.to_string())
}

/// Query the headless daemon over the owner-only local socket.
#[tauri::command]
fn daemon_status() -> Result<String, String> {
    #[cfg(unix)]
    {
        use std::io::{BufRead, BufReader, Write};
        use std::time::Duration;
        let dir = std::env::var("XDG_RUNTIME_DIR")
            .unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
        let path = std::path::Path::new(&dir).join("squawk.sock");
        let mut stream = std::os::unix::net::UnixStream::connect(path)
            .map_err(|e| format!("daemon not running: {e}"))?;
        // A stalled daemon must never wedge the UI's startup IPC call.
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .map_err(|e| e.to_string())?;
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .map_err(|e| e.to_string())?;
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

/// Print a fixed, non-sensitive startup milestone to stderr.
fn boot(message: &str) {
    eprintln!("squawk: {message}");
}

/// Install a stderr tracing subscriber so `RUST_LOG=debug` works on Linux.
fn init_diagnostics() {
    use tracing_subscriber::EnvFilter;
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .try_init();
}

/// Ensure WebKitGTK inside a Flatpak uses the Flatpak app ID for its nested
/// web-process sandbox (`--sandbox-a11y-own-name`). Without a default
/// `GApplication`, WebKit falls back to `org.webkit.app-<hash>`, which the
/// Flatpak portal rejects with `org.freedesktop.portal.Error.NotAllowed`.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
mod flatpak_app_id {
    use std::ffi::{CString, c_char, c_void};

    #[link(name = "gio-2.0")]
    unsafe extern "C" {
        fn g_application_new(application_id: *const c_char, flags: i32) -> *mut c_void;
    }

    static APP: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

    pub fn ensure(flatpak_id: &str) {
        let Ok(id) = CString::new(flatpak_id) else {
            return;
        };
        // SAFETY: `g_application_new` with flags=0 creates an unregistered
        // GApplication holding a static C string; the pointer is kept for the
        // process lifetime in APP so WebKit's WTF::applicationID() sees it.
        unsafe {
            let app = g_application_new(id.as_ptr(), 0);
            if !app.is_null() {
                let _ = APP.set(app as usize);
            }
        }
    }
}

/// Work around WebKitGTK 2.54 Wayland explicit-sync protocol error 71
/// (NVIDIA/egl-wayland `wp_linux_drm_syncobj_surface_v1` missing acquire point).
/// Users can override this with `__NV_DISABLE_EXPLICIT_SYNC=1` or by setting
/// `WEBKIT_DISABLE_DMABUF_RENDERER=0` explicitly.
#[cfg(target_os = "linux")]
fn configure_webkit_wayland() {
    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        && std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none()
        && std::env::var_os("__NV_DISABLE_EXPLICIT_SYNC").is_none()
    {
        // SAFETY: called once on the main thread at startup before GTK,
        // WebKitGTK or any worker thread is spawned, so no concurrent readers.
        #[allow(unsafe_code)]
        unsafe {
            std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        }
        boot("Wayland WebKitGTK DMABUF workaround enabled");
    }
}

/// Fail fast with a clear message instead of blocking in GTK/X11 init.
#[cfg(target_os = "linux")]
fn check_display() {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let x11 = std::env::var_os("DISPLAY").is_some();
    boot(&format!("display environment: wayland={wayland} x11={x11}"));
    if !wayland && !x11 {
        eprintln!("squawk: no Wayland or X11 display (set WAYLAND_DISPLAY or DISPLAY)");
        std::process::exit(1);
    }
}

/// Build and run the Tauri application.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    init_diagnostics();
    boot("starting");
    #[cfg(target_os = "linux")]
    {
        if let Ok(flatpak_id) = std::env::var("FLATPAK_ID")
            && !flatpak_id.is_empty()
        {
            flatpak_app_id::ensure(&flatpak_id);
            boot("Flatpak WebKit application ID configured");
        }
        check_display();
        configure_webkit_wayland();
    }
    let state = match AppState::new() {
        Ok(state) => state,
        Err(e) => {
            eprintln!("squawk: failed to initialize state ({e})");
            std::process::exit(1);
        }
    };
    boot("state initialized");
    let app = tauri::Builder::default()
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
            dictionary_list,
            dictionary_set,
            dictionary_delete,
            snippets_list,
            snippets_set,
            snippets_delete,
            profile_get,
            profile_set,
            recover_session,
            check_for_updates,
            emit_partial,
            emit_final,
            start_capture,
            stop_capture,
            daemon_status,
        ])
        .setup(|app| {
            if let Some(main) = app.get_webview_window("main") {
                main.show()?;
            }
            boot("window created");
            Ok(())
        })
        .on_page_load(|webview, payload| {
            if webview.label() == "main"
                && matches!(payload.event(), tauri::webview::PageLoadEvent::Finished)
            {
                boot("webview ready");
            }
        })
        .build(tauri::generate_context!())
        .unwrap_or_else(|e| {
            eprintln!("squawk: failed to build application ({e})");
            std::process::exit(1);
        });
    boot("event loop started");
    app.run(|app_handle, event| match event {
        tauri::RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::Destroyed,
            ..
        } => {
            boot("window closed");
            if label == "main" {
                app_handle.exit(0);
            }
        }
        tauri::RunEvent::Exit => boot("exiting"),
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use squawk_core::text::PipelineConfig;

    #[test]
    fn bundled_catalog_is_signed_and_valid() {
        let catalog = Catalog::from_signed_toml(
            BUNDLED_CATALOG.as_bytes(),
            BUNDLED_CATALOG_SIG.trim(),
            CATALOG_PUBLIC_KEY.trim(),
        )
        .unwrap();
        assert!(!catalog.models.is_empty());
        let _ = PipelineConfig::default();
    }
}
