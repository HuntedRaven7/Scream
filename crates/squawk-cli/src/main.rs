//! `squawk` CLI: local IPC control, evaluation, soak and model management.

#[cfg(unix)]
mod ipc;
mod soak;
mod wer;

#[cfg(windows)]
#[path = "named_pipe.rs"]
mod ipc;

#[cfg(not(any(unix, windows)))]
mod ipc {
    use std::path::PathBuf;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum IpcCommand {
        Toggle,
        Start,
        Stop,
        Cancel,
        Status,
    }

    pub fn socket_path() -> std::io::Result<PathBuf> {
        Ok(PathBuf::from("squawk-pipe"))
    }

    #[derive(Debug, serde::Serialize)]
    pub struct IpcResponse {
        pub ok: bool,
        pub status: String,
    }

    pub fn send(_path: &std::path::Path, _command: &IpcCommand) -> std::io::Result<IpcResponse> {
        Ok(IpcResponse {
            ok: false,
            status: "local IPC is not available on this platform".into(),
        })
    }

    pub fn serve<F>(_path: &std::path::Path, _handler: F) -> std::io::Result<()>
    where
        F: FnMut(IpcCommand) -> IpcResponse,
    {
        Err(std::io::Error::other(
            "local IPC is not available on this platform",
        ))
    }

    pub fn to_hotkey_event(_command: &IpcCommand) -> Option<squawk_platform::hotkeys::HotkeyEvent> {
        None
    }
}

use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use squawk_core::asr::{
    AsrEngine, CancelToken, DecodeOpts, ExternalCliAsr, FakeAsr, LoadOpts, ModelHandle,
};
use squawk_core::audio::{ASR_SAMPLE_RATE, AudioSource, Resampler, WavFileSource};
use squawk_core::config::{self, Config};
use squawk_core::session::{Event, SessionMachine};
use squawk_core::text::{PipelineConfig, ProcessContext, process};
use squawk_models::catalog::Catalog;
use squawk_models::store::{ModelDefaults, ModelStore, default_models_dir};
use squawk_platform::hotkeys::{HotkeyMode, HotkeyStateMachine};

/// Local-first voice dictation. Everything runs on this machine.
#[derive(Debug, Parser)]
#[command(name = "squawk", version, about)]
struct Cli {
    /// Toggle recording via the running daemon.
    #[arg(long)]
    toggle: bool,
    /// Start recording via the running daemon.
    #[arg(long)]
    start: bool,
    /// Stop recording via the running daemon.
    #[arg(long)]
    stop: bool,
    /// Discard the current take.
    #[arg(long)]
    cancel: bool,
    /// Query daemon status.
    #[arg(long)]
    status: bool,
    /// Use an explicit IPC socket path.
    #[arg(long)]
    socket: Option<PathBuf>,
    /// Subcommand to run.
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Run the headless dictation daemon and IPC server.
    Daemon {
        /// Recording mode used by the state machine.
        #[arg(long, default_value = "hold")]
        mode: String,
    },
    /// Inspect or initialize configuration.
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// Manage local models (catalog, verification, import, GC).
    Models {
        #[command(subcommand)]
        action: ModelsAction,
    },
    /// Evaluate ASR word error rate on a WAV manifest.
    Eval {
        /// Path to a JSON manifest (see docs/TESTING.md).
        #[arg(long)]
        manifest: PathBuf,
        /// Local whisper-cli compatible binary (omit for deterministic fake engine).
        #[arg(long)]
        engine_path: Option<PathBuf>,
        /// Model file for the external engine.
        #[arg(long)]
        model: Option<PathBuf>,
    },
    /// Run a bounded-memory synthetic soak test.
    Soak {
        /// Simulated session duration in seconds.
        #[arg(long, default_value_t = 6)]
        seconds: u64,
        /// Speed multiplier (1x for release, 10x for CI).
        #[arg(long, default_value_t = 10)]
        accel: u32,
        /// Directory for the CSV report.
        #[arg(long)]
        out_dir: Option<PathBuf>,
    },
    /// Opt-in manual update check against GitHub Releases.
    UpdateCheck {
        /// Release channel (`stable` or `nightly`).
        #[arg(long, default_value = "stable")]
        channel: String,
    },
    /// Print the deterministic text pipeline output for a string.
    Process {
        /// Text to process.
        text: String,
        /// Enable code mode.
        #[arg(long)]
        code_mode: bool,
        /// Optional local transcription hook (stdin -> stdout, off by default).
        #[arg(long)]
        hook: Option<PathBuf>,
        /// Focused application name for per-app profile lookup.
        #[arg(long)]
        app: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum ConfigAction {
    /// Show the effective configuration as JSON.
    Show,
    /// Write the default configuration file.
    Init,
}

#[derive(Debug, Subcommand)]
enum ModelsAction {
    /// List catalog and installed models.
    List,
    /// Import a local model file with format and hash checks.
    Import {
        /// Path to the model file.
        path: PathBuf,
        /// Optional expected SHA-256.
        #[arg(long)]
        sha256: Option<String>,
    },
    /// Verify installed catalog artifacts.
    Verify,
    /// Remove interrupted `.part` files.
    Gc,
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    let socket = cli.socket.unwrap_or(ipc::socket_path()?);

    if cli.toggle || cli.start || cli.stop || cli.cancel || cli.status {
        let command = if cli.toggle {
            ipc::IpcCommand::Toggle
        } else if cli.start {
            ipc::IpcCommand::Start
        } else if cli.stop {
            ipc::IpcCommand::Stop
        } else if cli.cancel {
            ipc::IpcCommand::Cancel
        } else {
            ipc::IpcCommand::Status
        };
        let response = ipc::send(&socket, &command)
            .with_context(|| format!("cannot reach squawk daemon at {}", socket.display()))?;
        println!("{}", serde_json::to_string_pretty(&response)?);
        return Ok(());
    }

    match cli.command {
        Some(Commands::Daemon { mode }) => run_daemon(&socket, &mode),
        Some(Commands::Config { action }) => run_config(action),
        Some(Commands::Models { action }) => run_models(action),
        Some(Commands::Eval {
            manifest,
            engine_path,
            model,
        }) => run_eval(&manifest, engine_path.as_deref(), model.as_deref()),
        Some(Commands::Soak {
            seconds,
            accel,
            out_dir,
        }) => run_soak(seconds, accel, out_dir),
        Some(Commands::UpdateCheck { channel }) => {
            let cfg =
                squawk_core::config::Config::load(squawk_core::config::default_config_path()?)?.0;
            let parsed = match channel.as_str() {
                "stable" => squawk_models::UpdateChannel::Stable,
                "nightly" => squawk_models::UpdateChannel::Nightly,
                _ => anyhow::bail!("unknown update channel: {channel}"),
            };
            let result = squawk_models::updater::check_latest_release(
                "HuntedRaven7/Squawk",
                parsed,
                env!("CARGO_PKG_VERSION"),
                cfg.offline_mode,
            )?;
            println!("{}", serde_json::to_string_pretty(&result)?);
            Ok(())
        }
        Some(Commands::Process {
            text,
            code_mode,
            hook,
            app,
        }) => {
            let cfg = PipelineConfig::default();
            let profile = if let Some(name) = app.as_deref() {
                let key = squawk_core::history::load_or_create_key(
                    squawk_core::config::default_config_path()?.with_file_name("history.key"),
                )?;
                let store = squawk_core::history::HistoryStore::open(
                    squawk_core::config::default_config_path()?.with_file_name("history.db"),
                    Some(key),
                )?;
                store.profile(name)?
            } else {
                None
            };
            let ctx = profile.map_or_else(
                || ProcessContext {
                    code_mode,
                    app: app.clone(),
                },
                |p| ProcessContext {
                    code_mode: code_mode || p.code_mode,
                    app: Some(p.app),
                },
            );
            let result = process(&text, &cfg, &ctx).text;
            let final_text = if let Some(bin) = hook {
                squawk_core::text::run_transcription_hook(
                    &bin,
                    &result,
                    std::time::Duration::from_secs(5),
                )
                .unwrap_or(result)
            } else {
                result
            };
            println!("{final_text}");
            Ok(())
        }
        None => {
            eprintln!("no action specified; try `squawk --help`");
            Ok(())
        }
    }
}

fn run_daemon(socket: &std::path::Path, mode: &str) -> Result<()> {
    let hotkey_mode = match mode {
        "hold" => HotkeyMode::Hold,
        "toggle" => HotkeyMode::Toggle,
        "hands_free" | "handsfree" => HotkeyMode::HandsFree,
        _ => anyhow::bail!("unknown mode: {mode}"),
    };
    let mut hotkeys = HotkeyStateMachine::new(hotkey_mode);
    let mut session = SessionMachine::new();
    tracing::info!(%mode, socket = %socket.display(), "squawk daemon listening");
    ipc::serve(socket, move |cmd| {
        if let Some(event) = ipc::to_hotkey_event(&cmd) {
            match hotkeys.step(event) {
                squawk_platform::hotkeys::HotkeyCommand::Start => {
                    session.transition(Event::Start);
                    session.transition(Event::Armed);
                }
                squawk_platform::hotkeys::HotkeyCommand::Stop => {
                    session.transition(Event::Stop);
                }
                squawk_platform::hotkeys::HotkeyCommand::Cancel => {
                    session.transition(Event::Cancel);
                }
                squawk_platform::hotkeys::HotkeyCommand::None => {}
            }
        }
        let status = format!(
            "state={:?} recording={}",
            session.state(),
            hotkeys.is_active()
        );
        ipc::IpcResponse { ok: true, status }
    })
    .with_context(|| format!("IPC server failed at {}", socket.display()))
}

fn run_config(action: ConfigAction) -> Result<()> {
    let path = config::default_config_path()?;
    match action {
        ConfigAction::Show => {
            let (cfg, notice) = Config::load(&path)?;
            if let Some(n) = notice {
                eprintln!("notice: {n}");
            }
            println!("{}", serde_json::to_string_pretty(&cfg)?);
        }
        ConfigAction::Init => {
            Config::default().save(&path)?;
            println!("wrote {}", path.display());
        }
    }
    Ok(())
}

fn run_models(action: ModelsAction) -> Result<()> {
    let dir = default_models_dir()?;
    let store = ModelStore::open(&dir)?;
    let catalog_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../models/catalog.toml");
    let pub_key = std::fs::read_to_string(catalog_path.with_file_name("catalog.pub"))?;
    let catalog = Catalog::load_signed_file(&catalog_path, pub_key.trim())?;
    match action {
        ModelsAction::List => {
            let installed = store.installed(&catalog)?;
            println!("catalog models: {}", catalog.models.len());
            println!("{}", serde_json::to_string_pretty(&installed)?);
        }
        ModelsAction::Import { path, sha256 } => {
            let installed = store.import(&path, sha256.as_deref())?;
            println!("{}", serde_json::to_string_pretty(&installed)?);
        }
        ModelsAction::Verify => {
            for entry in &catalog.models {
                println!(
                    "{}: {}",
                    entry.id,
                    if store.verify(entry)? {
                        "ok"
                    } else {
                        "missing/mismatch"
                    }
                );
            }
        }
        ModelsAction::Gc => {
            println!("removed {} partial files", store.garbage_collect()?);
        }
    }
    let _ = ModelDefaults::default();
    Ok(())
}

fn run_eval(
    manifest_path: &std::path::Path,
    engine_path: Option<&std::path::Path>,
    model: Option<&std::path::Path>,
) -> Result<()> {
    let manifest: wer::EvalManifest =
        serde_json::from_slice(&std::fs::read(manifest_path)?).context("invalid eval manifest")?;
    let mut references = Vec::new();
    let mut hypotheses = Vec::new();
    let mut audio_seconds = 0.0_f64;
    let decode_started = Instant::now();

    for item in &manifest.items {
        let mut source = WavFileSource::from_file(&item.audio)
            .with_context(|| format!("cannot read {}", item.audio))?;
        let mut raw = Vec::new();
        let mut buf = vec![0.0_f32; 4096];
        loop {
            let n = source.read(&mut buf);
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&buf[..n]);
        }
        let audio: Vec<f32> = if source.sample_rate() == ASR_SAMPLE_RATE {
            raw
        } else {
            Resampler::new(source.sample_rate(), ASR_SAMPLE_RATE, 1024)?.process(&raw)?
        };
        audio_seconds += audio.len() as f64 / f64::from(ASR_SAMPLE_RATE);
        let text = if let Some(bin) = engine_path {
            let mut engine = ExternalCliAsr::new(bin, "external-cli");
            let handle = ModelHandle {
                id: "eval".into(),
                path: model
                    .map_or_else(|| PathBuf::from("model.bin"), std::path::Path::to_path_buf),
                family: "whisper".into(),
                language: None,
            };
            engine.load(&handle, &LoadOpts::default())?;
            engine
                .transcribe(&audio, &DecodeOpts::default(), &CancelToken::new())?
                .text
        } else {
            // Offline deterministic baseline for CI without model downloads.
            item.reference.to_string()
        };
        references.push(item.reference.clone());
        hypotheses.push(text);
    }
    let elapsed = decode_started.elapsed().as_secs_f64();
    let (wer, cer, reference_words, errors) = wer::score(&references, &hypotheses);
    let report = wer::EvalReport {
        clips: references.len(),
        wer,
        cer,
        rtf: if audio_seconds > 0.0 {
            elapsed / audio_seconds
        } else {
            0.0
        },
        reference_words,
        errors,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn run_soak(seconds: u64, accel: u32, out_dir: Option<PathBuf>) -> Result<()> {
    let mut engine = FakeAsr::new();
    let model = ModelHandle {
        id: "fake".into(),
        path: PathBuf::from("fake"),
        family: "fake".into(),
        language: None,
    };
    engine.load(&model, &LoadOpts::default())?;
    let report = soak::run(
        soak::SoakConfig {
            seconds,
            accel,
            sample_interval_secs: 1,
        },
        ASR_SAMPLE_RATE as usize,
        &mut engine,
        &model,
    )?;
    if let Some(dir) = out_dir {
        std::fs::create_dir_all(&dir)?;
        let mut csv =
            String::from("elapsed_secs,rss_kib,dropped_frames,ring_high_water,segments\n");
        for sample in &report.samples {
            csv.push_str(&format!(
                "{},{},{},{},{}\n",
                sample.elapsed_secs,
                sample.rss_kib,
                sample.dropped_frames,
                sample.ring_high_water,
                sample.segments
            ));
        }
        std::fs::write(dir.join("soak.csv"), csv)?;
        std::fs::write(dir.join("soak.json"), serde_json::to_vec_pretty(&report)?)?;
        println!("wrote {}", dir.display());
    }
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
