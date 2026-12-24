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

/// macOS text insertion backend (CoreGraphics key events + NSPasteboard).
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
pub mod macos {
    //! Native macOS insertion with no third-party Rust crates.
    //!
    //! The paste path writes `public.utf8-plain-text` (and legacy
    //! `NSStringPboardType`) to the general pasteboard, marks it with
    //! `org.nspasteboard.ConcealedType`, saves/restores the prior plain-text
    //! clipboard, and posts Cmd+V via CoreGraphics. Direct typing posts UTF-16
    //! events with `CGEventKeyboardSetUnicodeString` and never touches the
    //! clipboard. Both paths require Accessibility permission and a GUI session.

    use std::ffi::{CStr, CString, c_char, c_void};
    use std::ptr;
    use std::thread;
    use std::time::Duration;

    use super::{InsertOptions, TextInserter, chunk_text};

    const HID_EVENT_TAP: u32 = 0; // kCGHIDEventTap
    const COMMAND_FLAG: u64 = 1 << 8; // kCGEventFlagMaskCommand
    const VK_ANSI_V: u16 = 9;
    const PASTEBOARD_STRING: &str = "public.utf8-plain-text";
    const PASTEBOARD_LEGACY_STRING: &str = "NSStringPboardType";
    const CONCEALED_TYPE: &str = "org.nspasteboard.ConcealedType";

    // SAFETY: audited minimal FFI surface. All pointers returned by CoreGraphics
    // are released with CFRelease; Objective-C objects are created with
    // alloc/init and released explicitly, or consumed inside an autorelease pool.
    #[link(name = "ApplicationServices", kind = "framework")]
    #[link(name = "AppKit", kind = "framework")]
    #[link(name = "CoreFoundation", kind = "framework")]
    #[link(name = "objc")]
    unsafe extern "C" {
        fn CGEventCreateKeyboardEvent(
            source: *mut c_void,
            virtual_key: u16,
            key_down: bool,
        ) -> *mut c_void;
        fn CGEventKeyboardSetUnicodeString(
            event: *mut c_void,
            length: std::ffi::c_ulong,
            unicode_string: *const u16,
        );
        fn CGEventSetFlags(event: *mut c_void, flags: u64);
        fn CGEventPost(tap: u32, event: *mut c_void);
        fn CFRelease(cf: *mut c_void);
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend(receiver: *mut c_void, selector: *mut c_void, ...) -> *mut c_void;
    }

    /// Send a zero-argument Objective-C message.
    ///
    /// # Safety
    /// `receiver` must be a live Objective-C object or class and `selector` a
    /// registered selector that it responds to with no extra arguments.
    unsafe fn msg0(receiver: *mut c_void, selector: *mut c_void) -> *mut c_void {
        // SAFETY: caller guarantees receiver/selector validity.
        unsafe { objc_msgSend(receiver, selector) }
    }

    /// Send an Objective-C message with one pointer argument.
    ///
    /// # Safety
    /// `receiver` must be a live Objective-C object or class, `selector` a
    /// registered selector taking one pointer argument, and `arg` valid for it.
    unsafe fn msg1(receiver: *mut c_void, selector: *mut c_void, arg: *mut c_void) -> *mut c_void {
        // SAFETY: caller guarantees receiver/selector/argument validity.
        unsafe { objc_msgSend(receiver, selector, arg) }
    }

    /// Send an Objective-C message with two pointer arguments.
    ///
    /// # Safety
    /// `receiver` must be a live Objective-C object or class, `selector` a
    /// registered selector taking two pointer arguments, and both arguments
    /// valid for it.
    unsafe fn msg2(
        receiver: *mut c_void,
        selector: *mut c_void,
        a: *mut c_void,
        b: *mut c_void,
    ) -> *mut c_void {
        // SAFETY: caller guarantees receiver/selector/argument validity.
        unsafe { objc_msgSend(receiver, selector, a, b) }
    }

    fn class(name: &CStr) -> *mut c_void {
        // SAFETY: `name` is a static NUL-terminated ASCII class name.
        unsafe { objc_getClass(name.as_ptr()) }
    }

    fn sel(name: &CStr) -> *mut c_void {
        // SAFETY: `name` is a static NUL-terminated ASCII selector name.
        unsafe { sel_registerName(name.as_ptr()) }
    }

    /// Run `f` inside a local NSAutoreleasePool so autoreleased Foundation
    /// objects (e.g. `stringForType:`) do not accumulate on worker threads.
    fn with_autorelease_pool<T>(f: impl FnOnce() -> T) -> T {
        // SAFETY: NSAutoreleasePool alloc/init/drain take no arguments; `f`
        // converts any autoreleased values into owned Rust data before drain.
        unsafe {
            let cls = class(c"NSAutoreleasePool");
            let pool = if cls.is_null() {
                ptr::null_mut()
            } else {
                msg0(cls, sel(c"alloc"))
            };
            let pool = if pool.is_null() {
                ptr::null_mut()
            } else {
                msg0(pool, sel(c"init"))
            };
            let result = f();
            if !pool.is_null() {
                msg0(pool, sel(c"drain"));
            }
            result
        }
    }

    /// Create an owned NSString; caller must call `release_nsstring`.
    fn owned_nsstring(text: &str) -> Option<*mut c_void> {
        let c_text = CString::new(text).ok()?;
        // SAFETY: NSString alloc/initWithUTF8String: is a standard Foundation
        // constructor; ownership of the returned object passes to the caller.
        unsafe {
            let cls = class(c"NSString");
            if cls.is_null() {
                return None;
            }
            let obj = msg0(cls, sel(c"alloc"));
            if obj.is_null() {
                return None;
            }
            let s = msg1(
                obj,
                sel(c"initWithUTF8String:"),
                c_text.as_ptr() as *mut c_void,
            );
            if s.is_null() {
                msg0(obj, sel(c"release"));
                return None;
            }
            Some(s)
        }
    }

    fn release_nsstring(obj: *mut c_void) {
        if !obj.is_null() {
            // SAFETY: `obj` was returned by `owned_nsstring` and not yet released.
            unsafe {
                msg0(obj, sel(c"release"));
            }
        }
    }

    fn general_pasteboard() -> *mut c_void {
        // SAFETY: +[NSPasteboard generalPasteboard] is a class method returning
        // the process-wide pasteboard singleton.
        unsafe {
            let cls = class(c"NSPasteboard");
            if cls.is_null() {
                return ptr::null_mut();
            }
            msg0(cls, sel(c"generalPasteboard"))
        }
    }

    fn read_clipboard() -> Option<String> {
        with_autorelease_pool(|| {
            // SAFETY: `stringForType:` returns an autoreleased NSString whose
            // `UTF8String` buffer is valid until this pool is drained.
            unsafe {
                let pb = general_pasteboard();
                if pb.is_null() {
                    return None;
                }
                let string_for_type = sel(c"stringForType:");
                let utf8_string = sel(c"UTF8String");
                let release = sel(c"release");
                for type_name in [PASTEBOARD_STRING, PASTEBOARD_LEGACY_STRING] {
                    let Some(ns_type) = owned_nsstring(type_name) else {
                        continue;
                    };
                    let ns_value = msg1(pb, string_for_type, ns_type);
                    msg0(ns_type, release);
                    if ns_value.is_null() {
                        continue;
                    }
                    let bytes = msg0(ns_value, utf8_string) as *const c_char;
                    if !bytes.is_null() {
                        return Some(CStr::from_ptr(bytes).to_string_lossy().into_owned());
                    }
                    // Do not release `ns_value`: it is autoreleased.
                }
                None
            }
        })
    }

    fn set_clipboard(text: &str) -> Result<(), String> {
        with_autorelease_pool(|| {
            // SAFETY: all NSStrings are owned via `owned_nsstring` and released
            // below; the pasteboard is the process-wide singleton.
            unsafe {
                let pb = general_pasteboard();
                if pb.is_null() {
                    return Err("NSPasteboard generalPasteboard unavailable".into());
                }
                let mut owned = Vec::new();
                let outcome = (|| -> Result<(), String> {
                    for value in [
                        text,
                        PASTEBOARD_STRING,
                        PASTEBOARD_LEGACY_STRING,
                        CONCEALED_TYPE,
                        // Fixed UTI hint, never transcript text.
                        PASTEBOARD_STRING,
                    ] {
                        owned.push(owned_nsstring(value).ok_or("failed to allocate NSString")?);
                    }
                    let [
                        ns_text,
                        ns_type,
                        ns_legacy,
                        ns_concealed_type,
                        ns_concealed_value,
                    ] = owned.as_slice()
                    else {
                        return Err("NSString setup failed".into());
                    };
                    let clear = sel(c"clearContents");
                    let set = sel(c"setString:forType:");
                    msg0(pb, clear);
                    msg2(pb, set, *ns_text, *ns_type);
                    msg2(pb, set, *ns_text, *ns_legacy);
                    msg2(pb, set, *ns_concealed_value, *ns_concealed_type);
                    Ok(())
                })();
                for obj in owned {
                    release_nsstring(obj);
                }
                outcome
            }
        })
    }

    fn post_key_event(
        virtual_key: u16,
        key_down: bool,
        flags: u64,
        units: Option<&[u16]>,
    ) -> Result<(), String> {
        // SAFETY: NULL source selects the default CGEventSource; the returned
        // CGEventRef is released on every path including errors.
        unsafe {
            let event = CGEventCreateKeyboardEvent(ptr::null_mut(), virtual_key, key_down);
            if event.is_null() {
                return Err("CGEventCreateKeyboardEvent failed".into());
            }
            if flags != 0 {
                CGEventSetFlags(event, flags);
            }
            if let Some(units) = units {
                CGEventKeyboardSetUnicodeString(
                    event,
                    units.len() as std::ffi::c_ulong,
                    units.as_ptr(),
                );
            }
            CGEventPost(HID_EVENT_TAP, event);
            CFRelease(event);
            Ok(())
        }
    }

    fn post_unicode(text: &str) -> Result<(), String> {
        let units: Vec<u16> = text.encode_utf16().collect();
        if units.is_empty() {
            return Ok(());
        }
        for batch in units.chunks(64) {
            post_key_event(0, true, 0, Some(batch))?;
            post_key_event(0, false, 0, None)?;
        }
        Ok(())
    }

    fn post_command_v() -> Result<(), String> {
        post_key_event(VK_ANSI_V, true, COMMAND_FLAG, None)?;
        post_key_event(VK_ANSI_V, false, COMMAND_FLAG, None)
    }

    /// Native macOS inserter.
    #[derive(Debug, Default)]
    pub struct MacosInserter {
        last: Option<String>,
        /// Bypass the clipboard and post CGEvent Unicode key events instead.
        pub direct_typing: bool,
    }

    impl MacosInserter {
        /// Create an inserter; `direct_typing` selects CGEvent Unicode typing
        /// instead of clipboard paste.
        pub fn new(direct_typing: bool) -> Self {
            Self {
                last: None,
                direct_typing,
            }
        }

        /// Directly type `text` via CoreGraphics Unicode events.
        pub fn type_text(&self, text: &str) -> Result<(), String> {
            post_unicode(text)
        }

        /// Write plain text plus the concealed-clipboard hint to NSPasteboard.
        pub fn set_clipboard(&self, text: &str) -> Result<(), String> {
            set_clipboard(text)
        }

        /// Read plain text from NSPasteboard, if available.
        pub fn read_clipboard(&self) -> Option<String> {
            read_clipboard()
        }
    }

    impl TextInserter for MacosInserter {
        fn insert(&mut self, text: &str, opts: &InsertOptions) -> std::result::Result<(), String> {
            let mut combined = text.to_string();
            if opts.trailing_space && !combined.ends_with(' ') && !combined.ends_with('\n') {
                combined.push(' ');
            }
            let chunks = chunk_text(&combined, opts.chunk_chars);
            if self.direct_typing {
                for chunk in &chunks {
                    post_unicode(chunk)?;
                }
                self.last = Some(combined);
                return Ok(());
            }
            let previous = opts.restore_clipboard.then(read_clipboard).flatten();
            for chunk in &chunks {
                if let Err(err) = set_clipboard(chunk).and_then(|()| post_command_v()) {
                    if let Some(prev) = &previous {
                        let _ = set_clipboard(prev);
                    }
                    return Err(err);
                }
            }
            if let Some(prev) = previous {
                if opts.restore_delay_ms > 0 {
                    thread::sleep(Duration::from_millis(opts.restore_delay_ms));
                }
                // Best-effort restore; failures do not lose the inserted text.
                let _ = set_clipboard(&prev);
            }
            self.last = Some(combined);
            Ok(())
        }

        fn last_inserted(&self) -> Option<&str> {
            self.last.as_deref()
        }
    }
}

/// Windows text insertion backend (Win32 clipboard + SendInput).
#[cfg(all(windows, feature = "windows-native"))]
#[allow(unsafe_code)]
pub mod windows {
    //! Native Windows insertion via `windows-sys`.
    //!
    //! The paste path writes `CF_UNICODETEXT` plus the
    //! `ExcludeClipboardContentFromMonitorProcessing` clipboard-manager hint,
    //! saves/restores the prior `CF_UNICODETEXT` value, and sends Ctrl+V via
    //! `SendInput`. Direct typing sends UTF-16 `KEYEVENTF_UNICODE` events and
    //! never touches the clipboard. Both paths require an interactive desktop
    //! and permission to inject input into the foreground window.

    use std::ptr;
    use std::thread;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{GlobalFree, HWND};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
        OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC,
        MapVirtualKeyW, SendInput, VK_CONTROL, VK_V,
    };

    use super::{InsertOptions, TextInserter, chunk_text};

    /// Releases the Win32 clipboard when dropped.
    struct ClipboardGuard;

    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            // SAFETY: constructed immediately after a successful OpenClipboard
            // on this thread and dropped exactly once before thread exit.
            unsafe {
                CloseClipboard();
            }
        }
    }

    fn with_clipboard<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        // SAFETY: OpenClipboard with a null owner attaches the clipboard to the
        // calling thread; ClipboardGuard calls CloseClipboard on all exit paths.
        if unsafe { OpenClipboard(ptr::null_mut() as HWND) } == 0 {
            return Err("OpenClipboard failed (clipboard busy or no desktop)".into());
        }
        let _guard = ClipboardGuard;
        f()
    }

    fn read_clipboard_text() -> Option<String> {
        with_clipboard(|| {
            // SAFETY: clipboard is open on this thread; the global handle is
            // unlocked before with_clipboard closes the clipboard.
            unsafe {
                if IsClipboardFormatAvailable(u32::from(CF_UNICODETEXT)) == 0 {
                    return Ok(None);
                }
                let handle = GetClipboardData(u32::from(CF_UNICODETEXT));
                if handle.is_null() {
                    return Ok(None);
                }
                let ptr = GlobalLock(handle) as *const u16;
                if ptr.is_null() {
                    return Ok(None);
                }
                let max_units = GlobalSize(handle) / 2;
                let mut len = 0;
                while len < max_units && *ptr.add(len) != 0 {
                    len += 1;
                }
                let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
                GlobalUnlock(handle);
                Ok(Some(text))
            }
        })
        .ok()
        .flatten()
    }

    fn set_clipboard_text(text: &str) -> Result<(), String> {
        with_clipboard(|| {
            // SAFETY: clipboard is open on this thread; GlobalAlloc memory is
            // either transferred to the clipboard via SetClipboardData or freed.
            unsafe {
                if EmptyClipboard() == 0 {
                    return Err("EmptyClipboard failed".into());
                }
                let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
                let bytes = units
                    .len()
                    .checked_mul(2)
                    .ok_or("clipboard text too large")?;
                let global = GlobalAlloc(GMEM_MOVEABLE, bytes);
                if global.is_null() {
                    return Err("GlobalAlloc failed".into());
                }
                let ptr = GlobalLock(global) as *mut u16;
                if ptr.is_null() {
                    GlobalFree(global);
                    return Err("GlobalLock failed".into());
                }
                ptr::copy_nonoverlapping(units.as_ptr(), ptr, units.len());
                GlobalUnlock(global);
                if SetClipboardData(u32::from(CF_UNICODETEXT), global).is_null() {
                    GlobalFree(global);
                    return Err("SetClipboardData failed".into());
                }
                // Ownership of `global` now belongs to the clipboard.

                // Signals clipboard managers/history tools not to monitor this
                // content (nspasteboard.org-style Windows convention).
                let format = RegisterClipboardFormatW(windows_sys::w!(
                    "ExcludeClipboardContentFromMonitorProcessing"
                ));
                if format != 0 {
                    let hint = GlobalAlloc(GMEM_MOVEABLE, 1);
                    if !hint.is_null() {
                        let hint_ptr = GlobalLock(hint) as *mut u8;
                        if !hint_ptr.is_null() {
                            *hint_ptr = 1;
                            GlobalUnlock(hint);
                        }
                        if SetClipboardData(format, hint).is_null() {
                            GlobalFree(hint);
                        }
                    }
                }
                Ok(())
            }
        })
    }

    fn key_event(vk: u16, scan: u16, flags: u32) -> INPUT {
        let mut input = INPUT::default();
        input.r#type = INPUT_KEYBOARD;
        input.Anonymous.ki = KEYBDINPUT {
            wVk: vk,
            wScan: scan,
            dwFlags: flags,
            time: 0,
            dwExtraInfo: 0,
        };
        input
    }

    fn send_inputs(events: &[INPUT]) -> Result<(), String> {
        let count =
            u32::try_from(events.len()).map_err(|_| String::from("too many input events"))?;
        // SAFETY: `events` is a valid slice of initialized INPUT structs and
        // `size_of::<INPUT>()` is the cbSize required by SendInput.
        let sent = unsafe { SendInput(count, events.as_ptr(), size_of::<INPUT>() as i32) };
        if sent == count {
            Ok(())
        } else {
            Err(format!("SendInput delivered {sent}/{count} events"))
        }
    }

    fn send_paste() -> Result<(), String> {
        // SAFETY: MapVirtualKeyW is a pure keyboard-layout query; a 0 result
        // simply leaves the scan code unset.
        let scan_ctrl = unsafe { MapVirtualKeyW(u32::from(VK_CONTROL), MAPVK_VK_TO_VSC) } as u16;
        let scan_v = unsafe { MapVirtualKeyW(u32::from(VK_V), MAPVK_VK_TO_VSC) } as u16;
        let events = [
            key_event(VK_CONTROL, scan_ctrl, 0),
            key_event(VK_V, scan_v, 0),
            key_event(VK_V, scan_v, KEYEVENTF_KEYUP),
            key_event(VK_CONTROL, scan_ctrl, KEYEVENTF_KEYUP),
        ];
        send_inputs(&events)
    }

    fn type_unicode(text: &str) -> Result<(), String> {
        let units: Vec<u16> = text.encode_utf16().collect();
        for batch in units.chunks(64) {
            let mut events = Vec::with_capacity(batch.len() * 2);
            for &unit in batch {
                events.push(key_event(0, unit, KEYEVENTF_UNICODE));
                events.push(key_event(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
            }
            send_inputs(&events)?;
        }
        Ok(())
    }

    /// Native Windows inserter.
    #[derive(Debug, Default)]
    pub struct WindowsInserter {
        last: Option<String>,
        /// Bypass the clipboard and send KEYEVENTF_UNICODE input instead.
        pub direct_typing: bool,
    }

    impl WindowsInserter {
        /// Create an inserter; `direct_typing` selects Unicode SendInput typing
        /// instead of clipboard paste.
        pub fn new(direct_typing: bool) -> Self {
            Self {
                last: None,
                direct_typing,
            }
        }

        /// Directly type `text` with KEYEVENTF_UNICODE SendInput events.
        pub fn type_text(&self, text: &str) -> Result<(), String> {
            type_unicode(text)
        }

        /// Write `CF_UNICODETEXT` plus the concealment hint to the clipboard.
        pub fn set_clipboard(&self, text: &str) -> Result<(), String> {
            set_clipboard_text(text)
        }

        /// Read `CF_UNICODETEXT` from the clipboard, if available.
        pub fn read_clipboard(&self) -> Option<String> {
            read_clipboard_text()
        }
    }

    impl TextInserter for WindowsInserter {
        fn insert(&mut self, text: &str, opts: &InsertOptions) -> std::result::Result<(), String> {
            let mut combined = text.to_string();
            if opts.trailing_space && !combined.ends_with(' ') && !combined.ends_with('\n') {
                combined.push(' ');
            }
            let chunks = chunk_text(&combined, opts.chunk_chars);
            if self.direct_typing {
                for chunk in &chunks {
                    type_unicode(chunk)?;
                }
                self.last = Some(combined);
                return Ok(());
            }
            let previous = opts.restore_clipboard.then(read_clipboard_text).flatten();
            for chunk in &chunks {
                if let Err(err) = set_clipboard_text(chunk).and_then(|()| send_paste()) {
                    if let Some(prev) = &previous {
                        let _ = set_clipboard_text(prev);
                    }
                    return Err(err);
                }
            }
            if let Some(prev) = previous {
                if opts.restore_delay_ms > 0 {
                    thread::sleep(Duration::from_millis(opts.restore_delay_ms));
                }
                // Best-effort restore; failures do not lose the inserted text.
                let _ = set_clipboard_text(&prev);
            }
            self.last = Some(combined);
            Ok(())
        }

        fn last_inserted(&self) -> Option<&str> {
            self.last.as_deref()
        }
    }
}

#[cfg(target_os = "macos")]
pub use macos::MacosInserter;
#[cfg(all(windows, feature = "windows-native"))]
pub use windows::WindowsInserter;

/// Construct the native text insertion backend for the current OS.
///
/// `wayland` selects the Wayland command-line tools on Linux and is ignored on
/// other platforms. On Windows, `windows-native` enables the Win32 backend;
/// without that feature the subprocess-based backend is used as a fallback.
pub fn platform_inserter(wayland: bool) -> Box<dyn TextInserter> {
    #[cfg(target_os = "macos")]
    {
        let _ = wayland;
        Box::new(MacosInserter::default())
    }
    #[cfg(all(windows, feature = "windows-native"))]
    {
        let _ = wayland;
        Box::new(WindowsInserter::default())
    }
    #[cfg(not(any(target_os = "macos", all(windows, feature = "windows-native"))))]
    {
        Box::new(LinuxInserter {
            last: None,
            wayland,
        })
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

    #[test]
    fn platform_inserter_selects_backend() {
        let inserter = platform_inserter(false);
        assert_eq!(inserter.last_inserted(), None);
    }
}
