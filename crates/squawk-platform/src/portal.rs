//! XDG GlobalShortcuts portal backend for Wayland.
//!
//! Compiled only with the `wayland-portal` feature. Uses `zbus` exclusively on
//! the local session bus: no TCP, no HTTP, no telemetry, no audio or transcript
//! text in diagnostics. A compositor that does not implement the GlobalShortcuts
//! portal returns [`PortalError::Unavailable`], and callers should fall back to
//! binding `squawk --toggle` in the compositor's own shortcut settings.

#![cfg(feature = "wayland-portal")]

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::task::{Context, Poll, Wake, Waker};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use zbus::export::futures_core::Stream;
use zbus::message::Message;
use zbus::proxy::SignalStream;
use zbus::{Connection, OwnedObjectPath, Proxy, Variant, zvariant::OwnedValue};

use crate::hotkeys::{HotkeyEvent, HotkeyMode, Hotkeys};

const PORTAL_DEST: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const PORTAL_IFACE: &str = "org.freedesktop.portal.GlobalShortcuts";
const REQUEST_IFACE: &str = "org.freedesktop.portal.Request";
const REQUEST_PREFIX: &str = "/org/freedesktop/portal/desktop/request/";
const SHORTCUT_ID: &str = "squawk";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Error returned while connecting to or binding the GlobalShortcuts portal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortalError {
    /// Session bus, portal service, or GlobalShortcuts interface is unavailable.
    Unavailable(String),
    /// The portal replied with an unexpected or malformed message.
    Protocol(String),
}

impl fmt::Display for PortalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(detail) => write!(f, "GlobalShortcuts portal unavailable: {detail}"),
            Self::Protocol(detail) => write!(f, "GlobalShortcuts portal protocol error: {detail}"),
        }
    }
}

impl std::error::Error for PortalError {}

/// The XDG GlobalShortcuts portal as a [`Hotkeys`] backend.
///
/// Create with [`PortalHotkeys::connect`], then call [`Hotkeys::register`] with
/// the configured chord (an XDG Shortcuts trigger such as `"<Primary><Alt>Space"`).
/// `Activated` / `Deactivated` signals are translated into [`HotkeyEvent`]s on a
/// background thread; [`Hotkeys::next_event`] drains that queue without blocking.
pub struct PortalHotkeys {
    conn: Connection,
    mode: HotkeyMode,
    events: Receiver<HotkeyEvent>,
    sender: Sender<HotkeyEvent>,
    bound: bool,
}

impl fmt::Debug for PortalHotkeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PortalHotkeys")
            .field("mode", &self.mode)
            .field("bound", &self.bound)
            .finish_non_exhaustive()
    }
}

impl PortalHotkeys {
    /// Connect to the local session bus and verify that the GlobalShortcuts
    /// portal is present, in hold-to-talk mode.
    pub fn connect() -> Result<Self, PortalError> {
        Self::with_mode(HotkeyMode::Hold)
    }

    /// Connect to the local session bus for the given `mode`.
    ///
    /// In [`HotkeyMode::Hold`], `Activated` maps to [`HotkeyEvent::Press`] and
    /// `Deactivated` maps to [`HotkeyEvent::Release`]. In toggle/hands-free
    /// modes, `Activated` maps to [`HotkeyEvent::Toggle`] and `Deactivated` is
    /// ignored.
    pub fn with_mode(mode: HotkeyMode) -> Result<Self, PortalError> {
        let conn = block_on(Connection::session())
            .map_err(|e| PortalError::Unavailable(format!("session bus connection failed: {e}")))?;
        let portal = block_on(proxy_for(&conn, PORTAL_PATH.to_owned(), PORTAL_IFACE))
            .map_err(|e| PortalError::Unavailable(format!("portal proxy failed: {e}")))?;
        let version: u32 = block_on(portal.get_property("version")).map_err(|e| {
            PortalError::Unavailable(format!("GlobalShortcuts interface not found: {e}"))
        })?;
        if version == 0 {
            return Err(PortalError::Unavailable(
                "GlobalShortcuts portal version is 0".into(),
            ));
        }
        let (sender, events) = mpsc::channel();
        Ok(Self {
            conn,
            mode,
            events,
            sender,
            bound: false,
        })
    }

    /// Whether `BindShortcuts` has completed successfully.
    pub fn is_bound(&self) -> bool {
        self.bound
    }
}

impl Hotkeys for PortalHotkeys {
    fn next_event(&mut self) -> Option<HotkeyEvent> {
        self.events.try_recv().ok()
    }

    fn register(&mut self, chord: &str) -> Result<(), String> {
        if self.bound {
            return Err("portal shortcuts are already bound for this session".into());
        }
        if chord.trim().is_empty() {
            return Err("empty shortcut chord".into());
        }
        let (ready_tx, ready_rx) = mpsc::channel();
        let conn = self.conn.clone();
        let chord = chord.to_owned();
        let tx = self.sender.clone();
        let mode = self.mode;
        thread::Builder::new()
            .name("squawk-portal".into())
            .spawn(move || {
                let outcome = block_on(run_portal_session(conn, chord, mode, tx));
                let _ = ready_tx.send(outcome);
            })
            .map_err(|e| format!("cannot start portal listener thread: {e}"))?;
        match ready_rx.recv_timeout(REQUEST_TIMEOUT) {
            Ok(Ok(())) => {
                self.bound = true;
                Ok(())
            }
            Ok(Err(e)) => Err(e.to_string()),
            Err(_) => Err("timed out registering shortcuts with the portal".into()),
        }
    }
}

/// Drive the portal session on a dedicated thread until the connection closes.
///
/// Sends `Ok(())` on `ready` only after `BindShortcuts` has succeeded, so the
/// caller's `register` reports real portal errors instead of silently failing.
async fn run_portal_session(
    conn: Connection,
    chord: String,
    mode: HotkeyMode,
    tx: Sender<HotkeyEvent>,
) -> Result<(), PortalError> {
    let portal = proxy_for(&conn, PORTAL_PATH.to_owned(), PORTAL_IFACE).await?;
    let sender_token = sender_token(
        conn.unique_name()
            .ok_or_else(|| PortalError::Protocol("session bus has no unique name".into()))?
            .as_str(),
    );

    // CreateSession returns a Request whose Response carries `session_handle` (as `s`).
    let create_token = make_token("create");
    let create_path = request_path(&sender_token, &create_token);
    let mut create_response = request_proxy(&conn, &create_path)
        .await?
        .receive_signal("Response")
        .await
        .map_err(|e| PortalError::Unavailable(format!("cannot listen for CreateSession: {e}")))?;
    let mut options = HashMap::new();
    options.insert("handle_token".to_owned(), str_variant(create_token));
    let reply = portal
        .call_method("CreateSession", &(options,))
        .await
        .map_err(|e| PortalError::Unavailable(format!("CreateSession failed: {e}")))?;
    let (handle,): (OwnedObjectPath,) = reply
        .body()
        .deserialize()
        .map_err(|e| PortalError::Protocol(format!("invalid CreateSession reply: {e}")))?;
    if handle.as_str() != create_path {
        create_response = request_proxy(&conn, handle.as_str())
            .await?
            .receive_signal("Response")
            .await
            .map_err(|e| {
                PortalError::Unavailable(format!("cannot listen for portal response: {e}"))
            })?;
    }
    let msg = await_response(&mut create_response, "CreateSession").await?;
    let (code, results) = parse_response(&msg, "CreateSession")?;
    check_response_code(code, "CreateSession")?;
    let session_handle = results
        .get("session_handle")
        .ok_or_else(|| PortalError::Protocol("CreateSession response lacks session_handle".into()))?
        .clone();
    let session_handle = String::try_from(session_handle)
        .map_err(|e| PortalError::Protocol(format!("session_handle is not a string: {e}")))?;
    if !session_handle.starts_with('/') {
        return Err(PortalError::Protocol(format!(
            "invalid session_handle: {session_handle}"
        )));
    }

    // Subscribe before BindShortcuts to avoid missing an early Activated signal.
    // Backends emit on either the session object or the portal root object.
    let mut session_signals = proxy_for(&conn, session_handle.clone(), PORTAL_IFACE)
        .await?
        .receive_all_signals()
        .await
        .map_err(|e| PortalError::Unavailable(format!("cannot listen on session object: {e}")))?;
    let mut root_signals = proxy_for(&conn, PORTAL_PATH.to_owned(), PORTAL_IFACE)
        .await?
        .receive_all_signals()
        .await
        .map_err(|e| PortalError::Unavailable(format!("cannot listen on portal object: {e}")))?;

    // BindShortcuts returns a Request whose Response carries the bound shortcut ids.
    let bind_token = make_token("bind");
    let bind_path = request_path(&sender_token, &bind_token);
    let mut bind_response = request_proxy(&conn, &bind_path)
        .await?
        .receive_signal("Response")
        .await
        .map_err(|e| PortalError::Unavailable(format!("cannot listen for BindShortcuts: {e}")))?;
    let mut bind_options = HashMap::new();
    bind_options.insert("handle_token".to_owned(), str_variant(bind_token));
    let mut shortcut = HashMap::new();
    shortcut.insert(
        "description".to_owned(),
        str_variant("Squawk voice dictation".to_owned()),
    );
    shortcut.insert("preferred_trigger".to_owned(), str_variant(chord));
    let shortcuts: Vec<(String, HashMap<String, Variant<'static>>)> =
        vec![(SHORTCUT_ID.to_owned(), shortcut)];
    let reply = portal
        .call_method(
            "BindShortcuts",
            &(&session_handle, &shortcuts, "", &bind_options),
        )
        .await
        .map_err(|e| PortalError::Unavailable(format!("BindShortcuts failed: {e}")))?;
    let (handle,): (OwnedObjectPath,) = reply
        .body()
        .deserialize()
        .map_err(|e| PortalError::Protocol(format!("invalid BindShortcuts reply: {e}")))?;
    if handle.as_str() != bind_path {
        bind_response = request_proxy(&conn, handle.as_str())
            .await?
            .receive_signal("Response")
            .await
            .map_err(|e| {
                PortalError::Unavailable(format!("cannot listen for portal response: {e}"))
            })?;
    }
    let msg = await_response(&mut bind_response, "BindShortcuts").await?;
    let (code, results) = parse_response(&msg, "BindShortcuts")?;
    check_response_code(code, "BindShortcuts")?;
    if let Some(bound) = results.get("shortcuts") {
        let bound = Vec::<(String, HashMap<String, OwnedValue>)>::try_from(bound.clone())
            .map_err(|e| PortalError::Protocol(format!("invalid bound shortcuts: {e}")))?;
        if !bound.iter().any(|(id, _)| id == SHORTCUT_ID) {
            return Err(PortalError::Unavailable(
                "portal did not bind the Squawk shortcut; check compositor portal support".into(),
            ));
        }
    }

    loop {
        let Some(msg) = next_portal_signal(&mut session_signals, &mut root_signals).await else {
            break;
        };
        if let Some(event) = decode_signal(&msg, SHORTCUT_ID, mode) {
            if tx.send(event).is_err() {
                break;
            }
        }
    }
    Ok(())
}

async fn proxy_for(
    conn: &Connection,
    path: String,
    interface: &'static str,
) -> Result<Proxy<'static>, PortalError> {
    Proxy::new_owned(conn.clone(), PORTAL_DEST, path, interface)
        .await
        .map_err(|e| PortalError::Protocol(format!("cannot create proxy: {e}")))
}

async fn request_proxy(conn: &Connection, path: &str) -> Result<Proxy<'static>, PortalError> {
    proxy_for(conn, path.to_owned(), REQUEST_IFACE).await
}

fn str_variant(value: String) -> Variant<'static> {
    Variant::from(value)
}

/// Convert a D-Bus unique name (`:1.42`) into a portal sender token (`1_42`).
fn sender_token(unique_name: &str) -> String {
    unique_name
        .strip_prefix(':')
        .unwrap_or(unique_name)
        .replace('.', "_")
        .replace(':', "_")
}

/// Predict the Request object path advertised by xdg-desktop-portal >= 0.9.
fn request_path(sender_token: &str, handle_token: &str) -> String {
    format!("{REQUEST_PREFIX}{sender_token}/{handle_token}")
}

static TOKEN_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Token is a valid D-Bus object path element and unique across calls/processes.
fn make_token(prefix: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("squawk_{prefix}_{}_{nanos}_{seq}", std::process::id())
}

/// Map a `org.freedesktop.portal.Request::Response` code to a portal error.
fn check_response_code(code: u32, method: &str) -> Result<(), PortalError> {
    match code {
        0 => Ok(()),
        1 => Err(PortalError::Unavailable(format!(
            "{method} cancelled by user"
        ))),
        2 => Err(PortalError::Unavailable(format!(
            "{method} rejected by portal"
        ))),
        other => Err(PortalError::Protocol(format!(
            "{method} returned unknown response code {other}"
        ))),
    }
}

/// Pure signal-to-event mapping, unit-testable without a D-Bus daemon.
fn map_signal(
    member: &str,
    expected_id: &str,
    shortcut_id: &str,
    mode: HotkeyMode,
) -> Option<HotkeyEvent> {
    if shortcut_id != expected_id {
        return None;
    }
    match member {
        "Activated" => Some(match mode {
            HotkeyMode::Hold => HotkeyEvent::Press,
            HotkeyMode::Toggle | HotkeyMode::HandsFree => HotkeyEvent::Toggle,
        }),
        "Deactivated" if mode == HotkeyMode::Hold => Some(HotkeyEvent::Release),
        _ => None,
    }
}

/// Decode an `Activated` / `Deactivated` signal body `(o, s, t, a{sv})`.
fn decode_signal(msg: &Message, expected_id: &str, mode: HotkeyMode) -> Option<HotkeyEvent> {
    let header = msg.header();
    if header.interface().map(|i| i.as_str()) != Some(PORTAL_IFACE) {
        return None;
    }
    let member = header.member()?.as_str();
    let (_session, shortcut_id, _timestamp, _options): (
        OwnedObjectPath,
        String,
        u64,
        HashMap<String, Variant<'_>>,
    ) = msg.body().deserialize().ok()?;
    map_signal(member, expected_id, &shortcut_id, mode)
}

/// Poll two signal streams without additional runtime dependencies.
async fn next_portal_signal(
    first: &mut SignalStream<'_>,
    second: &mut SignalStream<'_>,
) -> Option<Message> {
    std::future::poll_fn(|cx| match Pin::new(&mut *first).poll_next(cx) {
        Poll::Ready(msg) => Poll::Ready(msg),
        Poll::Pending => Pin::new(&mut *second).poll_next(cx),
    })
    .await
}

async fn await_response(
    stream: &mut SignalStream<'_>,
    method: &str,
) -> Result<Message, PortalError> {
    let mut timeout = Timeout::new(REQUEST_TIMEOUT);
    std::future::poll_fn(|cx| match Pin::new(&mut *stream).poll_next(cx) {
        Poll::Ready(msg) => Poll::Ready(msg),
        Poll::Pending => match Pin::new(&mut timeout).poll(cx) {
            Poll::Ready(()) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        },
    })
    .await
    .ok_or_else(|| PortalError::Unavailable(format!("timed out waiting for {method} response")))
}

fn parse_response(
    msg: &Message,
    method: &str,
) -> Result<(u32, HashMap<String, OwnedValue>), PortalError> {
    msg.body()
        .deserialize()
        .map_err(|e| PortalError::Protocol(format!("invalid {method} response: {e}")))
}

/// Minimal timer future driven by a waker, avoiding a runtime dependency.
struct Timeout {
    duration: Duration,
    started: Option<Instant>,
    armed: bool,
}

impl Timeout {
    fn new(duration: Duration) -> Self {
        Self {
            duration,
            started: None,
            armed: false,
        }
    }
}

impl Future for Timeout {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let start = *self.started.get_or_insert_with(Instant::now);
        if start.elapsed() >= self.duration {
            return Poll::Ready(());
        }
        if !self.armed {
            self.armed = true;
            let waker = cx.waker().clone();
            let remaining = self.duration.saturating_sub(start.elapsed());
            thread::Builder::new()
                .name("squawk-portal-timeout".into())
                .spawn(move || {
                    thread::sleep(remaining);
                    waker.wake();
                })
                .ok();
        }
        Poll::Pending
    }
}

/// Drive a future to completion on the current thread using a park/unpark waker.
fn block_on<F: Future>(future: F) -> F::Output {
    struct ParkWaker(thread::Thread);

    impl Wake for ParkWaker {
        fn wake(self: std::sync::Arc<Self>) {
            self.0.unpark();
        }

        fn wake_by_ref(self: &std::sync::Arc<Self>) {
            self.0.unpark();
        }
    }

    let waker = Waker::from(std::sync::Arc::new(ParkWaker(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => return output,
            Poll::Pending => thread::park(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sender_token_matches_portal_convention() {
        assert_eq!(sender_token(":1.42"), "1_42");
        assert_eq!(sender_token(":1.42.3"), "1_42_3");
        assert_eq!(sender_token("1_42"), "1_42");
    }

    #[test]
    fn request_path_is_predictable() {
        assert_eq!(
            request_path("1_42", "squawk_create_1"),
            "/org/freedesktop/portal/desktop/request/1_42/squawk_create_1"
        );
    }

    #[test]
    fn tokens_are_valid_path_elements() {
        let token = make_token("bind");
        assert!(token.starts_with("squawk_bind_"));
        assert!(token.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
    }

    #[test]
    fn signal_mapping_respects_mode_and_shortcut_id() {
        assert_eq!(
            map_signal("Activated", SHORTCUT_ID, SHORTCUT_ID, HotkeyMode::Hold),
            Some(HotkeyEvent::Press)
        );
        assert_eq!(
            map_signal("Deactivated", SHORTCUT_ID, SHORTCUT_ID, HotkeyMode::Hold),
            Some(HotkeyEvent::Release)
        );
        assert_eq!(
            map_signal("Activated", SHORTCUT_ID, SHORTCUT_ID, HotkeyMode::Toggle),
            Some(HotkeyEvent::Toggle)
        );
        assert_eq!(
            map_signal("Deactivated", SHORTCUT_ID, SHORTCUT_ID, HotkeyMode::Toggle),
            None
        );
        assert_eq!(
            map_signal("Activated", SHORTCUT_ID, "other", HotkeyMode::Hold),
            None
        );
        assert_eq!(
            map_signal(
                "ShortcutsChanged",
                SHORTCUT_ID,
                SHORTCUT_ID,
                HotkeyMode::Hold
            ),
            None
        );
    }

    #[test]
    fn response_codes_are_interpreted() {
        assert!(check_response_code(0, "CreateSession").is_ok());
        assert!(matches!(
            check_response_code(1, "CreateSession"),
            Err(PortalError::Unavailable(_))
        ));
        assert!(matches!(
            check_response_code(2, "BindShortcuts"),
            Err(PortalError::Unavailable(_))
        ));
        assert!(matches!(
            check_response_code(99, "BindShortcuts"),
            Err(PortalError::Protocol(_))
        ));
    }
}
