//! A blocking secure WebSocket over WinHTTP for the two known realtime endpoints
//! ([`Endpoint::openai`], [`Endpoint::qwen`]); nothing else can be reached through it.
//!
//! * TLS on port 443 with the system's defaults: certificate checks and protocol versions are not touched.
//! * Redirects are never followed (policy and feature both off), so the key goes only to the known host; a redirect
//!   answer fails the connect. Cookies and automatic Windows authentication are off, so no local credential is sent.
//! * The key is sent only in the upgrade's `Authorization` header and the header buffer is overwritten after.
//! * WinHTTP uses per-operation timeouts. Messages must be bounded, strict UTF-8 text.
//! * Faults are kinds only: no system error, response text or key is kept or logged. Nothing is retried.
//!
//! One reader thread owns the receives so [`Transport::recv`] can honour its deadline; WinHTTP allows one send and
//! one receive outstanding at once on a WebSocket handle.
#![cfg(windows)]

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use windows_sys::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts, WinHttpWebSocketCompleteUpgrade, WinHttpWebSocketReceive,
    WinHttpWebSocketSend, WinHttpWebSocketShutdown, WINHTTP_ACCESS_TYPE_NO_PROXY as ACCESS_TYPE_NO_PROXY,
    WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH as AUTOLOGON_SECURITY_LEVEL_HIGH,
    WINHTTP_DISABLE_AUTHENTICATION as DISABLE_AUTHENTICATION, WINHTTP_DISABLE_COOKIES as DISABLE_COOKIES,
    WINHTTP_DISABLE_REDIRECTS as DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE as FLAG_SECURE,
    WINHTTP_OPTION_AUTOLOGON_POLICY as OPTION_AUTOLOGON_POLICY,
    WINHTTP_OPTION_DISABLE_FEATURE as OPTION_DISABLE_FEATURE, WINHTTP_OPTION_REDIRECT_POLICY as OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_NEVER as REDIRECT_POLICY_NEVER,
    WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET as OPTION_UPGRADE_TO_WEB_SOCKET,
    WINHTTP_QUERY_FLAG_NUMBER as QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE as QUERY_STATUS_CODE,
    WINHTTP_WEB_SOCKET_BINARY_FRAGMENT_BUFFER_TYPE as BINARY_FRAGMENT,
    WINHTTP_WEB_SOCKET_BINARY_MESSAGE_BUFFER_TYPE as BINARY_MESSAGE, WINHTTP_WEB_SOCKET_BUFFER_TYPE,
    WINHTTP_WEB_SOCKET_CLOSE_BUFFER_TYPE as CLOSE, WINHTTP_WEB_SOCKET_SUCCESS_CLOSE_STATUS,
    WINHTTP_WEB_SOCKET_UTF8_FRAGMENT_BUFFER_TYPE as UTF8_FRAGMENT,
    WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE as UTF8_MESSAGE,
};

use super::realtime::{
    connection::{ConnFault, Credential, Endpoint, Options, Transport, TransportFault, VoiceConnection, MAX_FRAME},
    voice::{Consent, Fault, Setup},
    wire::Budget,
};

const HTTPS_PORT: u16 = 443;
const NORMAL_CLOSURE: u16 = WINHTTP_WEB_SOCKET_SUCCESS_CLOSE_STATUS as u16;
/// Whole messages waiting for the owner at most; the reader waits when it is full.
const QUEUE: usize = 8;

// Shutdown is cooperative in synchronous WinHTTP. A slow peer must not
// let someone create an unlimited number of outstanding receiver threads.
static OUTSTANDING: AtomicUsize = AtomicUsize::new(0);
struct Slot;
impl Slot {
    fn take() -> Result<Self, TransportFault> {
        OUTSTANDING
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < 3).then_some(n + 1))
            .map(|_| Self)
            .map_err(|_| TransportFault::Failed)
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        OUTSTANDING.fetch_sub(1, Ordering::AcqRel);
    }
}
const CHUNK: usize = 64 * 1024;

/// Bounded waits of one connection.
#[derive(Clone, Copy, Debug)]
struct Timeouts {
    pub resolve: Duration,
    pub connect: Duration,
    pub send: Duration,
    /// Receive timeout during the HTTP upgrade.
    pub receive: Duration,
}

fn millis(d: Duration) -> i32 {
    i32::try_from(d.as_millis()).unwrap_or(i32::MAX).max(1)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// One WinHTTP handle, closed exactly once when dropped.
struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> Result<Self, TransportFault> {
        if raw.is_null() {
            Err(TransportFault::Failed)
        } else {
            Ok(Self(raw))
        }
    }

    fn set_u32(&self, option: u32, value: u32) -> Result<(), TransportFault> {
        // SAFETY: the handle is open and owned by `self`; the buffer is a live u32 of the length given, which
        // WinHTTP copies before returning.
        let ok = unsafe { WinHttpSetOption(self.0, option, (&value as *const u32).cast(), 4) };
        if ok == 0 {
            Err(TransportFault::Failed)
        } else {
            Ok(())
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a non-null handle WinHTTP returned, owned here and closed only here.
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}

/// The upgraded WebSocket and the handles it came from, closed socket first (field order).
struct Socket {
    socket: Handle,
    _connect: Handle,
    _session: Handle,
    _slot: Slot,
}

// SAFETY: WinHTTP handles may be used from any thread. The reader thread only receives and the owner only sends
// (behind `&mut self`) or shuts down, which WinHTTP allows at the same time on one WebSocket handle. The handles are
// closed only when the last reference drops.
unsafe impl Send for Socket {}
// SAFETY: as above; no Rust-side state is shared but the handle values.
unsafe impl Sync for Socket {}

type Message = Result<String, TransportFault>;

/// A connected WebSocket to one known endpoint.
pub struct WinHttpSocket {
    endpoint: Endpoint,
    socket: Arc<Socket>,
    messages: Option<mpsc::Receiver<Message>>,
    stopping: Arc<AtomicBool>,
    max_message: usize,
    closed: bool,
}

impl std::fmt::Debug for WinHttpSocket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WinHttpSocket({:?}, closed: {})", self.endpoint, self.closed)
    }
}

/// Create a text/audio voice connection from trusted, local consent only.
/// The caller supplies a credential resolver for OpenAI after its approval
/// and Private-mode checks. A command cannot choose a URL or a key source.
pub fn open_voice(
    consent: Consent,
    setup: Setup,
    budget: Budget,
    options: Options,
    resolve: impl FnOnce() -> Option<Credential>,
) -> Result<VoiceConnection<WinHttpSocket>, ConnFault> {
    let deadline = voice_deadline(consent, &budget, &options)?;
    let key = resolve().ok_or(ConnFault::Transport(TransportFault::Refused))?;
    let socket = connect(&Endpoint::openai(), &key, deadline, &|| options.cancel.is_cancelled())
        .map_err(ConnFault::Transport)?;
    drop(key);
    VoiceConnection::open(socket, consent, setup, budget, options)
}

fn voice_deadline(consent: Consent, budget: &Budget, options: &Options) -> Result<Instant, ConnFault> {
    if !consent.cloud_voice {
        return Err(ConnFault::Voice(Fault::NoConsent));
    }
    if budget.exhausted() {
        return Err(ConnFault::Capped);
    }
    if options.cancel.is_cancelled() {
        return Err(ConnFault::Cancelled);
    }
    Ok(Instant::now() + options.limits.setup_timeout.min(Duration::from_secs(15)))
}

// The selected account is fixed for the life of this worker. The resolver
// checks the workspace before accessing its key, also on reconnect.
pub(super) fn open_qwen_voice(
    consent: Consent,
    setup: Setup,
    budget: Budget,
    options: Options,
    resolve: impl FnOnce() -> Option<(Endpoint, Credential)>,
) -> Result<VoiceConnection<WinHttpSocket>, ConnFault> {
    if consent.screen {
        return Err(ConnFault::Voice(Fault::NoConsent));
    }
    let deadline = voice_deadline(consent, &budget, &options)?;
    let (endpoint, key) = resolve().ok_or(ConnFault::Transport(TransportFault::Refused))?;
    if !matches!(endpoint.service(), super::realtime::connection::Service::Qwen(_)) {
        return Err(ConnFault::WrongEndpoint);
    }
    let socket = connect(&endpoint, &key, deadline, &|| options.cancel.is_cancelled()).map_err(ConnFault::Transport)?;
    drop(key);
    VoiceConnection::open_qwen(socket, &endpoint, consent, setup, budget, options)
}

/// Opens the WebSocket to `endpoint` with the key the app authorized for it. Call only after the person's consent
/// and the app's gate; nothing here reads settings or keys.
pub(crate) fn connect(
    endpoint: &Endpoint,
    credential: &Credential,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> Result<WinHttpSocket, TransportFault> {
    let check = || {
        if cancelled() {
            return Err(TransportFault::Closed);
        }
        if Instant::now() >= deadline {
            return Err(TransportFault::Timeout);
        }
        Ok(())
    };
    check()?;
    let slot = Slot::take()?;
    let left = deadline.saturating_duration_since(Instant::now());
    let timeouts = Timeouts {
        resolve: left.min(Duration::from_secs(3)),
        connect: left.min(Duration::from_secs(4)),
        send: left.min(Duration::from_secs(3)),
        receive: left.min(Duration::from_secs(8)),
    };
    let agent = wide("Vayun");
    let host = wide(endpoint.host());
    let path = wide(endpoint.path());
    let verb = wide("GET");

    // SAFETY: the agent string is NUL-terminated and outlives the call. This is a direct connection.
    let session = Handle::new(unsafe { WinHttpOpen(agent.as_ptr(), ACCESS_TYPE_NO_PROXY, null(), null(), 0) })?;
    session.set_u32(OPTION_REDIRECT_POLICY, REDIRECT_POLICY_NEVER)?;
    // SAFETY: an open session handle; plain integers.
    let ok = unsafe {
        WinHttpSetTimeouts(
            session.0,
            millis(timeouts.resolve),
            millis(timeouts.connect),
            millis(timeouts.send),
            millis(timeouts.receive),
        )
    };
    if ok == 0 {
        return Err(TransportFault::Failed);
    }
    // SAFETY: an open session handle and a NUL-terminated host that outlives the call.
    let connection = Handle::new(unsafe { WinHttpConnect(session.0, host.as_ptr(), HTTPS_PORT, 0) })?;
    // SAFETY: an open connect handle; verb and path are NUL-terminated and outlive the call; null version, referrer
    // and accept types select the defaults. FLAG_SECURE makes it TLS with the system's checks.
    let request = Handle::new(unsafe {
        WinHttpOpenRequest(
            connection.0,
            verb.as_ptr(),
            path.as_ptr(),
            null(),
            null(),
            null(),
            FLAG_SECURE,
        )
    })?;
    request.set_u32(OPTION_REDIRECT_POLICY, REDIRECT_POLICY_NEVER)?;
    request.set_u32(
        OPTION_DISABLE_FEATURE,
        DISABLE_COOKIES | DISABLE_REDIRECTS | DISABLE_AUTHENTICATION,
    )?;
    request.set_u32(OPTION_AUTOLOGON_POLICY, AUTOLOGON_SECURITY_LEVEL_HIGH)?;
    // SAFETY: an open request handle; this option takes no buffer.
    if unsafe { WinHttpSetOption(request.0, OPTION_UPGRADE_TO_WEB_SOCKET, null(), 0) } == 0 {
        return Err(TransportFault::Failed);
    }

    check()?;
    let mut header: Vec<u16> = "Authorization: Bearer "
        .encode_utf16()
        .chain(credential.secret().encode_utf16())
        .chain("\r\n".encode_utf16())
        .collect();
    let length = u32::try_from(header.len()).map_err(|_| TransportFault::Failed)?;
    // SAFETY: an open request handle; the header buffer is live for the call and its length is given in u16 units.
    let sent = check().map(|()| unsafe { WinHttpSendRequest(request.0, header.as_ptr(), length, null(), 0, 0, 0) });
    header.fill(0);
    std::hint::black_box(&header);
    drop(header);
    if sent? == 0 {
        return Err(TransportFault::Failed);
    }
    check()?;
    // SAFETY: an open request handle whose request was sent; the reserved argument must be null.
    if unsafe { WinHttpReceiveResponse(request.0, null_mut()) } == 0 {
        return Err(TransportFault::Failed);
    }
    check()?;
    let mut status: u32 = 0;
    let mut size: u32 = 4;
    // SAFETY: an open request handle with a response; the buffer is a live u32 and `size` its length in bytes; a
    // null name and index select the status code by number.
    let ok = unsafe {
        WinHttpQueryHeaders(
            request.0,
            QUERY_STATUS_CODE | QUERY_FLAG_NUMBER,
            null(),
            (&mut status as *mut u32).cast(),
            &mut size,
            null_mut(),
        )
    };
    if ok == 0 {
        return Err(TransportFault::Failed);
    }
    match status {
        101 => {}
        300..=399 => return Err(TransportFault::Redirected),
        _ => return Err(TransportFault::Refused),
    }
    // SAFETY: an open request handle answered with 101; the context is unused.
    let socket = Handle::new(unsafe { WinHttpWebSocketCompleteUpgrade(request.0, 0) })?;
    drop(request); // the WebSocket handle no longer needs it

    let socket = Arc::new(Socket {
        socket,
        _connect: connection,
        _session: session,
        _slot: slot,
    });
    let (tx, rx) = mpsc::sync_channel(QUEUE);
    let stopping = Arc::new(AtomicBool::new(false));
    let reader = (socket.clone(), stopping.clone());
    std::thread::Builder::new()
        .name("vayun-realtime-recv".into())
        .spawn(move || read(&reader.0, &reader.1, &tx, MAX_FRAME))
        .map_err(|_| TransportFault::Failed)?;
    Ok(WinHttpSocket {
        endpoint: endpoint.clone(),
        socket,
        messages: Some(rx),
        stopping,
        max_message: MAX_FRAME,
        closed: false,
    })
}

/// The reader thread: whole, bounded, strict UTF-8 messages to the owner until the first fault or close.
fn read(socket: &Socket, stopping: &AtomicBool, tx: &mpsc::SyncSender<Message>, max: usize) {
    let mut chunk = vec![0u8; CHUNK];
    let mut message = Vec::new();
    while !stopping.load(Ordering::Acquire) {
        let mut read: u32 = 0;
        let mut kind: WINHTTP_WEB_SOCKET_BUFFER_TYPE = CLOSE;
        // SAFETY: the WebSocket handle stays open while `socket` is referenced; the buffer is live and writable for
        // its stated length; only this thread receives.
        let error = unsafe {
            WinHttpWebSocketReceive(
                socket.socket.0,
                chunk.as_mut_ptr().cast(),
                CHUNK as u32,
                &mut read,
                &mut kind,
            )
        };
        if stopping.load(Ordering::Acquire) {
            message.fill(0);
            return;
        }
        let fault = if error != 0 {
            Some(TransportFault::Failed)
        } else {
            let got = (read as usize).min(CHUNK);
            match kind {
                UTF8_FRAGMENT | UTF8_MESSAGE if message.len() + got > max => Some(TransportFault::TooLarge),
                UTF8_FRAGMENT => {
                    message.extend_from_slice(&chunk[..got]);
                    None
                }
                UTF8_MESSAGE => {
                    message.extend_from_slice(&chunk[..got]);
                    match String::from_utf8(std::mem::take(&mut message)) {
                        Ok(text) => {
                            if tx.send(Ok(text)).is_err() {
                                return; // the owner is gone
                            }
                            None
                        }
                        Err(_) => Some(TransportFault::NotText),
                    }
                }
                BINARY_MESSAGE | BINARY_FRAGMENT => Some(TransportFault::NotText),
                CLOSE => Some(TransportFault::Closed),
                _ => Some(TransportFault::Failed),
            }
        };
        if let Some(fault) = fault {
            message.fill(0);
            let _ = tx.send(Err(fault));
            return;
        }
    }
}

impl Transport for WinHttpSocket {
    fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Do not start a synchronous send after the deadline.
    fn send(&mut self, text: &str, deadline: Instant) -> Result<(), TransportFault> {
        if self.closed {
            return Err(TransportFault::Closed);
        }
        if Instant::now() >= deadline {
            return Err(TransportFault::Timeout);
        }
        if text.len() > self.max_message {
            return Err(TransportFault::TooLarge);
        }
        // SAFETY: the WebSocket handle is open while `self.socket` lives; the buffer is live for its length; `&mut
        // self` keeps a single send outstanding.
        let error = unsafe {
            WinHttpWebSocketSend(
                self.socket.socket.0,
                UTF8_MESSAGE,
                text.as_ptr().cast::<c_void>(),
                text.len() as u32,
            )
        };
        if error == 0 {
            Ok(())
        } else {
            self.close();
            Err(TransportFault::Failed)
        }
    }

    fn recv(&mut self, deadline: Instant) -> Result<Option<String>, TransportFault> {
        if self.closed {
            return Err(TransportFault::Closed);
        }
        let wait = deadline.saturating_duration_since(Instant::now());
        match self.messages.as_ref().ok_or(TransportFault::Closed)?.recv_timeout(wait) {
            Ok(Ok(text)) => Ok(Some(text)),
            Ok(Err(fault)) => {
                self.close();
                Err(fault)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.close();
                Err(TransportFault::Closed)
            }
        }
    }

    /// Sends the close frame; the reader ends on the server's close or its receive timeout, and the handles close
    /// with the last reference.
    fn close(&mut self) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        self.stopping.store(true, Ordering::Release);
        self.messages.take(); // release a reader blocked in a full channel
                              // SAFETY: the WebSocket handle is open while `self.socket` lives; no reason buffer is given.
        unsafe {
            WinHttpWebSocketShutdown(self.socket.socket.0, NORMAL_CLOSURE, null(), 0);
        }
    }
}

impl Drop for WinHttpSocket {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeouts_are_bounded_and_never_infinite() {
        assert_eq!(millis(Duration::ZERO), 1, "zero would mean wait forever");
        assert_eq!(millis(Duration::from_secs(u64::MAX)), i32::MAX);
    }

    #[test]
    fn closed_voice_gates_never_resolve_a_credential_or_open_a_socket() {
        use super::super::realtime::connection::Cancel;
        for (cloud_voice, cap, stopped) in [(false, 1.0, false), (true, 0.0, false), (true, 1.0, true)] {
            let cancel = Cancel::default();
            if stopped {
                cancel.cancel();
            }
            let setup = Setup {
                instructions: String::new(),
                tools: vec![],
                language_prompt: None,
                task: None,
            };
            assert!(open_voice(
                Consent {
                    cloud_voice,
                    screen: false
                },
                setup,
                Budget::new(cap),
                Options::new(cancel),
                || panic!("credential lookup before consent")
            )
            .is_err());
        }
    }

    #[test]
    fn qwen_never_checks_the_workspace_without_audio_only_consent_and_a_budget() {
        use super::super::realtime::connection::Cancel;
        for (cloud_voice, screen, cap, stopped) in [
            (false, false, 1.0, false),
            (true, true, 1.0, false),
            (true, false, 0.0, false),
            (true, false, 1.0, true),
        ] {
            let cancel = Cancel::default();
            if stopped {
                cancel.cancel();
            }
            assert!(open_qwen_voice(
                Consent { cloud_voice, screen },
                Setup {
                    instructions: String::new(),
                    tools: vec![],
                    language_prompt: None,
                    task: None
                },
                Budget::new(cap),
                Options::new(cancel),
                || panic!("no workspace or key lookup"),
            )
            .is_err());
        }
    }

    #[test]
    fn reader_limit_applies_until_handles_are_released() {
        let slots = [Slot::take().unwrap(), Slot::take().unwrap(), Slot::take().unwrap()];
        assert!(Slot::take().is_err());
        drop(slots);
        assert!(Slot::take().is_ok());
    }

    #[test]
    fn wide_strings_end_in_one_nul() {
        assert_eq!(wide("ab"), [97, 98, 0]);
    }
}
