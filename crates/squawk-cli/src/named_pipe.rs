//! Owner-only Windows named-pipe IPC (issue #43).
//!
//! Mirrors the Unix JSON-line protocol in `ipc.rs` over
//! `\\.\pipe\squawk-<user>`. The server creates the pipe with
//! `PIPE_REJECT_REMOTE_CLIENTS` (remote SMB access off) and an explicit DACL
//! containing a single `GENERIC_ALL` ACE for the current process token's user
//! SID, so other local accounts cannot connect.
//!
//! This module declares the subset of Win32 pipe/security functions needed
//! directly so it works with the narrow `windows-sys` features enabled for the
//! CLI. To wire it into `main.rs`, replace the `#[cfg(not(unix))] mod ipc`
//! stub with `#[cfg(windows)] use named_pipe as ipc;` (and set the crate-root
//! lint to `#![deny(unsafe_code)]` so this audited FFI module can opt in with
//! `#![allow(unsafe_code)]`).

#![cfg(windows)]
// SAFETY: all `unsafe` blocks in this module are audited Win32 FFI calls. Every
// pointer passed to Win32 is either NUL-terminated UTF-16, a live handle
// wrapper, or a suitably aligned buffer owned by a value that outlives the
// call. `CloseHandle` is called exactly once per owned handle via RAII.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;

use serde::{Deserialize, Serialize};
use squawk_platform::hotkeys::HotkeyEvent;
use windows_sys::Win32::Foundation::{BOOL, CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACL, ACL_REVISION, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};

const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
const PIPE_WAIT: u32 = 0x0000_0000;
const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x0000_0008;
const PIPE_UNLIMITED_INSTANCES: u32 = 255;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const GENERIC_ALL: u32 = 0x1000_0000;
const OPEN_EXISTING: u32 = 3;
const ERROR_PIPE_BUSY: u32 = 231;
const ERROR_BROKEN_PIPE: u32 = 109;
const ERROR_NO_DATA: u32 = 232;
const ERROR_PIPE_CONNECTED: u32 = 535;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
const SECURITY_DESCRIPTOR_MIN_LENGTH: usize = 20;
const PIPE_BUFFER_SIZE: u32 = 4096;
const MAX_LINE: usize = 64 * 1024;
const CLIENT_WAIT_MS: u32 = 5000;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateNamedPipeW(
        lpname: *const u16,
        dwopenmode: u32,
        dwpipemode: u32,
        nmaxinstances: u32,
        noutbuffersize: u32,
        ninbuffersize: u32,
        ndefaulttimeout: u32,
        lpsecurityattributes: *const SECURITY_ATTRIBUTES,
    ) -> HANDLE;
    fn ConnectNamedPipe(hnamedpipe: HANDLE, lpoverlapped: *mut c_void) -> BOOL;
    fn DisconnectNamedPipe(hnamedpipe: HANDLE) -> BOOL;
    fn CreateFileW(
        lpfilename: *const u16,
        dwdesiredaccess: u32,
        dwsharemode: u32,
        lpsecurityattributes: *const SECURITY_ATTRIBUTES,
        dwcreationdisposition: u32,
        dwflagsandattributes: u32,
        htemplatefile: HANDLE,
    ) -> HANDLE;
    fn ReadFile(
        hfile: HANDLE,
        lpbuffer: *mut u8,
        nnumberofbytestoread: u32,
        lpnumberofbytesread: *mut u32,
        lpoverlapped: *mut c_void,
    ) -> BOOL;
    fn WriteFile(
        hfile: HANDLE,
        lpbuffer: *const u8,
        nnumberofbytestowrite: u32,
        lpnumberofbyteswritten: *mut u32,
        lpoverlapped: *mut c_void,
    ) -> BOOL;
    fn WaitNamedPipeW(lpname: *const u16, ntimeout: u32) -> BOOL;
    fn GetCurrentProcess() -> HANDLE;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(
        processhandle: HANDLE,
        desiredaccess: u32,
        tokenhandle: *mut HANDLE,
    ) -> BOOL;
    fn GetTokenInformation(
        tokenhandle: HANDLE,
        tokeninformationclass: i32,
        tokeninformation: *mut c_void,
        tokeninformationlength: u32,
        returnlength: *mut u32,
    ) -> BOOL;
    fn InitializeSecurityDescriptor(psecuritydescriptor: *mut c_void, dwrevision: u32) -> BOOL;
    fn InitializeAcl(pacl: *mut ACL, nacllength: u32, dwaclrevision: u32) -> BOOL;
    fn AddAccessAllowedAce(
        pacl: *mut ACL,
        dwacerevision: u32,
        accessmask: u32,
        psid: *mut c_void,
    ) -> BOOL;
    fn SetSecurityDescriptorDacl(
        psecuritydescriptor: *mut c_void,
        bdaclpresent: BOOL,
        pdacl: *const ACL,
        bdacldefaulted: BOOL,
    ) -> BOOL;
    fn SetSecurityDescriptorOwner(
        psecuritydescriptor: *mut c_void,
        powner: *mut c_void,
        bownerdefaulted: BOOL,
    ) -> BOOL;
    fn GetLengthSid(psid: *mut c_void) -> u32;
}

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

/// Resolve the owner-only named pipe path for the current Windows user.
pub fn socket_path() -> io::Result<PathBuf> {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "local".into());
    let sanitized: String = user
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    let user = if sanitized.is_empty() {
        "local".to_owned()
    } else {
        sanitized
    };
    Ok(PathBuf::from(format!(r"\\.\pipe\squawk-{user}")))
}

/// Send a command to the daemon and read one JSON-line response.
pub fn send(path: &Path, command: &IpcCommand) -> io::Result<IpcResponse> {
    let wide = to_wide(path)?;
    let mut payload = serde_json::to_vec(command).map_err(|e| io::Error::other(e.to_string()))?;
    payload.push(b'\n');
    let handle = Handle(open_client(&wide)?);
    write_line(handle.0, &payload)?;
    let line = read_line(handle.0)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "no IPC response"))?;
    serde_json::from_slice(&line).map_err(io::Error::other)
}

/// Listen for commands on `path`, handling one command per connection.
pub fn serve<F>(path: &Path, mut handler: F) -> io::Result<()>
where
    F: FnMut(IpcCommand) -> IpcResponse,
{
    let wide = to_wide(path)?;
    let security = OwnerSecurity::new()?;
    loop {
        // SAFETY: `wide` is NUL-terminated UTF-16; `security.attrs` points to
        // live, aligned security descriptors owned by `security`.
        let raw = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                PIPE_BUFFER_SIZE,
                PIPE_BUFFER_SIZE,
                0,
                &security.attrs,
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let pipe = Handle(raw);
        // SAFETY: `pipe.0` is a valid server handle; NULL overlapped means
        // synchronous wait for the next client connection.
        if unsafe { ConnectNamedPipe(pipe.0, ptr::null_mut()) } == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(ERROR_PIPE_CONNECTED as i32) {
                return Err(err);
            }
        }
        serve_one(pipe.0, &mut handler)?;
        // SAFETY: `pipe.0` is a valid connected server handle.
        unsafe { DisconnectNamedPipe(pipe.0) };
    }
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

fn serve_one<F>(handle: HANDLE, handler: &mut F) -> io::Result<()>
where
    F: FnMut(IpcCommand) -> IpcResponse,
{
    let Some(line) = read_line(handle)? else {
        return Ok(());
    };
    let response = match serde_json::from_slice::<IpcCommand>(&line) {
        Ok(cmd) => handler(cmd),
        Err(e) => IpcResponse {
            ok: false,
            status: format!("invalid command: {e}"),
        },
    };
    let mut output = serde_json::to_vec(&response).map_err(|e| io::Error::other(e.to_string()))?;
    output.push(b'\n');
    write_line(handle, &output)
}

fn open_client(wide: &[u16]) -> io::Result<HANDLE> {
    // SAFETY: `wide` is NUL-terminated UTF-16; no creation attributes are
    // needed when opening an existing pipe.
    let connect = || unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            ptr::null(),
            OPEN_EXISTING,
            0,
            0,
        )
    };
    let raw = connect();
    if raw != INVALID_HANDLE_VALUE {
        return Ok(raw);
    }
    let err = io::Error::last_os_error();
    if err.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) {
        // SAFETY: `wide` is NUL-terminated UTF-16.
        if unsafe { WaitNamedPipeW(wide.as_ptr(), CLIENT_WAIT_MS) } != 0 {
            let retry = connect();
            if retry != INVALID_HANDLE_VALUE {
                return Ok(retry);
            }
            return Err(io::Error::last_os_error());
        }
        return Err(io::Error::last_os_error());
    }
    Err(err)
}

fn to_wide(path: &Path) -> io::Result<Vec<u16>> {
    let text = path.to_string_lossy();
    if !text.to_ascii_lowercase().starts_with(r"\\.\pipe\") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a Windows named pipe path (\\\\.\\pipe\\...)",
        ));
    }
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    Ok(wide)
}

fn read_line(handle: HANDLE) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let mut buf = [0u8; 256];
    loop {
        let mut read = 0u32;
        // SAFETY: `buf` is writable for `buf.len()` bytes and `read` is a
        // valid out-parameter; NULL overlapped means synchronous I/O.
        if unsafe {
            ReadFile(
                handle,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut read,
                ptr::null_mut(),
            )
        } == 0
        {
            let err = io::Error::last_os_error();
            let clean_eof = matches!(
                err.raw_os_error(),
                Some(code) if code == ERROR_BROKEN_PIPE as i32 || code == ERROR_NO_DATA as i32
            );
            if line.is_empty() && clean_eof {
                return Ok(None);
            }
            if clean_eof {
                return Ok(Some(line));
            }
            return Err(err);
        }
        if read == 0 {
            return Ok(if line.is_empty() { None } else { Some(line) });
        }
        let chunk = &buf[..read as usize];
        if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
            line.extend_from_slice(&chunk[..pos]);
            return Ok(Some(line));
        }
        line.extend_from_slice(chunk);
        if line.len() > MAX_LINE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "IPC line exceeds 64 KiB",
            ));
        }
    }
}

fn write_line(handle: HANDLE, bytes: &[u8]) -> io::Result<()> {
    let mut written = 0u32;
    // SAFETY: `bytes` is readable for `bytes.len()` bytes and `written` is a
    // valid out-parameter; NULL overlapped means synchronous I/O.
    if unsafe {
        WriteFile(
            handle,
            bytes.as_ptr(),
            bytes.len() as u32,
            &mut written,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if written as usize != bytes.len() {
        return Err(io::Error::new(
            io::ErrorKind::WriteZero,
            "short named pipe write",
        ));
    }
    Ok(())
}

/// Owns all Win32 handles and descriptors needed to build an owner-only DACL.
struct OwnerSecurity {
    _token_info: Vec<u64>,
    _sd: Vec<u64>,
    _acl: Vec<u64>,
    attrs: SECURITY_ATTRIBUTES,
}

impl OwnerSecurity {
    fn new() -> io::Result<Self> {
        // SAFETY: `GetCurrentProcess` returns a pseudo-handle; `token` is a
        // real handle wrapped in RAII immediately after creation.
        unsafe {
            let mut token: HANDLE = 0;
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(io::Error::last_os_error());
            }
            let token = Handle(token);

            let mut needed = 0u32;
            if GetTokenInformation(token.0, TokenUser, ptr::null_mut(), 0, &mut needed) != 0
                || io::Error::last_os_error().raw_os_error()
                    != Some(ERROR_INSUFFICIENT_BUFFER as i32)
            {
                return Err(io::Error::last_os_error());
            }
            let words = ((needed as usize) + 7) / 8;
            let mut token_info = vec![0u64; words.max(1)];
            if GetTokenInformation(
                token.0,
                TokenUser,
                token_info.as_mut_ptr().cast(),
                u32::try_from(token_info.len() * size_of::<u64>()).unwrap_or(u32::MAX),
                &mut needed,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let user = &*token_info.as_ptr().cast::<TOKEN_USER>();
            let sid = user.User.Sid;
            if sid.is_null() {
                return Err(io::Error::other("process token has no user SID"));
            }
            let sid_len = GetLengthSid(sid) as usize;

            let acl_len = (size_of::<ACL>() + size_of::<ACCESS_ALLOWED_ACE>() + sid_len + 7) & !7;
            let mut acl = vec![0u64; (acl_len / 8).max(1)];
            let acl_ptr = acl.as_mut_ptr().cast::<ACL>();
            if InitializeAcl(acl_ptr, acl_len as u32, ACL_REVISION) == 0
                || AddAccessAllowedAce(acl_ptr, ACL_REVISION, GENERIC_ALL, sid) == 0
            {
                return Err(io::Error::last_os_error());
            }

            let mut sd = vec![0u64; (SECURITY_DESCRIPTOR_MIN_LENGTH / 8) + 4];
            let sd_ptr = sd.as_mut_ptr().cast();
            if InitializeSecurityDescriptor(sd_ptr, SECURITY_DESCRIPTOR_REVISION) == 0
                || SetSecurityDescriptorOwner(sd_ptr, sid, 0) == 0
                || SetSecurityDescriptorDacl(sd_ptr, 1, acl_ptr, 0) == 0
            {
                return Err(io::Error::last_os_error());
            }

            let attrs = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd_ptr,
                bInheritHandle: 0,
            };
            Ok(Self {
                _token_info: token_info,
                _sd: sd,
                _acl: acl,
                attrs,
            })
        }
    }
}

/// RAII wrapper so every Win32 handle is closed on all paths.
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        if self.0 != INVALID_HANDLE_VALUE && self.0 != 0 {
            // SAFETY: `self.0` is an owned Win32 handle closed exactly once.
            unsafe { CloseHandle(self.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipe_path_is_owner_scoped() {
        let path = socket_path().unwrap();
        let text = path.to_string_lossy();
        assert!(text.starts_with(r"\\.\pipe\squawk-"));
        assert!(to_wide(&path).unwrap().ends_with(&0));
    }

    #[test]
    fn protocol_matches_unix_ipc() {
        assert_eq!(
            serde_json::to_string(&IpcCommand::Toggle).unwrap(),
            r#"{"command":"toggle"}"#
        );
        assert_eq!(to_hotkey_event(&IpcCommand::Status), None);
        assert_eq!(
            to_hotkey_event(&IpcCommand::Cancel),
            Some(HotkeyEvent::Cancel)
        );
    }

    #[test]
    fn rejects_non_pipe_paths() {
        assert!(to_wide(Path::new(r"C:\temp\squawk.sock")).is_err());
    }
}
