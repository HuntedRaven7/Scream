//! Single-instance, owner-only local IPC for `squawk --toggle` etc.
//!
//! On Unix a socket in a `0700` directory with `0600` permissions provides
//! owner-only access without any unsafe libc calls. On Windows the same
//! JSON-line protocol runs over an owner-only named pipe in `named_pipe.rs`
//! (issue #43; wired from `main.rs`).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use squawk_platform::hotkeys::HotkeyEvent;

/// Commands understood by the running Squawk daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum IpcCommand {
    /// Toggle recording.
    Toggle,
    /// Start recording.
    Start,
    /// Stop and commit recording.
    Stop,
    /// Discard current take.
    Cancel,
    /// Query daemon status.
    Status,
}

/// Response from the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcResponse {
    /// Whether the command succeeded.
    pub ok: bool,
    /// Human-readable status.
    pub status: String,
}

/// Resolve the IPC socket path in the runtime directory.
pub fn socket_path() -> std::io::Result<PathBuf> {
    let dir = std::env::var("XDG_RUNTIME_DIR").map_or_else(
        |_| std::env::temp_dir().join(format!("squawk-{}", whoami())),
        PathBuf::from,
    );
    Ok(dir.join("squawk.sock"))
}

fn whoami() -> String {
    std::env::var("USER").unwrap_or_else(|_| "local".into())
}

/// Send a command to the daemon and wait for one JSON-line response.
pub fn send(path: &Path, command: &IpcCommand) -> std::io::Result<IpcResponse> {
    let mut stream = UnixStream::connect(path)?;
    let line = serde_json::to_string(command).map_err(|e| std::io::Error::other(e.to_string()))?;
    stream.write_all(line.as_bytes())?;
    stream.write_all(b"\n")?;
    let mut reader = BufReader::new(stream);
    let mut response = String::new();
    reader.read_line(&mut response)?;
    serde_json::from_str(&response).map_err(std::io::Error::other)
}

/// Listen for commands on `path`, enforcing owner-only permissions.
/// Calls `handler` for each command.
pub fn serve<F>(path: &Path, mut handler: F) -> std::io::Result<()>
where
    F: FnMut(IpcCommand) -> IpcResponse,
{
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
    }
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    for incoming in listener.incoming() {
        let stream = match incoming {
            Ok(s) => s,
            Err(_) => continue,
        };
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            continue;
        }
        let response = match serde_json::from_str::<IpcCommand>(&line) {
            Ok(cmd) => handler(cmd),
            Err(e) => IpcResponse {
                ok: false,
                status: format!("invalid command: {e}"),
            },
        };
        let mut out = stream;
        let encoded =
            serde_json::to_string(&response).map_err(|e| std::io::Error::other(e.to_string()))?;
        let _ = out.write_all(encoded.as_bytes());
        let _ = out.write_all(b"\n");
    }
    Ok(())
}

/// Translate an IPC command to a hotkey event for the state machine.
pub fn to_hotkey_event(command: &IpcCommand) -> Option<HotkeyEvent> {
    match command {
        IpcCommand::Toggle => Some(HotkeyEvent::Toggle),
        IpcCommand::Start => Some(HotkeyEvent::Press),
        IpcCommand::Stop => Some(HotkeyEvent::Release),
        IpcCommand::Cancel => Some(HotkeyEvent::Cancel),
        IpcCommand::Status => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_roundtrip_and_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("squawk.sock");
        let server = std::thread::spawn({
            let path = path.clone();
            move || {
                serve(&path, |cmd| IpcResponse {
                    ok: true,
                    status: format!("{cmd:?}"),
                })
                .unwrap();
            }
        });
        // Wait briefly for the socket to appear (test-only).
        for _ in 0..50 {
            if path.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let resp = send(&path, &IpcCommand::Toggle).unwrap();
        assert!(resp.ok);
        assert_eq!(resp.status, "Toggle");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        drop(server);
    }

    #[test]
    fn command_to_hotkey_event() {
        assert_eq!(
            to_hotkey_event(&IpcCommand::Start),
            Some(HotkeyEvent::Press)
        );
        assert_eq!(to_hotkey_event(&IpcCommand::Status), None);
    }
}
