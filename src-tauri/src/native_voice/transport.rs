//! A blocking secure WebSocket over WinHTTP for the four known realtime services ([`Endpoint::openai`],
//! [`Endpoint::qwen`], [`Endpoint::gemini`], [`Endpoint::openrouter`]); nothing else can be reached through it.
//! OpenRouter's sentences are written down by a second, fixed HTTPS address of the same host, in `words`.
//!
//! * TLS on port 443 with the system's defaults: certificate checks and protocol versions are not touched.
//! * Redirects are never followed (policy and feature both off), so the key goes only to the known host; a redirect
//!   answer fails the connect. Cookies and automatic Windows authentication are off, so no local credential is sent.
//! * A proxy that is set ([`crate::proxy`]) only passes the encrypted connection on (CONNECT). It gets the host's name and
//!   its own login, never the key: `tunnel` makes sure of that first. One that cannot be used ends the connect: nothing
//!   goes around it.
//! * The key is sent only in the upgrade's `Authorization` header, or Gemini's `x-goog-api-key`, never in an address,
//!   and the header buffer is overwritten after.
//! * WinHTTP uses per-operation timeouts until the upgrade. After it nothing ends a quiet connection but WinHTTP's own
//!   keep-alive, and [`Transport::close`] cancels a receive that the server leaves waiting. Messages must be bounded, strict UTF-8 text. Only Gemini may send that text
//!   in binary messages, as it does.
//! * Faults are kinds only: no system error, response text or key is kept or logged. Nothing is retried.
//! * Until the upgrade is answered WinHTTP blocks, and nothing may end that from outside. So it happens on the reader's
//!   thread (`aside`), and a stop ends the wait for it at once. A connection that stands after that is dropped with
//!   nothing sent on it.
//!
//! One reader thread owns the receives so [`Transport::recv`] can honour its deadline and end when the connection's
//! [`Bell`] rings, for a send or a stop; WinHTTP allows one send and one receive outstanding at once on a WebSocket
//! handle.

mod aside;
#[cfg(test)]
mod opening;
#[cfg(test)]
mod proxied;
#[cfg(test)]
mod quiet;
mod tunnel;
mod words;

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use windows_sys::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetCredentials, WinHttpSetOption, WinHttpSetTimeouts, WinHttpWebSocketClose,
    WinHttpWebSocketCompleteUpgrade, WinHttpWebSocketQueryCloseStatus, WinHttpWebSocketReceive, WinHttpWebSocketSend,
    WinHttpWebSocketShutdown, WINHTTP_ACCESS_TYPE_NAMED_PROXY as ACCESS_TYPE_NAMED_PROXY,
    WINHTTP_ACCESS_TYPE_NO_PROXY as ACCESS_TYPE_NO_PROXY, WINHTTP_AUTH_SCHEME_BASIC as AUTH_SCHEME_BASIC,
    WINHTTP_AUTH_TARGET_PROXY as AUTH_TARGET_PROXY,
    WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH as AUTOLOGON_SECURITY_LEVEL_HIGH,
    WINHTTP_DISABLE_AUTHENTICATION as DISABLE_AUTHENTICATION, WINHTTP_DISABLE_COOKIES as DISABLE_COOKIES,
    WINHTTP_DISABLE_REDIRECTS as DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE as FLAG_SECURE,
    WINHTTP_OPTION_AUTOLOGON_POLICY as OPTION_AUTOLOGON_POLICY,
    WINHTTP_OPTION_DISABLE_FEATURE as OPTION_DISABLE_FEATURE, WINHTTP_OPTION_REDIRECT_POLICY as OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_NEVER as REDIRECT_POLICY_NEVER,
    WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET as OPTION_UPGRADE_TO_WEB_SOCKET,
    WINHTTP_OPTION_WEB_SOCKET_CLOSE_TIMEOUT as OPTION_CLOSE_TIMEOUT, WINHTTP_QUERY_FLAG_NUMBER as QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE as QUERY_STATUS_CODE, WINHTTP_WEB_SOCKET_BINARY_FRAGMENT_BUFFER_TYPE as BINARY_FRAGMENT,
    WINHTTP_WEB_SOCKET_BINARY_MESSAGE_BUFFER_TYPE as BINARY_MESSAGE, WINHTTP_WEB_SOCKET_BUFFER_TYPE,
    WINHTTP_WEB_SOCKET_CLOSE_BUFFER_TYPE as CLOSE, WINHTTP_WEB_SOCKET_SUCCESS_CLOSE_STATUS,
    WINHTTP_WEB_SOCKET_UTF8_FRAGMENT_BUFFER_TYPE as UTF8_FRAGMENT,
    WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE as UTF8_MESSAGE,
};

use crate::proxy::{self, Login, Proxy, Way};

use super::realtime::{
    connection::{
        Bell, ConnFault, Credential, Endpoint, Options, RingAtEnd, Service, Transport, TransportFault, VoiceConnection,
        MAX_FRAME,
    },
    voice::{gemini, Consent, Fault, Setup},
    wire::Budget,
};

const HTTPS_PORT: u16 = 443;
const NORMAL_CLOSURE: u16 = WINHTTP_WEB_SOCKET_SUCCESS_CLOSE_STATUS as u16;
/// Whole messages waiting for the owner at most; the reader waits when it is full.
const QUEUE: usize = 8;
/// How long the server may take to answer the end of a connection, before the receive that waits for it is cancelled.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

// Shutdown is cooperative in synchronous WinHTTP. A slow peer must not
// let someone create an unlimited number of outstanding receiver threads,
// nor of openings that a stop left behind.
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
    /// Receive timeout during the HTTP upgrade, and only then: a person can be quiet for longer.
    pub receive: Duration,
}

impl Timeouts {
    /// `handle`: a session or a request. A `receive` of 0 never ends.
    fn set(&self, handle: &Handle, receive: i32) -> bool {
        // SAFETY: an open handle; plain integers.
        let ok = unsafe {
            WinHttpSetTimeouts(
                handle.0,
                millis(self.resolve),
                millis(self.connect),
                millis(self.send),
                receive,
            )
        };
        ok != 0
    }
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
// (behind `&mut self`) or shuts down, which WinHTTP allows at the same time on one WebSocket handle, as it does the
// close after that, which cancels the receive. The handles are closed only when the last reference drops.
unsafe impl Send for Socket {}
// SAFETY: as above; no Rust-side state is shared but the handle values.
unsafe impl Sync for Socket {}

type Message = Result<String, TransportFault>;

/// A connected WebSocket to one known endpoint.
pub struct WinHttpSocket {
    endpoint: Endpoint,
    socket: Arc<Socket>,
    messages: Option<mpsc::Receiver<Message>>,
    /// Rings for each message and for the reader's end.
    bell: Bell,
    stopping: Arc<AtomicBool>,
    max_message: usize,
    closed: bool,
}

impl std::fmt::Debug for WinHttpSocket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WinHttpSocket({:?}, closed: {})", self.endpoint, self.closed)
    }
}

/// Create a voice connection from trusted, local consent only.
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
    let socket = connect_voice(&Endpoint::openai(), &key, deadline, &options)?;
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

/// A picture goes only with a task, idle or running, whose picture it is. The connection asks the same, but only after the
/// key was read and the service reached.
fn needs_task(consent: Consent, setup: &Setup) -> Result<(), ConnFault> {
    if consent.screen && setup.task.is_none() {
        return Err(ConnFault::Voice(Fault::AudioOnly));
    }
    Ok(())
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
    needs_task(consent, &setup)?;
    let deadline = voice_deadline(consent, &budget, &options)?;
    let (endpoint, key) = resolve().ok_or(ConnFault::Transport(TransportFault::Refused))?;
    if !matches!(endpoint.service(), super::realtime::connection::Service::Qwen(_)) {
        return Err(ConnFault::WrongEndpoint);
    }
    let socket = connect_voice(&endpoint, &key, deadline, &options)?;
    drop(key);
    VoiceConnection::open_qwen(socket, &endpoint, consent, setup, budget, options)
}

/// Gemini Live, always the one model whose prices are known. `model` is what the person's environment
/// names, if anything: another one is refused before a key is read, a socket opened or a word sent.
pub(super) fn open_gemini_voice(
    model: Option<&str>,
    consent: Consent,
    setup: Setup,
    budget: Budget,
    options: Options,
    resolve: impl FnOnce() -> Option<Credential>,
) -> Result<VoiceConnection<WinHttpSocket>, ConnFault> {
    needs_task(consent, &setup)?;
    if gemini::model(model).is_none() {
        return Err(ConnFault::Voice(Fault::UnpricedModel));
    }
    let deadline = voice_deadline(consent, &budget, &options)?;
    let key = resolve().ok_or(ConnFault::Transport(TransportFault::Refused))?;
    let socket = connect_voice(&Endpoint::gemini(), &key, deadline, &options)?;
    drop(key);
    VoiceConnection::open_gemini(socket, consent, setup, budget, options)
}

/// GPT Realtime through OpenRouter. The same key then has each sentence written down, by [`words`].
pub(super) fn open_openrouter_voice(
    consent: Consent,
    setup: Setup,
    budget: Budget,
    options: Options,
    resolve: impl FnOnce() -> Option<Credential>,
) -> Result<VoiceConnection<WinHttpSocket>, ConnFault> {
    needs_task(consent, &setup)?;
    let deadline = voice_deadline(consent, &budget, &options)?;
    let key = Arc::new(resolve().ok_or(ConnFault::Transport(TransportFault::Refused))?);
    let socket = connect_voice(&Endpoint::openrouter(), &key, deadline, &options)?;
    let scribe = Box::new(words::Writer::new(key, options.cancel.clone()));
    VoiceConnection::open_openrouter(socket, scribe, consent, setup, budget, options)
}

/// The one header that carries the key. It is written into a buffer of its final size, so that overwriting it at its end
/// leaves no earlier copy behind.
struct KeyHeader(Vec<u16>);

impl Drop for KeyHeader {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&self.0);
    }
}

fn key_header(service: Service, credential: &Credential) -> KeyHeader {
    let name = match service {
        Service::Gemini => "x-goog-api-key: ",
        Service::OpenAi | Service::Qwen(_) | Service::OpenRouter => "Authorization: Bearer ",
    };
    let parts = [name, credential.secret(), "\r\n"];
    let mut header = Vec::with_capacity(parts.iter().map(|part| part.len()).sum());
    for part in parts {
        header.extend(part.encode_utf16());
    }
    KeyHeader(header)
}

/// Where a socket goes. Only a test makes one that is not the endpoint's own host over TLS.
struct Place {
    host: String,
    port: u16,
    flags: u32,
    /// The longest wait for the answer to the upgrade.
    answer: Duration,
    /// What passes the connection on, if anything does.
    proxy: Option<Proxy>,
}

pub(crate) use tunnel::EXPOSED;

/// Why `host` may have been out of reach, if a proxy stands in between. None without one.
pub(crate) fn proxy_trouble(host: &str) -> Option<&'static str> {
    let why = proxy::socket_trouble(host)?;
    Some(if why == proxy::NOT_THROUGH && tunnel::exposed() {
        EXPOSED
    } else {
        why
    })
}

/// As [`connect`]. The waits for this socket end when the voice has something to send or stops.
fn connect_voice(
    endpoint: &Endpoint,
    key: &Credential,
    deadline: Instant,
    options: &Options,
) -> Result<WinHttpSocket, ConnFault> {
    let cancelled = || options.cancel.is_cancelled();
    connect(endpoint, key, deadline, &cancelled, options.cancel.bell()).map_err(ConnFault::Transport)
}

/// Opens the WebSocket to `endpoint` with the key the app authorized for it. Call only after the person's consent
/// and the app's gate; nothing here reads settings or keys. The waits for its messages also end when `bell` rings.
pub(crate) fn connect(
    endpoint: &Endpoint,
    credential: &Credential,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
    bell: &Bell,
) -> Result<WinHttpSocket, TransportFault> {
    let proxy = match proxy::way(endpoint.host(), HTTPS_PORT) {
        Way::Direct => None,
        Way::Through(proxy) if !proxy.tls() && tunnel::sealed(deadline, cancelled, bell)? => Some(proxy),
        Way::Through(_) | Way::Blocked => return Err(TransportFault::Failed),
    };
    let place = Place {
        host: endpoint.host().into(),
        port: HTTPS_PORT,
        flags: FLAG_SECURE,
        answer: Duration::from_secs(8),
        proxy,
    };
    connect_to(place, endpoint, credential, deadline, cancelled, bell)
}

fn connect_to(
    place: Place,
    endpoint: &Endpoint,
    credential: &Credential,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
    bell: &Bell,
) -> Result<WinHttpSocket, TransportFault> {
    let wait = aside::Wait {
        deadline,
        cancelled,
        bell,
    };
    wait.check()?;
    let header = key_header(endpoint.service(), credential);
    let path = wide(endpoint.path());
    let binary = endpoint.service() == Service::Gemini;
    let ring = bell.clone();
    let (socket, messages, stopping) = wait.on(move |slot, asker| {
        let socket = open(&place, &path, header, deadline, slot, &|| asker.may_go_on())?;
        let socket = Arc::new(socket);
        let (tx, rx) = mpsc::sync_channel(QUEUE);
        let stopping = Arc::new(AtomicBool::new(false));
        asker.done((socket.clone(), rx, stopping.clone()))?;
        // The thread that opened it is its reader, so it stays for as long as the connection does.
        let out = Outbox {
            messages: tx,
            bell: ring.clone(),
            _end: RingAtEnd(ring),
        };
        read(&socket, &stopping, &out, MAX_FRAME, binary);
        Ok(())
    })?;
    Ok(WinHttpSocket {
        endpoint: endpoint.clone(),
        socket,
        messages: Some(messages),
        bell: bell.clone(),
        stopping,
        max_message: MAX_FRAME,
        closed: false,
    })
}

/// Opens the connection and upgrades it. It blocks, and calls `check` before each step that can.
fn open(
    place: &Place,
    path: &[u16],
    header: KeyHeader,
    deadline: Instant,
    slot: Slot,
    check: &dyn Fn() -> Result<(), TransportFault>,
) -> Result<Socket, TransportFault> {
    let left = deadline.saturating_duration_since(Instant::now());
    let timeouts = Timeouts {
        resolve: left.min(Duration::from_secs(3)),
        connect: left.min(Duration::from_secs(4)),
        send: left.min(Duration::from_secs(3)),
        receive: left.min(place.answer),
    };
    let agent = wide("Vayun");
    let host = wide(&place.host);
    let verb = wide("GET");

    // WinHTTP speaks no TLS to a proxy. Only the proxy that the app's own rule names is used, and for no other host.
    let through = match &place.proxy {
        Some(proxy) if proxy.tls() || place.flags & FLAG_SECURE == 0 => return Err(TransportFault::Failed),
        Some(proxy) => Some(wide(&proxy.place())),
        None => None,
    };
    let (access, through) = match &through {
        Some(name) => (ACCESS_TYPE_NAMED_PROXY, name.as_ptr()),
        None => (ACCESS_TYPE_NO_PROXY, null()),
    };
    // SAFETY: the agent string and the proxy's name are NUL-terminated and outlive the call. No proxy is a null name.
    let session = Handle::new(unsafe { WinHttpOpen(agent.as_ptr(), access, through, null(), 0) })?;
    session.set_u32(OPTION_REDIRECT_POLICY, REDIRECT_POLICY_NEVER)?;
    if !timeouts.set(&session, millis(timeouts.receive)) {
        return Err(TransportFault::Failed);
    }
    // SAFETY: an open session handle and a NUL-terminated host that outlives the call.
    let connection = Handle::new(unsafe { WinHttpConnect(session.0, host.as_ptr(), place.port, 0) })?;
    // SAFETY: an open connect handle; verb and path are NUL-terminated and outlive the call; null version, referrer
    // and accept types select the defaults. FLAG_SECURE, which `connect` asks for, makes it TLS with the system's checks.
    let request = Handle::new(unsafe {
        WinHttpOpenRequest(
            connection.0,
            verb.as_ptr(),
            path.as_ptr(),
            null(),
            null(),
            null(),
            place.flags,
        )
    })?;
    request.set_u32(OPTION_REDIRECT_POLICY, REDIRECT_POLICY_NEVER)?;
    let login = place.proxy.as_ref().and_then(|proxy| proxy.login.as_ref());
    // Answering a proxy with the login that was set for it is authentication too. The Windows account stays out either
    // way: that is what the policy below says.
    let authentication = if login.is_some() { 0 } else { DISABLE_AUTHENTICATION };
    request.set_u32(
        OPTION_DISABLE_FEATURE,
        DISABLE_COOKIES | DISABLE_REDIRECTS | authentication,
    )?;
    request.set_u32(OPTION_AUTOLOGON_POLICY, AUTOLOGON_SECURITY_LEVEL_HIGH)?;
    if let Some(login) = login {
        log_in(&request, login)?;
    }
    // SAFETY: an open request handle; this option takes no buffer.
    if unsafe { WinHttpSetOption(request.0, OPTION_UPGRADE_TO_WEB_SOCKET, null(), 0) } == 0 {
        return Err(TransportFault::Failed);
    }

    check()?;
    let length = u32::try_from(header.0.len()).map_err(|_| TransportFault::Failed)?;
    // SAFETY: an open request handle; the header buffer is live for the call and its length is given in u16 units.
    let sent = unsafe { WinHttpSendRequest(request.0, header.0.as_ptr(), length, null(), 0, 0, 0) };
    drop(header);
    if sent == 0 {
        return Err(TransportFault::Failed);
    }
    check()?;
    let mut status = answered(&request)?;
    if let (PROXY_ASKS, Some(login)) = (status, login) {
        // Windows may keep a login back until the proxy asks. Once is enough: a second refusal is final.
        check()?;
        log_in(&request, login)?;
        // SAFETY: an open request handle. It still has its header from the first time, so none is added.
        if unsafe { WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) } == 0 {
            return Err(TransportFault::Failed);
        }
        check()?;
        status = answered(&request)?;
    }
    check()?;
    match status {
        101 => {}
        // The service was not reached, so this is no word about its key.
        PROXY_ASKS => return Err(TransportFault::Failed),
        300..=399 => return Err(TransportFault::Redirected),
        _ => return Err(TransportFault::Refused),
    }
    // The WebSocket is made from the request. Windows does not document whether a receive on it still ends after the
    // request's timeout, and a conversation is quiet for minutes. Without the timeout WinHTTP's keep-alive, each 30 s,
    // finds a dead network, and `close` ends a receive.
    timeouts.set(&request, 0);
    // SAFETY: an open request handle answered with 101; the context is unused.
    let socket = Handle::new(unsafe { WinHttpWebSocketCompleteUpgrade(request.0, 0) })?;
    // Without it the default of 10 s holds.
    let _ = socket.set_u32(OPTION_CLOSE_TIMEOUT, millis(CLOSE_WAIT) as u32);
    drop(request); // the WebSocket handle no longer needs it
    Ok(Socket {
        socket,
        _connect: connection,
        _session: session,
        _slot: slot,
    })
}

/// The status with which a proxy asks for a login.
const PROXY_ASKS: u32 = 407;

/// Gives the proxy, and only the proxy, its own login. The copies made for it are overwritten.
fn log_in(request: &Handle, login: &Login) -> Result<(), TransportFault> {
    let (mut user, mut password) = (wide(&login.user), wide(&login.password));
    // SAFETY: an open request handle; both strings are NUL-terminated and outlive the call; the last argument must be null.
    let ok = unsafe {
        WinHttpSetCredentials(
            request.0,
            AUTH_TARGET_PROXY,
            AUTH_SCHEME_BASIC,
            user.as_ptr(),
            password.as_ptr(),
            null_mut(),
        )
    };
    user.fill(0);
    password.fill(0);
    std::hint::black_box((&user, &password));
    (ok != 0).then_some(()).ok_or(TransportFault::Failed)
}

/// Waits for the answer to a request that was sent, and gives its status.
fn answered(request: &Handle) -> Result<u32, TransportFault> {
    // SAFETY: an open request handle whose request was sent; the reserved argument must be null.
    if unsafe { WinHttpReceiveResponse(request.0, null_mut()) } == 0 {
        return Err(TransportFault::Failed);
    }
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
    Ok(status)
}

/// One message as its pieces arrive: bounded, strict UTF-8.
struct Assembly {
    bytes: Vec<u8>,
    /// Whether the pieces so far are binary ones; None between messages.
    binary: Option<bool>,
    max: usize,
    /// Gemini sends its JSON in binary messages. From any other service they are refused.
    takes_binary: bool,
}

impl Assembly {
    fn new(max: usize, takes_binary: bool) -> Self {
        Self {
            bytes: Vec::new(),
            binary: None,
            max,
            takes_binary,
        }
    }

    /// The whole text once its last piece is here.
    fn take(&mut self, kind: WINHTTP_WEB_SOCKET_BUFFER_TYPE, got: &[u8]) -> Result<Option<String>, TransportFault> {
        let (binary, last) = match kind {
            UTF8_FRAGMENT => (false, false),
            UTF8_MESSAGE => (false, true),
            BINARY_FRAGMENT if self.takes_binary => (true, false),
            BINARY_MESSAGE if self.takes_binary => (true, true),
            BINARY_FRAGMENT | BINARY_MESSAGE => return Err(TransportFault::NotText),
            CLOSE => return Err(TransportFault::Closed),
            _ => return Err(TransportFault::Failed),
        };
        if *self.binary.get_or_insert(binary) != binary {
            return Err(TransportFault::NotText);
        }
        if self.bytes.len() + got.len() > self.max {
            return Err(TransportFault::TooLarge);
        }
        self.bytes.extend_from_slice(got);
        if !last {
            return Ok(None);
        }
        self.binary = None;
        String::from_utf8(std::mem::take(&mut self.bytes))
            .map(Some)
            .map_err(|_| TransportFault::NotText)
    }
}

/// How a close is told apart on Gemini, which answers the upgrade first and judges the key and the setup after: a value
/// it does not take (1007), such as a language code, or a key or model that may not be used (1008).
fn refusal(status: u16) -> Option<TransportFault> {
    match status {
        1007 => Some(TransportFault::BadValue),
        1008 => Some(TransportFault::Refused),
        _ => None,
    }
}

/// Whether the server closed because it refused the session, and what of it. The reason it gave is overwritten unread.
fn closed_as_refused(socket: &Socket) -> Option<TransportFault> {
    let mut status: u16 = 0;
    let mut reason = [0u8; 123]; // the most a close frame can carry
    let mut length: u32 = 0;
    // SAFETY: the WebSocket handle stays open while `socket` is referenced, and its receive just returned the close; the
    // buffers are live and writable, the reason's for its stated length.
    let error = unsafe {
        WinHttpWebSocketQueryCloseStatus(
            socket.socket.0,
            &mut status,
            reason.as_mut_ptr().cast(),
            reason.len() as u32,
            &mut length,
        )
    };
    reason.fill(0);
    std::hint::black_box(&reason);
    refusal(status).filter(|_| error == 0)
}

/// Where the reader leaves what came. The owner is woken for each, and once more when the reader ends.
struct Outbox {
    messages: mpsc::SyncSender<Message>,
    bell: Bell,
    // The last field: it rings when the channel is already closed.
    _end: RingAtEnd,
}

impl Outbox {
    /// Waits while it is full. False: the owner is gone.
    fn put(&self, message: Message) -> bool {
        let taken = self.messages.send(message).is_ok();
        self.bell.ring();
        taken
    }
}

/// The reader thread: whole, bounded, strict UTF-8 messages to the owner until the first fault or close.
fn read(socket: &Socket, stopping: &AtomicBool, out: &Outbox, max: usize, takes_binary: bool) {
    let mut chunk = vec![0u8; CHUNK];
    let mut message = Assembly::new(max, takes_binary);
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
            message.bytes.fill(0);
            return;
        }
        let fault = if error != 0 {
            Some(TransportFault::Failed)
        } else {
            let got = (read as usize).min(CHUNK);
            match message.take(kind, &chunk[..got]) {
                Ok(None) => None,
                Ok(Some(text)) => {
                    if !out.put(Ok(text)) {
                        return; // the owner is gone
                    }
                    None
                }
                Err(TransportFault::Closed) if takes_binary => {
                    Some(closed_as_refused(socket).unwrap_or(TransportFault::Closed))
                }
                Err(fault) => Some(fault),
            }
        };
        if let Some(fault) = fault {
            message.bytes.fill(0);
            out.put(Err(fault));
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
        let messages = self.messages.as_ref().ok_or(TransportFault::Closed)?;
        let mut came = messages.try_recv();
        if let Err(mpsc::TryRecvError::Empty) = came {
            self.bell.wait(deadline.saturating_duration_since(Instant::now()));
            came = messages.try_recv();
        }
        match came {
            Ok(Ok(text)) => Ok(Some(text)),
            Ok(Err(fault)) => {
                self.close();
                Err(fault)
            }
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => {
                self.close();
                Err(TransportFault::Closed)
            }
        }
    }

    fn hears(&self, bell: &Bell) -> bool {
        self.bell.is(bell)
    }

    /// Sends the close frame. The reader ends on the server's own, or when WinHTTP cancels its receive after
    /// [`CLOSE_WAIT`], which nobody waits for here. The handles close with the last reference.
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
        // A shutdown leaves the receive waiting, and with it the reader, the handles and one of the few slots.
        let socket = self.socket.clone();
        let _ = std::thread::Builder::new()
            .name("vayun-realtime-end".into())
            .spawn(move || {
                // SAFETY: the WebSocket handle is open while `socket` lives. A close after a shutdown, during a receive,
                // is what WinHTTP documents for a caller that does not wait for the server's close itself.
                unsafe { WinHttpWebSocketClose(socket.socket.0, NORMAL_CLOSURE, null(), 0) };
            });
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
    fn qwen_never_checks_the_workspace_without_consent_a_task_for_a_picture_and_a_budget() {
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
    fn gemini_never_looks_up_a_key_for_another_model_a_picture_of_no_task_or_a_closed_gate() {
        use super::super::realtime::connection::Cancel;
        for (model, cloud_voice, screen, cap, stopped) in [
            (Some("another-model"), true, false, 1.0, false),
            (None, false, false, 1.0, false),
            (None, true, true, 1.0, false),
            (None, true, false, 0.0, false),
            (Some(gemini::MODEL), true, false, 1.0, true),
        ] {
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
            let consent = Consent { cloud_voice, screen };
            let options = Options::new(cancel);
            let opened = open_gemini_voice(model, consent, setup, Budget::new(cap), options, || {
                panic!("no key lookup")
            });
            assert!(opened.is_err());
        }
    }

    #[test]
    fn openrouter_never_looks_up_a_key_for_a_picture_of_no_task_or_a_closed_gate() {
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
            let setup = Setup {
                instructions: String::new(),
                tools: vec![],
                language_prompt: None,
                task: None,
            };
            let consent = Consent { cloud_voice, screen };
            let options = Options::new(cancel);
            let opened = open_openrouter_voice(consent, setup, Budget::new(cap), options, || panic!("no key lookup"));
            assert!(opened.is_err());
            assert_eq!(
                matches!(opened, Err(ConnFault::Voice(Fault::AudioOnly))),
                screen,
                "a picture without a task is refused as such"
            );
        }
    }

    #[test]
    fn a_shared_screen_with_a_task_reaches_the_key_only_past_consent_budget_and_cancel() {
        use super::super::realtime::{connection::Cancel, rules::TaskView};
        use std::cell::Cell;
        for (cloud_voice, cap, stopped, asks) in [
            (true, 1.0, false, true),
            (false, 1.0, false, false),
            (true, 0.0, false, false),
            (true, 1.0, true, false),
        ] {
            let consent = Consent {
                cloud_voice,
                screen: true,
            };
            let setup = || Setup {
                instructions: String::new(),
                tools: vec![],
                language_prompt: None,
                task: Some(TaskView::default()),
            };
            let options = || {
                let options = Options::new(Cancel::default());
                if stopped {
                    options.cancel.cancel();
                }
                options
            };
            let asked = Cell::new(0);
            // No key is found, so nothing connects here.
            let key = || {
                asked.set(asked.get() + 1);
                None
            };
            assert!(open_gemini_voice(None, consent, setup(), Budget::new(cap), options(), key).is_err());
            assert!(open_openrouter_voice(consent, setup(), Budget::new(cap), options(), key).is_err());
            let route = || {
                asked.set(asked.get() + 1);
                None
            };
            assert!(open_qwen_voice(consent, setup(), Budget::new(cap), options(), route).is_err());
            assert_eq!(asked.get(), if asks { 3 } else { 0 });
        }
    }

    #[test]
    fn the_key_goes_only_into_the_header_of_its_own_service() {
        let secret = "x".repeat(16);
        let key = Credential::new(secret.clone()).unwrap();
        let sent = |service| String::from_utf16(&key_header(service, &key).0).unwrap();
        assert_eq!(sent(Service::Gemini), format!("x-goog-api-key: {secret}\r\n"));
        assert_eq!(sent(Service::OpenAi), format!("Authorization: Bearer {secret}\r\n"));
        assert_eq!(sent(Service::OpenRouter), format!("Authorization: Bearer {secret}\r\n"));
        assert_eq!(Endpoint::openrouter().host(), "openrouter.ai");
        let KeyHeader(header) = &key_header(Service::Gemini, &key);
        assert_eq!(header.capacity(), header.len(), "no copy was left behind as it grew");
        assert!(!Endpoint::gemini().path().contains(['?', '=']));
    }

    #[test]
    fn only_gemini_may_send_its_text_in_binary_messages_and_never_mixed() {
        let mut gemini = Assembly::new(8, true);
        assert_eq!(gemini.take(BINARY_FRAGMENT, "{\"é".as_bytes().split_at(3).0), Ok(None));
        assert_eq!(
            gemini.take(BINARY_MESSAGE, &"é\":1}".as_bytes()[1..]),
            Ok(Some("{\"é\":1}".into()))
        );
        assert_eq!(gemini.take(UTF8_MESSAGE, b"{}"), Ok(Some("{}".into())));
        assert_eq!(gemini.take(BINARY_FRAGMENT, b"12345678"), Ok(None));
        assert_eq!(gemini.take(BINARY_FRAGMENT, b"9"), Err(TransportFault::TooLarge));
        let mut mixed = Assembly::new(8, true);
        assert_eq!(mixed.take(BINARY_FRAGMENT, b"{"), Ok(None));
        assert_eq!(mixed.take(UTF8_MESSAGE, b"}"), Err(TransportFault::NotText));
        assert_eq!(
            Assembly::new(8, true).take(BINARY_MESSAGE, &[0xFF]),
            Err(TransportFault::NotText)
        );
        assert_eq!(Assembly::new(8, true).take(CLOSE, &[]), Err(TransportFault::Closed));
        for kind in [BINARY_FRAGMENT, BINARY_MESSAGE] {
            assert_eq!(Assembly::new(8, false).take(kind, b"{}"), Err(TransportFault::NotText));
        }
        let mut other = Assembly::new(8, false);
        assert_eq!(other.take(UTF8_FRAGMENT, b"{"), Ok(None));
        assert_eq!(other.take(UTF8_MESSAGE, b"}"), Ok(Some("{}".into())));
        assert_eq!(refusal(1007), Some(TransportFault::BadValue));
        assert_eq!(refusal(1008), Some(TransportFault::Refused));
        assert!(refusal(1000).is_none() && refusal(1011).is_none());
    }

    #[test]
    fn reader_limit_applies_until_handles_are_released() {
        let _alone = quiet::alone();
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
