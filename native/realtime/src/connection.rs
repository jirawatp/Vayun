//! Connects the provider reducers ([`voice::Session`], [`BrainWire`]) to a caller-owned [`Transport`].
//!
//! The owners here only move bytes between a reducer and its connection, keep its timers and bounds, and stop on
//! cancellation, a spent budget or any failure. Nothing here can grant a permission, open a microphone, send input or
//! run a call: every [`LiveEvent::Call`] and every [`crate::brain::BrainCall`] is passed back for the caller's gate.
//! Nothing is retried: a failed connection is closed and the caller decides whether to open a new one.
//!
//! Only four services exist ([`Endpoint::openai`], [`Endpoint::qwen`], [`Endpoint::gemini`],
//! [`Endpoint::openrouter`]); a transport names the one it reached and an owner refuses any other. The key is a
//! [`Credential`] the caller hands to its transport's connect, never to these owners, and never in a debug form.
//!
//! On OpenRouter a sentence's words come from a request of their own, which a caller-owned [`Scribe`] carries to one
//! fixed address: one at a time, by a deadline, and charged once however it ends.

use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::brain::{self, BrainFault, BrainWire, Provider, Region, Reply};
use crate::port::{CloseReason, LiveEvent, SetupFault, Tool};
use crate::rules::TaskView;
use crate::voice::{
    self, gemini, words, Capabilities, Consent, Picture, Session, Setup, Step, TurnId,
};
use crate::wire::{Budget, Wire};

/// The largest text frame either way: a voice reply's audio delta is at most 384 KiB of base64.
pub const MAX_FRAME: usize = 512 * 1024;
/// Words-wait timers at most; past it the connection fails closed.
const MAX_TIMERS: usize = 16;
/// The longest wait for a bell. A timed wait may not count the time that the computer slept, so timers are looked at
/// this often.
const REST: Duration = Duration::from_secs(1);
/// Events before the setup ends, and in one reply of the task model, at most.
const MAX_SETUP_EVENTS: usize = 256;
const MAX_REPLY_EVENTS: usize = 65_536;
/// A text to read out, with what the model is asked to do with it. The caller cuts what it reads to 600 characters
/// (`live_voice.SAID_MOST`): a longer reply would be spoken, and paid for, before its cost is known.
pub const MAX_SAID: usize = 4 * 1024;
/// Text a context or note may carry.
const MAX_NOTE: usize = 64 * 1024;
/// One request to the task model: its goal and what came before, the steps so far and what a window shows.
const MAX_REQUEST: usize = 256 * 1024;

// --- endpoints and credentials -------------------------------------------------------------------------------------

/// Which known service an endpoint is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    OpenAi,
    Qwen(Region),
    /// Gemini Live, for the voice only.
    Gemini,
    /// GPT Realtime relayed by OpenRouter, for the voice only.
    OpenRouter,
}

impl Service {
    /// What this service's voice takes: the one place to ask, instead of telling the services apart. The person's consent
    /// is needed all the same, and a session on OpenRouter or Gemini that was opened with no task ([`Setup::task`]) only
    /// talks: it takes none of it but a text to read out.
    pub const fn capabilities(self) -> Capabilities {
        match self {
            Self::OpenAi => voice::OPENAI,
            Self::Qwen(_) => voice::QWEN,
            Self::Gemini => gemini::TAKES,
            Self::OpenRouter => voice::OPENROUTER,
        }
    }
}

/// One of the known realtime addresses, split for a transport. It can be made only from [`voice::URL`],
/// [`gemini::URL`], [`voice::OPENROUTER_URL`] or a validated [`brain::endpoint`].
#[derive(Clone, PartialEq, Eq)]
pub struct Endpoint {
    service: Service,
    host: String,
    path: String,
}

impl Endpoint {
    /// The OpenAI Realtime address, for the voice and the OpenAI task model.
    pub fn openai() -> Self {
        Self::from_url(Service::OpenAi, voice::URL).expect("the OpenAI URL is a known constant")
    }

    /// A Model Studio workspace's address, or None for a workspace ID that is not one.
    pub fn qwen(region: Region, workspace: &str) -> Option<Self> {
        Self::from_url(Service::Qwen(region), &brain::endpoint(region, workspace)?)
    }

    /// The Gemini Live address, for the voice. It never carries the key.
    pub fn gemini() -> Self {
        Self::from_url(Service::Gemini, gemini::URL).expect("the Gemini URL is a known constant")
    }

    /// OpenRouter's relay of the OpenAI address, for the voice. OpenAI is the only provider it may use.
    pub fn openrouter() -> Self {
        Self::from_url(Service::OpenRouter, voice::OPENROUTER_URL)
            .expect("the OpenRouter URL is a known constant")
    }

    /// The endpoint a task model's provider needs, or None if it needs a workspace and none valid is given.
    pub fn for_provider(provider: Provider, workspace: Option<&str>) -> Option<Self> {
        match provider {
            Provider::OpenAi => Some(Self::openai()),
            Provider::Qwen(region) => Self::qwen(region, workspace?),
        }
    }

    fn from_url(service: Service, url: &str) -> Option<Self> {
        let rest = url.strip_prefix("wss://")?;
        let at = rest.find('/')?;
        let (host, path) = rest.split_at(at);
        let host_ok = !host.is_empty()
            && host.len() <= 253
            && host
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.');
        let path_ok = path.len() <= 512 && path.bytes().all(|b| b.is_ascii_graphic());
        (host_ok && path_ok).then(|| Self {
            service,
            host: host.to_owned(),
            path: path.to_owned(),
        })
    }

    pub fn service(&self) -> Service {
        self.service
    }

    /// The server name, for TLS on port 443.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The request path with its query.
    pub fn path(&self) -> &str {
        &self.path
    }
}

impl fmt::Debug for Endpoint {
    // A workspace ID names an account: only the service is shown.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Endpoint({:?})", self.service)
    }
}

/// An API key the existing app has authorized for one connect. Visible ASCII only, so it cannot break a header; it
/// is overwritten when dropped (best effort) and never shown in a debug form.
pub struct Credential(Vec<u8>);

impl Credential {
    pub fn new(key: String) -> Option<Self> {
        let mut bytes = key.into_bytes();
        if (8..=512).contains(&bytes.len()) && bytes.iter().all(u8::is_ascii_graphic) {
            Some(Self(bytes))
        } else {
            bytes.fill(0);
            None
        }
    }

    /// The key, only for the transport's own header: `Authorization`, or `x-goog-api-key` for Gemini.
    pub fn secret(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or_default()
    }
}

impl Drop for Credential {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&self.0);
    }
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credential(..)")
    }
}

// --- the transport -------------------------------------------------------------------------------------------------

/// How a transport failed, by kind only: no provider or system text is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportFault {
    /// The deadline passed.
    Timeout,
    /// The connection is closed.
    Closed,
    /// A frame past the bound.
    TooLarge,
    /// A binary frame or text that is not strict UTF-8.
    NotText,
    /// The server answered the upgrade with a redirect, which is never followed.
    Redirected,
    /// The server refused the upgrade.
    Refused,
    /// The server closed because it does not take a value it was sent. Gemini says so of a setup (close code 1007).
    BadValue,
    /// Anything else.
    Failed,
}

/// A connected, secure WebSocket to one [`Endpoint`], carrying whole text frames.
pub trait Transport {
    /// The endpoint this connection reached.
    fn endpoint(&self) -> &Endpoint;
    /// Sends one whole text frame.
    fn send(&mut self, text: &str, deadline: Instant) -> Result<(), TransportFault>;
    /// One whole text frame, or None if none came before the deadline.
    fn recv(&mut self, deadline: Instant) -> Result<Option<String>, TransportFault>;
    /// Whether [`Self::recv`] also ends, with None, as soon as `bell` rings. The waits of one that does not are cut
    /// into slices of [`Limits::poll`].
    fn hears(&self, bell: &Bell) -> bool {
        let _ = bell;
        false
    }
    /// Closes the connection; later calls fail with [`TransportFault::Closed`].
    fn close(&mut self);
}

/// Has one sentence at a time written down at [`words::URL`], with the key of the session it belongs to. It never waits:
/// the request runs beside the caller's thread, and ends when this is dropped.
pub trait Scribe: Send {
    /// The address it posts to. An owner refuses any but [`words::URL`].
    fn url(&self) -> &str;
    /// Posts one JSON body. An error says that nothing was sent, so nothing is billed for it.
    fn start(
        &mut self,
        turn: TurnId,
        body: Vec<u8>,
        timeout: Duration,
    ) -> Result<(), TransportFault>;
    /// The answer's bytes, or how the request failed: once, with the turn it was started for.
    fn poll(&mut self) -> Option<(TurnId, Result<Vec<u8>, TransportFault>)>;
    /// Stops the request. Nothing of it comes later.
    fn cancel(&mut self);
    /// Whether it rings `bell` once [`Self::poll`] has an answer. One that does not is asked every [`Limits::poll`].
    fn rings(&self, bell: &Bell) -> bool {
        let _ = bell;
        false
    }
}

/// Wakes the one thread that sleeps by it. A ring that nobody waits for yet is kept for the next wait.
#[derive(Clone, Debug, Default)]
pub struct Bell(Arc<(Mutex<bool>, Condvar)>);

impl Bell {
    fn rung(&self) -> MutexGuard<'_, bool> {
        self.0 .0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What it tells of has to be there before.
    pub fn ring(&self) {
        let before = std::mem::replace(&mut *self.rung(), true);
        if !before {
            self.0 .1.notify_one();
        }
    }

    /// Until it rings, for `longest` at most. The ring is used up, so look at all that may have rung.
    pub fn wait(&self, longest: Duration) {
        let (mut rung, _) = self
            .0
             .1
            .wait_timeout_while(self.rung(), longest, |rung| !*rung)
            .unwrap_or_else(PoisonError::into_inner);
        *rung = false;
    }

    pub fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Rings when it is dropped, so also when the thread or request that holds it fails.
pub struct RingAtEnd(pub Bell);

impl Drop for RingAtEnd {
    fn drop(&mut self) {
        self.0.ring();
    }
}

/// A flag the caller sets to stop a connection at its next step, with the bell that wakes the connection's thread.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<Stop>);

#[derive(Debug, Default)]
struct Stop {
    set: AtomicBool,
    bell: Bell,
    request: Mutex<Option<Waker>>,
}

impl Cancel {
    pub fn cancel(&self) {
        self.0.set.store(true, Ordering::Release);
        self.0.bell.ring();
        if let Some(request) = self.request().take() {
            request.wake();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.set.load(Ordering::Acquire)
    }

    /// For whoever has something for the connection's thread.
    pub fn bell(&self) -> &Bell {
        &self.0.bell
    }

    /// Ready once the flag is set. Only the last request that asked is woken: a connection has one at a time.
    pub fn poll_cancelled(&self, cx: &mut Context<'_>) -> Poll<()> {
        // First its place, then the flag, so that a stop in between is seen.
        *self.request() = Some(cx.waker().clone());
        if self.is_cancelled() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }

    fn request(&self) -> MutexGuard<'_, Option<Waker>> {
        self.0
            .request
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Bounds and deadlines of one connection.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_frame: usize,
    /// Frames one step may send at most, and their bytes.
    pub max_batch_frames: usize,
    pub max_batch_bytes: usize,
    pub setup_timeout: Duration,
    pub send_timeout: Duration,
    /// How long one [`VoiceConnection::pump`] waits for a first frame, and the slice a blocking wait checks
    /// cancellation in, unless the bell ends it ([`Transport::hears`]).
    pub poll: Duration,
    /// Frames one pump takes at most.
    pub max_pump_frames: usize,
    /// At most [`brain::REPLY_TIMEOUT`].
    pub reply_timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_frame: MAX_FRAME,
            max_batch_frames: 64,
            max_batch_bytes: 2 * 1024 * 1024,
            setup_timeout: Duration::from_secs(15),
            send_timeout: Duration::from_secs(10),
            poll: Duration::from_millis(50),
            max_pump_frames: 32,
            reply_timeout: brain::REPLY_TIMEOUT,
        }
    }
}

pub type Clock = Box<dyn Fn() -> Instant + Send>;

/// What an owner runs with besides its transport.
pub struct Options {
    pub limits: Limits,
    pub cancel: Cancel,
    pub clock: Clock,
}

impl Options {
    pub fn new(cancel: Cancel) -> Self {
        Self {
            limits: Limits::default(),
            cancel,
            clock: Box::new(Instant::now),
        }
    }
}

/// Why an owner refused or stopped, by kind only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnFault {
    /// The transport reached another service than this owner's.
    WrongEndpoint,
    Setup(SetupFault),
    SetupTimedOut,
    Transport(TransportFault),
    /// The server sent what is not one strict JSON event.
    Malformed,
    /// A frame or text past its bound.
    TooLarge,
    /// Too much to send or wait on at once.
    Backlog,
    Cancelled,
    /// The budget is spent: nothing more is asked.
    Capped,
    /// The connection is closed: open a new one.
    Closed,
    Voice(voice::Fault),
    Brain(BrainFault),
}

impl ConnFault {
    /// How the connection ended, for the caller's [`LiveEvent::Closed`].
    pub fn reason(self) -> CloseReason {
        match self {
            Self::Transport(_) | Self::SetupTimedOut => CloseReason::Transport,
            Self::Malformed | Self::TooLarge => CloseReason::Malformed,
            Self::Setup(_) | Self::Brain(BrainFault::Refused) => CloseReason::Provider,
            Self::Voice(fault) => fault.reason(),
            _ => CloseReason::Ended,
        }
    }
}

/// One untrusted server frame as a strict JSON object with a short printable `type`.
pub fn parse_event(text: &str, max: usize) -> Result<Value, ConnFault> {
    if text.len() > max {
        return Err(ConnFault::TooLarge);
    }
    let value = crate::parse_json(text.as_bytes()).ok_or(ConnFault::Malformed)?;
    let typed = value
        .as_object()
        .and_then(|o| o.get("type"))
        .and_then(Value::as_str)
        .is_some_and(|t| {
            !t.is_empty() && t.len() <= 128 && t.bytes().all(|b| b.is_ascii_graphic())
        });
    if typed {
        Ok(value)
    } else {
        Err(ConnFault::Malformed)
    }
}

/// One untrusted server message of Gemini Live as a strict JSON object: its messages have no `type`.
pub fn parse_message(text: &str, max: usize) -> Result<Value, ConnFault> {
    if text.len() > max {
        return Err(ConnFault::TooLarge);
    }
    crate::parse_json(text.as_bytes())
        .filter(Value::is_object)
        .ok_or(ConnFault::Malformed)
}

// --- the link both owners share ------------------------------------------------------------------------------------

struct Link<T: Transport> {
    transport: T,
    limits: Limits,
    cancel: Cancel,
    clock: Clock,
    open: bool,
    /// The longest wait at once.
    slice: Duration,
    parse: fn(&str, usize) -> Result<Value, ConnFault>,
}

impl<T: Transport> Link<T> {
    fn new(transport: T, options: Options) -> Self {
        Self {
            slice: if transport.hears(options.cancel.bell()) {
                REST
            } else {
                options.limits.poll
            },
            transport,
            limits: options.limits,
            cancel: options.cancel,
            clock: options.clock,
            open: true,
            parse: parse_event,
        }
    }

    fn now(&self) -> Instant {
        (self.clock)()
    }

    fn shut(&mut self) {
        if std::mem::take(&mut self.open) {
            self.transport.close();
        }
    }

    fn fail(&mut self, fault: ConnFault) -> ConnFault {
        self.shut();
        fault
    }

    fn check(&mut self) -> Result<(), ConnFault> {
        if !self.open {
            return Err(ConnFault::Closed);
        }
        if self.cancel.is_cancelled() {
            return Err(self.fail(ConnFault::Cancelled));
        }
        Ok(())
    }

    /// Every frame or none: the batch is checked against its bounds before the first is sent.
    fn send_all(&mut self, wires: &[Wire]) -> Result<(), ConnFault> {
        self.check()?;
        if wires.is_empty() {
            return Ok(());
        }
        let bytes: usize = wires.iter().map(|w| w.as_str().len()).sum();
        if wires.len() > self.limits.max_batch_frames || bytes > self.limits.max_batch_bytes {
            return Err(self.fail(ConnFault::Backlog));
        }
        if wires
            .iter()
            .any(|w| w.as_str().len() > self.limits.max_frame)
        {
            return Err(self.fail(ConnFault::TooLarge));
        }
        let deadline = self.now() + self.limits.send_timeout;
        for wire in wires {
            self.check()?;
            if let Err(fault) = self.transport.send(wire.as_str(), deadline) {
                return Err(self.fail(ConnFault::Transport(fault)));
            }
        }
        Ok(())
    }

    fn recv_event(&mut self, deadline: Instant) -> Result<Option<Value>, ConnFault> {
        self.check()?;
        match self.transport.recv(deadline) {
            Ok(None) => Ok(None),
            Ok(Some(text)) => match (self.parse)(&text, self.limits.max_frame) {
                Ok(event) => Ok(Some(event)),
                Err(fault) => Err(self.fail(fault)),
            },
            Err(fault) => Err(self.fail(ConnFault::Transport(fault))),
        }
    }

    /// Sends the first `session.update` and feeds events to `step` until it is ready.
    fn setup(
        &mut self,
        first: Wire,
        mut step: impl FnMut(&Value) -> Result<bool, SetupFault>,
    ) -> Result<(), ConnFault> {
        self.send_all(&[first])?;
        let deadline = self.now() + self.limits.setup_timeout;
        let mut seen = 0;
        loop {
            let now = self.now();
            if now >= deadline {
                return Err(self.fail(ConnFault::SetupTimedOut));
            }
            let received = self
                .recv_event((now + self.slice).min(deadline))
                .map_err(|fault| match fault {
                    // Nothing but the setup was sent so far, so the value is one of its.
                    ConnFault::Transport(TransportFault::BadValue) => {
                        ConnFault::Setup(SetupFault::Refused)
                    }
                    other => other,
                });
            let Some(event) = received? else {
                continue;
            };
            // The final receive can finish after cancellation or the setup
            // deadline. Do not hand the caller a live session in either case.
            self.check()?;
            if self.now() >= deadline {
                return Err(self.fail(ConnFault::SetupTimedOut));
            }
            seen += 1;
            if seen > MAX_SETUP_EVENTS {
                return Err(self.fail(ConnFault::Backlog));
            }
            match step(&event) {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(fault) => return Err(self.fail(ConnFault::Setup(fault))),
            }
        }
    }
}

impl<T: Transport> Drop for Link<T> {
    fn drop(&mut self) {
        self.shut();
    }
}

// --- the voice ------------------------------------------------------------------------------------------------------

/// The reducer of one connection, fixed when it opens.
enum Voice {
    Realtime(Box<Session>),
    Gemini(Box<gemini::Session>),
}

type Steps = Result<Vec<Step>, voice::Fault>;

macro_rules! each {
    ($voice:expr, $session:ident => $act:expr) => {
        match $voice {
            Voice::Realtime($session) => $act,
            Voice::Gemini($session) => $act,
        }
    };
}

impl Voice {
    fn setup(&mut self, event: &Value) -> Result<bool, SetupFault> {
        each!(self, s => s.setup(event))
    }

    fn renew_after(&self) -> Duration {
        each!(self, s => s.renew_after())
    }

    fn keep_alive_after(&self) -> Duration {
        each!(self, s => s.keep_alive_after())
    }

    fn receive(&mut self, event: &Value) -> Steps {
        each!(self, s => s.receive(event))
    }

    fn words_timed_out(&mut self, turn: TurnId) -> Steps {
        each!(self, s => s.words_timed_out(turn))
    }

    fn speech_start(&mut self) -> Steps {
        each!(self, s => s.speech_start())
    }

    fn audio(&mut self, pcm16_16k: &[u8]) -> Steps {
        each!(self, s => s.audio(pcm16_16k))
    }

    fn speech_end(&mut self) -> Steps {
        each!(self, s => s.speech_end())
    }

    fn interrupt_playback(&mut self) -> Steps {
        each!(self, s => s.interrupt_playback())
    }

    fn keep_alive(&mut self) -> Steps {
        each!(self, s => s.keep_alive())
    }

    fn tool_result(&mut self, call_id: &str, result: &str) -> Steps {
        each!(self, s => s.tool_result(call_id, result))
    }

    fn respond(&mut self, call_id: &str, result: &str) -> Steps {
        each!(self, s => s.respond(call_id, result))
    }

    fn close(&mut self) -> Vec<Step> {
        each!(self, s => s.close())
    }

    fn picture(&mut self, picture: Picture, jpeg: &[u8]) -> Steps {
        each!(self, s => s.picture(picture, jpeg))
    }

    fn context(&mut self, summary: &str) -> Steps {
        each!(self, s => s.context(summary))
    }

    fn note(&mut self, text: &str) -> Steps {
        each!(self, s => s.note(text))
    }

    fn set_task(&mut self, task: Option<TaskView>) {
        each!(self, s => s.set_task(task))
    }

    fn share_idle_screen(&mut self, on: bool) {
        each!(self, s => s.share_idle_screen(on))
    }

    // Only Gemini reads out a text that is nobody's sentence.
    fn say(&mut self, text: &str) -> Steps {
        match self {
            Self::Realtime(_) => Ok(Vec::new()),
            Self::Gemini(s) => s.say(text),
        }
    }

    // Gemini writes down its own sentences.
    fn written_down(&mut self, turn: TurnId, text: Option<String>, usd: f64) -> Steps {
        match self {
            Self::Realtime(s) => s.written_down(turn, text, usd),
            Self::Gemini(_) => Ok(Vec::new()),
        }
    }
}

/// The request whose answer is waited for.
struct Asked {
    turn: TurnId,
    /// What it counts as unless its answer says otherwise.
    usd: f64,
    until: Instant,
}

/// What came of one sentence: its words, or None without, and the cost.
type Settled = (TurnId, Option<String>, f64);

/// The sentences being written down for one connection: one asked for, and those behind it in the order they were said.
/// Each belongs to a sentence whose reply is pending, so there are never more than the session keeps.
struct Desk {
    scribe: Box<dyn Scribe>,
    /// Its answers ring the connection's bell.
    rings: bool,
    asked: Option<Asked>,
    waiting: VecDeque<(TurnId, words::Sentence)>,
}

impl Desk {
    fn new(scribe: Box<dyn Scribe>, bell: &Bell) -> Self {
        Self {
            rings: scribe.rings(bell),
            scribe,
            asked: None,
            waiting: VecDeque::new(),
        }
    }

    /// Asks for the next sentence once nothing is asked for. One that could not be sent is settled at once, for nothing.
    fn ask(&mut self, now: Instant) -> Option<Settled> {
        if self.asked.is_some() {
            return None;
        }
        let (turn, sentence) = self.waiting.pop_front()?;
        match self.scribe.start(turn, sentence.body(), words::TIMEOUT) {
            Ok(()) => {
                self.asked = Some(Asked {
                    turn,
                    usd: sentence.estimate(),
                    until: now + words::TIMEOUT,
                });
                None
            }
            Err(_) => Some((turn, None, 0.0)),
        }
    }

    /// The sentence asked for, once it was answered or its time is over. An answer for any other changes nothing.
    fn settle(&mut self, now: Instant) -> Option<Settled> {
        let asked = self.asked.as_ref()?;
        let answer = if now >= asked.until {
            self.scribe.cancel();
            None
        } else {
            let (turn, answer) = self.scribe.poll()?;
            if turn != asked.turn {
                return None;
            }
            answer.ok().and_then(|bytes| words::read(&bytes))
        };
        let Asked { turn, usd, .. } = self.asked.take()?;
        Some(match answer {
            Some(words) => (turn, Some(words.text), words.usd.unwrap_or(usd)),
            None => (turn, None, usd), // it may be billed all the same
        })
    }

    /// The sentence is waited for no longer. What it cost, or None if it is not here.
    fn give_up(&mut self, turn: TurnId) -> Option<f64> {
        if self.asked.as_ref().is_some_and(|asked| asked.turn == turn) {
            self.scribe.cancel();
            return self.asked.take().map(|asked| asked.usd);
        }
        let at = self.waiting.iter().position(|(id, _)| *id == turn)?;
        self.waiting.remove(at).map(|_| 0.0)
    }

    /// The connection ends: everything here is dropped. What the request that was running counts as.
    fn clear(&mut self) -> Option<f64> {
        self.waiting.clear();
        self.scribe.cancel();
        self.asked.take().map(|asked| asked.usd)
    }
}

/// A voice session on its connection: sentences in, typed [`LiveEvent`]s out, usage charged to its budget.
pub struct VoiceConnection<T: Transport> {
    link: Link<T>,
    session: Voice,
    budget: Budget,
    timers: Vec<(TurnId, Instant)>,
    opened: Instant,
    /// Only on OpenRouter.
    desk: Option<Desk>,
}

impl<T: Transport> VoiceConnection<T> {
    /// Sets up a voice session on a transport connected to [`Endpoint::openai`]. Nothing is sent without cloud voice
    /// consent, a budget left and the right endpoint; a refusal closes the transport.
    pub fn open(
        transport: T,
        consent: Consent,
        setup: Setup,
        budget: Budget,
        options: Options,
    ) -> Result<Self, ConnFault> {
        let mut link = Link::new(transport, options);
        link.check()?;
        if link.transport.endpoint().service() != Service::OpenAi {
            return Err(link.fail(ConnFault::WrongEndpoint));
        }
        Self::begin(link, budget, || {
            let (session, first) = Session::open(consent, setup)?;
            Ok((Voice::Realtime(Box::new(session)), first))
        })
    }

    /// The same on Qwen, billed at the prices of `expected`'s region. The transport must have reached exactly `expected`,
    /// workspace included; consent that shares the screen is refused without a task ([`voice::Fault::AudioOnly`]).
    pub fn open_qwen(
        transport: T,
        expected: &Endpoint,
        consent: Consent,
        setup: Setup,
        budget: Budget,
        options: Options,
    ) -> Result<Self, ConnFault> {
        let mut link = Link::new(transport, options);
        link.check()?;
        match expected.service() {
            Service::Qwen(region) if link.transport.endpoint() == expected => {
                Self::begin(link, budget, || {
                    let (session, first) = Session::open_qwen(region, consent, setup)?;
                    Ok((Voice::Realtime(Box::new(session)), first))
                })
            }
            _ => Err(link.fail(ConnFault::WrongEndpoint)),
        }
    }

    /// The same on Gemini Live, on a transport connected to [`Endpoint::gemini`]: always [`gemini::MODEL`], billed at its
    /// prices. Without a task it only talks, and consent that shares the screen is refused
    /// ([`voice::Fault::AudioOnly`]).
    pub fn open_gemini(
        transport: T,
        consent: Consent,
        setup: Setup,
        budget: Budget,
        options: Options,
    ) -> Result<Self, ConnFault> {
        let mut link = Link::new(transport, options);
        link.parse = parse_message;
        link.check()?;
        if link.transport.endpoint() != &Endpoint::gemini() {
            return Err(link.fail(ConnFault::WrongEndpoint));
        }
        Self::begin(link, budget, || {
            let (session, first) = gemini::Session::open(consent, setup)?;
            Ok((Voice::Gemini(Box::new(session)), first))
        })
    }

    /// The OpenAI voice relayed by OpenRouter, on a transport connected to [`Endpoint::openrouter`], at OpenAI's prices.
    /// `scribe` posts each sentence to [`words::URL`] for its words, which a call needs to be passed on. Without a task it
    /// only talks, and consent that shares the screen is refused ([`voice::Fault::AudioOnly`]).
    pub fn open_openrouter(
        transport: T,
        scribe: Box<dyn Scribe>,
        consent: Consent,
        setup: Setup,
        budget: Budget,
        options: Options,
    ) -> Result<Self, ConnFault> {
        let mut link = Link::new(transport, options);
        link.check()?;
        if link.transport.endpoint() != &Endpoint::openrouter() || scribe.url() != words::URL {
            return Err(link.fail(ConnFault::WrongEndpoint));
        }
        let mut connection = Self::begin(link, budget, || {
            let (session, first) = Session::open_openrouter(consent, setup)?;
            Ok((Voice::Realtime(Box::new(session)), first))
        })?;
        connection.desk = Some(Desk::new(scribe, connection.link.cancel.bell()));
        Ok(connection)
    }

    fn begin(
        mut link: Link<T>,
        budget: Budget,
        open: impl FnOnce() -> Result<(Voice, Wire), voice::Fault>,
    ) -> Result<Self, ConnFault> {
        if budget.exhausted() {
            return Err(link.fail(ConnFault::Capped));
        }
        let (mut session, first) = match open() {
            Ok(opened) => opened,
            Err(fault) => return Err(link.fail(ConnFault::Voice(fault))),
        };
        link.setup(first, |event| session.setup(event))?;
        let opened = link.now();
        Ok(Self {
            link,
            session,
            budget,
            timers: Vec::new(),
            opened,
            desk: None,
        })
    }

    pub fn budget(&self) -> &Budget {
        &self.budget
    }

    pub fn is_open(&self) -> bool {
        self.link.open
    }

    /// Whether the session should be closed between sentences and opened again ([`Session::renew_after`]), or Gemini
    /// said that it will close it.
    pub fn renew_due(&self) -> bool {
        self.renew_in().is_zero()
    }

    /// How long until [`Self::renew_due`].
    pub fn renew_in(&self) -> Duration {
        let age = self.link.now().saturating_duration_since(self.opened);
        self.session.renew_after().saturating_sub(age)
    }

    /// How long the connection may carry nothing before [`Self::keep_alive`]: the services differ.
    pub fn keep_alive_after(&self) -> Duration {
        self.session.keep_alive_after()
    }

    /// When the next words-wait or transcription ends, for the caller's wake-up.
    pub fn next_deadline(&self) -> Option<Instant> {
        let asked = self.desk.as_ref().and_then(|desk| desk.asked.as_ref());
        let timers = self.timers.iter().map(|(_, at)| *at);
        timers.chain(asked.map(|asked| asked.until)).min()
    }

    /// The longest wait at once: a short one while something works for it that rings no bell.
    fn slice(&self) -> Duration {
        let unheard = |desk: &Desk| desk.asked.is_some() && !desk.rings;
        if self.desk.as_ref().is_some_and(unheard) {
            self.link.slice.min(self.link.limits.poll)
        } else {
            self.link.slice
        }
    }

    /// Ends the session and stops what is still being written down. What either still owes is charged, here alone, and
    /// returned.
    fn settle(&mut self) -> Vec<LiveEvent> {
        let mut owed = Vec::new();
        for step in self.session.close() {
            if let Step::Emit(LiveEvent::Usage(usage)) = step {
                owed.push(usage);
            }
        }
        let asked = self.desk.as_mut().and_then(Desk::clear);
        owed.extend(asked.map(voice::transcription));
        self.timers.clear();
        for usage in &owed {
            self.budget.charge(usage.usd);
        }
        owed.into_iter().map(LiveEvent::Usage).collect()
    }

    fn fatal(&mut self, fault: ConnFault) -> ConnFault {
        self.settle();
        self.link.fail(fault)
    }

    fn gate(&mut self, asks_reply: bool) -> Result<(), ConnFault> {
        if let Err(fault) = self.link.check() {
            if fault == ConnFault::Cancelled {
                self.settle();
            }
            return Err(fault);
        }
        if asks_reply && self.budget.exhausted() {
            return Err(self.fatal(ConnFault::Capped));
        }
        Ok(())
    }

    fn run(&mut self, steps: Result<Vec<Step>, voice::Fault>) -> Result<Vec<LiveEvent>, ConnFault> {
        let steps = match steps {
            Ok(steps) => steps,
            // Nothing was sent and the session goes on.
            Err(fault @ (voice::Fault::NoSpeech | voice::Fault::TooLarge)) => {
                return Err(ConnFault::Voice(fault))
            }
            Err(fault) => return Err(self.fatal(ConnFault::Voice(fault))),
        };
        let now = self.link.now();
        let mut wires = Vec::new();
        let mut events = Vec::new();
        let mut said = None;
        for step in steps {
            match step {
                Step::WriteDown { turn, sentence } => said = Some((turn, sentence)),
                Step::Send(wire) => wires.push(wire),
                Step::Emit(event) => {
                    if let LiveEvent::Usage(usage) = &event {
                        self.budget.charge(usage.usd);
                    }
                    events.push(event);
                }
                Step::WaitForWords { turn, after } => {
                    if self.timers.len() >= MAX_TIMERS {
                        return Err(self.fatal(ConnFault::Backlog));
                    }
                    self.timers.push((turn, now + after));
                }
            }
        }
        // Ending a turn may both report its usage and queue a spoken
        // continuation. Apply the charge before sending any of those frames.
        if self.budget.exhausted() {
            return Err(self.fatal(ConnFault::Capped));
        }
        if let Err(fault) = self.link.send_all(&wires) {
            return Err(self.fatal(fault));
        }
        // Only a sentence that went whole. The next pump asks for it, so that this never holds up the microphone.
        if let Some(desk) = &mut self.desk {
            desk.waiting.extend(said);
        }
        Ok(events)
    }

    /// Takes the words that came and asks for the next sentence's.
    fn write_down(&mut self, now: Instant) -> Result<Vec<LiveEvent>, ConnFault> {
        let mut events = Vec::new();
        let mut settled = self.desk.as_mut().and_then(|desk| desk.settle(now));
        loop {
            if let Some((turn, text, usd)) = settled {
                let steps = self.session.written_down(turn, text, usd);
                events.extend(self.run(steps)?);
            }
            // Nothing rings for a sentence that could not be asked for, so the one behind it has its turn before the wait.
            settled = self.desk.as_mut().and_then(|desk| desk.ask(now));
            if settled.is_none() {
                return Ok(events);
            }
        }
    }

    /// A words-wait is over. A request still running for that sentence is stopped, and counts as one that failed.
    fn words_over(&mut self, turn: TurnId) -> Result<Vec<LiveEvent>, ConnFault> {
        let owed = self.desk.as_mut().and_then(|desk| desk.give_up(turn));
        let steps = match owed {
            Some(usd) => self.session.written_down(turn, None, usd),
            None => self.session.words_timed_out(turn),
        };
        self.run(steps)
    }

    /// The local detector heard the person begin.
    pub fn speech_start(&mut self) -> Result<Vec<LiveEvent>, ConnFault> {
        self.gate(true)?;
        let steps = self.session.speech_start();
        self.run(steps)
    }

    /// 16 kHz PCM16 the caller's device gave, while a sentence is said.
    pub fn audio(&mut self, pcm16_16k: &[u8]) -> Result<Vec<LiveEvent>, ConnFault> {
        self.gate(false)?;
        let steps = self.session.audio(pcm16_16k);
        self.run(steps)
    }

    /// One JPEG with the sentence being said, after some of its speech: at most one a sentence, only while the person
    /// shares that picture ([`Picture`]) and the task last told ([`Self::set_task`]) is as the picture needs it. One that
    /// may not go changes nothing.
    pub fn picture(&mut self, picture: Picture, jpeg: &[u8]) -> Result<Vec<LiveEvent>, ConnFault> {
        self.gate(false)?;
        let steps = self.session.picture(picture, jpeg);
        self.run(steps)
    }

    /// The running task's picture ([`Picture::Task`]).
    pub fn frame(&mut self, jpeg: &[u8]) -> Result<Vec<LiveEvent>, ConnFault> {
        self.picture(Picture::Task, jpeg)
    }

    /// The person's own choice to show the whole screen while no task runs ([`Picture::Idle`]), never command or model
    /// data. It is off until this is called, also with [`Consent::screen`].
    pub fn share_idle_screen(&mut self, on: bool) {
        self.session.share_idle_screen(on);
    }

    /// The sentence ended: committed, and its reply asked for.
    pub fn speech_end(&mut self) -> Result<Vec<LiveEvent>, ConnFault> {
        self.gate(true)?;
        let steps = self.session.speech_end();
        self.run(steps)
    }

    pub fn interrupt_playback(&mut self) -> Result<Vec<LiveEvent>, ConnFault> {
        self.gate(false)?;
        let steps = self.session.interrupt_playback();
        self.run(steps)
    }

    /// What the person said before, as context the model does not answer. Not sent where notes are not taken
    /// ([`Service::capabilities`]).
    pub fn context(&mut self, summary: &str) -> Result<Vec<LiveEvent>, ConnFault> {
        self.gate(false)?;
        if summary.len() > MAX_NOTE {
            return Err(ConnFault::TooLarge);
        }
        let steps = self.session.context(summary);
        self.run(steps)
    }

    /// A line of status the model does not answer: only what the person agreed to have told. Not sent where notes are not
    /// taken.
    pub fn note(&mut self, text: &str) -> Result<Vec<LiveEvent>, ConnFault> {
        self.gate(false)?;
        if text.len() > MAX_NOTE {
            return Err(ConnFault::TooLarge);
        }
        let steps = self.session.note(text);
        self.run(steps)
    }

    /// The task as it is now, told before the next sentence. The words of its question and its progress go only with
    /// [`Consent::screen`]: give them here all the same, so that the model knows that a question may be answered aloud.
    pub fn set_task(&mut self, task: Option<TaskView>) {
        self.session.set_task(task);
    }

    pub fn keep_alive(&mut self) -> Result<Vec<LiveEvent>, ConnFault> {
        self.gate(false)?;
        let steps = self.session.keep_alive();
        self.run(steps)
    }

    /// The caller's result of a call; the model says nothing after it.
    pub fn tool_result(
        &mut self,
        call_id: &str,
        result: &str,
    ) -> Result<Vec<LiveEvent>, ConnFault> {
        self.gate(false)?;
        if call_id.len() > 256 || result.len() > MAX_NOTE {
            return Err(ConnFault::TooLarge);
        }
        let steps = self.session.tool_result(call_id, result);
        self.run(steps)
    }

    /// The caller's result of a call the model answers aloud, in a reply of its own.
    pub fn respond(&mut self, call_id: &str, result: &str) -> Result<Vec<LiveEvent>, ConnFault> {
        self.gate(true)?;
        if call_id.len() > 256 || result.len() > MAX_NOTE {
            return Err(ConnFault::TooLarge);
        }
        let steps = self.session.respond(call_id, result);
        self.run(steps)
    }

    /// A text of this computer to read out, at most [`MAX_SAID`], on Gemini between sentences only. Elsewhere, while the
    /// person speaks or while a reply is owed, nothing is sent and no reply comes. The text goes to the provider: only
    /// what the person agreed to have read out, without keys.
    pub fn say(&mut self, text: &str) -> Result<Vec<LiveEvent>, ConnFault> {
        self.gate(true)?;
        if text.len() > MAX_SAID {
            return Err(ConnFault::TooLarge);
        }
        let steps = self.session.say(text);
        self.run(steps)
    }

    /// [`Self::pump_for`] at most [`Limits::poll`].
    pub fn pump(&mut self) -> Result<Vec<LiveEvent>, ConnFault> {
        self.pump_for(self.link.limits.poll)
    }

    /// Ends words-waits that are due, then takes the frames that came. While there is nothing to return it waits for the
    /// first: until the next words-wait ends or the bell of [`Options::cancel`] rings, and not longer than `longest`.
    pub fn pump_for(&mut self, longest: Duration) -> Result<Vec<LiveEvent>, ConnFault> {
        self.gate(false)?;
        let mut events = Vec::new();
        let now = self.link.now();
        let (due, waiting): (Vec<_>, Vec<_>) =
            self.timers.drain(..).partition(|(_, at)| *at <= now);
        self.timers = waiting;
        for (turn, _) in due {
            events.extend(self.words_over(turn)?);
        }
        events.extend(self.write_down(now)?);
        let mut deadline = now;
        if events.is_empty() {
            deadline += longest.min(self.slice());
            deadline = self
                .next_deadline()
                .map_or(deadline, |due| due.clamp(now, deadline));
        }
        for _ in 0..self.link.limits.max_pump_frames {
            let event = match self.link.recv_event(deadline) {
                Ok(Some(event)) => event,
                Ok(None) => break,
                Err(fault) => return Err(self.fatal(fault)),
            };
            let steps = self.session.receive(&event);
            events.extend(self.run(steps)?);
            deadline = self.link.now();
        }
        Ok(events)
    }

    /// Ends the session: replies still owed are billed, and the connection is closed.
    pub fn stop(&mut self) -> Vec<LiveEvent> {
        if !self.link.open {
            return Vec::new();
        }
        let mut events = self.settle();
        self.link.shut();
        events.push(LiveEvent::Closed(CloseReason::Ended));
        events
    }
}

// --- the task model -------------------------------------------------------------------------------------------------

/// The task model's conversation on its connection. A [`Reply`]'s calls are wishes for the caller's gate.
pub struct BrainConnection<T: Transport> {
    link: Link<T>,
    wire: BrainWire,
}

impl<T: Transport> BrainConnection<T> {
    /// Sets up the task model on a transport connected to its provider's endpoint.
    pub fn open(
        transport: T,
        provider: Provider,
        instructions: &str,
        tools: &[Tool],
        options: Options,
    ) -> Result<Self, ConnFault> {
        let mut link = Link::new(transport, options);
        link.check()?;
        let expected = match provider {
            Provider::OpenAi => Service::OpenAi,
            Provider::Qwen(region) => Service::Qwen(region),
        };
        if link.transport.endpoint().service() != expected {
            return Err(link.fail(ConnFault::WrongEndpoint));
        }
        let (mut wire, first) = BrainWire::open(provider, instructions, tools);
        link.setup(first, |event| wire.setup(event))?;
        Ok(Self { link, wire })
    }

    pub fn model(&self) -> &'static str {
        self.wire.model()
    }

    pub fn is_open(&self) -> bool {
        self.link.open
    }

    /// Whether the next task turn should start again from a record.
    pub fn grown(&self, context_tokens: u64) -> bool {
        self.wire.grown(context_tokens)
    }

    fn brain(&mut self, fault: BrainFault) -> ConnFault {
        match fault {
            BrainFault::Capped => ConnFault::Capped,
            BrainFault::Closed
            | BrainFault::Refused
            | BrainFault::InvalidUsage
            | BrainFault::TimedOut => {
                self.wire.close();
                self.link.fail(ConnFault::Brain(fault))
            }
            _ => ConnFault::Brain(fault),
        }
    }

    fn send(&mut self, wires: Result<Vec<Wire>, BrainFault>) -> Result<(), ConnFault> {
        let wires = wires.map_err(|fault| self.brain(fault))?;
        if let Err(fault) = self.link.send_all(&wires) {
            self.wire.close();
            return Err(fault);
        }
        Ok(())
    }

    /// The request, a change to it, or a note of this computer's.
    pub fn text(&mut self, text: &str) -> Result<(), ConnFault> {
        self.link.check()?;
        if text.len() > MAX_REQUEST {
            return Err(ConnFault::TooLarge);
        }
        let wire = self.wire.text(text).map(|w| vec![w]);
        self.send(wire)
    }

    /// The result of a call the model made, after the caller's gate decided it.
    pub fn output(&mut self, call_id: &str, text: &str) -> Result<(), ConnFault> {
        self.link.check()?;
        if call_id.len() > 256 || text.len() > MAX_NOTE {
            return Err(ConnFault::TooLarge);
        }
        let wire = self.wire.output(call_id, text).map(|w| vec![w]);
        self.send(wire)
    }

    /// A picture of the window an action read, as base64 PNG or JPEG.
    pub fn picture(&mut self, b64: &str) -> Result<(), ConnFault> {
        self.link.check()?;
        let wires = self.wire.picture(b64);
        self.send(wires)
    }

    /// One task turn: asks for the next reply while the budget allows and waits for it whole, at most
    /// [`Limits::reply_timeout`]. A timeout, refusal or cancellation closes the connection; nothing is retried.
    pub fn ask(&mut self, budget: &mut Budget) -> Result<Reply, ConnFault> {
        self.link.check()?;
        let wire = self.wire.reply(budget).map(|w| vec![w]);
        self.send(wire)?;
        let timeout = self.link.limits.reply_timeout.min(brain::REPLY_TIMEOUT);
        let deadline = self.link.now() + timeout;
        for _ in 0..MAX_REPLY_EVENTS {
            let now = self.link.now();
            if now >= deadline {
                let fault = self.wire.timed_out();
                return Err(self.link.fail(ConnFault::Brain(fault)));
            }
            let event = match self.link.recv_event((now + self.link.slice).min(deadline)) {
                Ok(Some(event)) => event,
                Ok(None) => continue,
                Err(fault) => {
                    self.wire.close();
                    return Err(fault);
                }
            };
            // Account for a matching final usage report even if the receive
            // crossed a stop or deadline. Never release the late proposal.
            let result = self.wire.receive(&event, budget);
            if let Err(fault) = self.link.check() {
                self.wire.close();
                return Err(fault);
            }
            if self.link.now() >= deadline {
                let fault = self.wire.timed_out();
                return Err(self.link.fail(ConnFault::Brain(fault)));
            }
            match result {
                Ok(Some(reply)) => return Ok(reply),
                Ok(None) => {}
                Err(fault) => return Err(self.brain(fault)),
            }
        }
        self.wire.close();
        Err(self.link.fail(ConnFault::Backlog))
    }

    pub fn stop(&mut self) {
        self.wire.close();
        self.link.shut();
    }
}

#[cfg(test)]
mod tests;
