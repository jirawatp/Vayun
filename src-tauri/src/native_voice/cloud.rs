//! A Realtime conversation, for a person who turned cloud voice on. What it may do is decided in
//! `native/voice-session`, the same for every provider. This worker gives that core its microphone, its connections, the
//! running task and the page, and never decides anything itself.
//!
//! * A spoken request, change or answer goes to the page, which does with it what its own buttons do, with the same
//!   questions. Voice itself only holds, stops and resumes a task, through `TaskControl`. A question is answered aloud
//!   only with "Approve confirmations by voice" on, and a picture or the words of a task leave only with their own box on.
//! * Core selects this worker, never a command: not in Private mode, for a remote client or in the demo. A strict
//!   `set_live_voice` for the selected provider starts it. Until then no key is read, no model loaded and nothing connected.
//! * `voice_ready`, on which `voice::duplex` opens the microphone, comes after the local speech models loaded. What is
//!   heard before the service accepted the session stays on this computer. Audio leaves it only between the detector's
//!   start and end, never in a sentence that is a short local command, and only while a connection is open.
//! * A lost connection is opened again, up to 30 s apart, for as long as voice is on. Nothing is sent twice.
//! * The switch, Private mode, or dropping the worker ends every connection at once, on the caller's thread. A device
//!   failure first holds the task. Core never waits.
//! * Spending is held to the hourly cap in the file all voices share, so neither the switch nor a restart
//!   renews it. An unreadable file counts as the cap reached.
//! * Events are the protocol's, in this app's own words. A key is in none, and what the person said only where the page
//!   shows it or acts on it. The log gets codes, sizes and times.

mod director;
mod hub;
mod inbox;
mod mailbox;
mod pictures;
mod playback;
mod talk;
#[cfg(all(test, any(feature = "qa-agent", not(feature = "qa-shell"))))]
mod tests;
mod wire;

use super::bar::{Provider, Shares};
use super::ear::Listener;
use super::realtime::{
    brain::Region,
    connection::{Cancel, ConnFault, Credential, Endpoint, Options, TransportFault, VoiceConnection},
    port::SetupFault,
    voice::{gemini, Consent, Fault, Setup, KEY_VARIABLE, OPENROUTER_KEY_VARIABLE},
    wire::Budget,
};
use super::{screen, transport, windows, Frame};
use crate::backend::AgentBackend;
use crate::mcp_native::parse_json;
use crate::native_agent::holds::VoiceFeed;
use crate::{dev_home, keys, login_env, proxy};
use director::{Director, Opening, Rooms};
use hub::Hub;
use inbox::{Control as Order, Refused};
use mailbox::{Control, Mailbox};
use serde_json::{json, Value};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use talk::{Asked, Line, Studio};
use vayun_speech::budget::Ledger;
use vayun_voice_session::{self as session, strings, Ear, Unreached};

const QWEN_MISSING: &str = "Check the DashScope workspace, region and key. Turn voice on again to retry.";
const MAX_COMMAND: usize = 256 * 1024;
/// A revoked conversation can still sit in a system call for some seconds. At most one may, next to a new one.
const CONVERSATIONS: usize = 2;
/// The longest id of a task or a question that a line may carry.
const MAX_ID: usize = 256;
/// How long one look at the network may keep what is to be sent waiting.
const POLL: Duration = Duration::from_millis(10);

const CAPPED: &str = "Cloud voice turned off: it reached $5.00 in the last hour";
const NO_KEY: &str = "GPT Realtime needs an OpenAI API key. Add one in Settings, then turn voice on again.";
const GEMINI_NO_KEY: &str = "Gemini Live needs a Gemini API key. Add one in Settings, then turn voice on again.";
const OPENROUTER_NO_KEY: &str =
    "GPT Realtime through OpenRouter needs an OpenRouter API key. Add one in Settings, then turn voice on again.";
const UNPRICED: &str = "Voice here uses gemini-4-live only. Remove VAYUN_LIVE_MODEL, then turn voice on again.";
const REFUSED: &str =
    "The voice service refused the session. Check the selected provider key and its access, then try again.";
const NOT_CONNECTED: &str = "Could not connect to the voice service. Turn voice on again to retry.";
/// Why a connection did not open, where it tells the person what to do.
const HELPFUL: [&str; 5] = [
    REFUSED,
    proxy::NOT_THROUGH,
    proxy::UNUSABLE,
    proxy::NO_TLS_TO_IT,
    transport::EXPOSED,
];
const NO_AUDIO: &str = "Voice is off: the microphone sent no sound.";
const CUT_OFF: &str = "Voice stopped. Turn it on again.";
const BAD_AUDIO: &str = "Voice is off: the microphone sent sound that could not be read.";
const NO_DEVICE: &str = "Cloud voice stopped. Turn on \"Let desktop apps access your microphone\" in Settings → Privacy & security → Microphone, check audio devices, then turn Cloud voice on again.";
const UNSUPPORTED: &str = "This voice request is not supported here.";
const BUSY: &str = "The last voice session is still closing. Try again in a few seconds.";

/// The languages of Settings as the transcription is told them (`languages.py`): a code for Gemini, and a description of
/// the speaker for the others.
const LANGUAGES: [(&str, &str, &str); 8] = [
    ("en", "en-US", "The speaker mostly talks in English."),
    ("th", "th-TH", "ผู้พูดใช้ภาษาไทยเป็นหลักและอาจพูดภาษาอังกฤษแทรกบ้าง"),
    ("zh-CN", "cmn-Hans-CN", "说话人主要讲普通话，有时夹杂英文。"),
    ("ja", "ja-JP", "話者は主に日本語で話し、ときどき英語を交えます。"),
    ("ko", "ko-KR", "화자는 주로 한국어로 말하고, 가끔 영어를 섞어 씁니다."),
    (
        "es",
        "es-ES",
        "La persona habla sobre todo en español y a veces mezcla palabras en inglés.",
    ),
    (
        "fr",
        "fr-FR",
        "La personne parle surtout en français et mélange parfois des mots anglais.",
    ),
    (
        "de",
        "de-DE",
        "Die Person spricht meist Deutsch und mischt manchmal englische Wörter ein.",
    ),
];

fn language(tag: &str) -> Option<&'static (&'static str, &'static str, &'static str)> {
    LANGUAGES.iter().find(|(known, ..)| *known == tag)
}

/// The person's language as this provider's transcription is told it.
fn language_hint(provider: Provider, tag: &str) -> Option<&'static str> {
    let (_, code, prompt) = language(tag)?;
    Some(if provider == Provider::Gemini { code } else { prompt })
}

fn event(kind: &'static str, fields: Value) -> String {
    let mut event = json!({"dir": "event", "type": kind});
    if let (Some(event), Value::Object(fields)) = (event.as_object_mut(), fields) {
        event.extend(fields);
    }
    line_of(event)
}

fn line_of(event: Value) -> String {
    crate::mcp_native::scrub::line(event)
}

fn state(provider: Provider, on: bool, connected: bool, spent: f64, reason: &str) -> String {
    let spent = (spent * 1e4).round() / 1e4;
    event(
        "live_voice",
        json!({"on": on, "connected": connected, "spent_usd": spent, "reason": reason, "voice_provider": provider.id()}),
    )
}

// --- this computer -------------------------------------------------------------------------------------------------

/// Kept for the life of the app: a charge that could not be written to the file still counts after voice is turned off
/// and on, or this worker is replaced.
static ACCOUNT: Mutex<Option<Ledger>> = Mutex::new(None);

/// Next to the app's MCP file, where the bridge keeps it too (`app_paths.app_directory`).
fn ledger_file() -> Option<PathBuf> {
    const NAME: &str = "live-voice-spend.jsonl";
    if let Some(file) = std::env::var_os("VAYUN_MCP_FILE") {
        return Some(PathBuf::from(file).with_file_name(NAME));
    }
    let data = dirs::data_dir()?.join(keys::SERVICE);
    let home = std::env::var(dev_home::VARIABLE).ok();
    Some(dev_home::folders(home.as_deref(), PathBuf::new(), data).1.join(NAME))
}

/// From where the app keeps its keys, never from a command. Each copy made here is overwritten.
fn credential(key: String) -> Option<Credential> {
    let mut key = key.into_bytes();
    let found = std::str::from_utf8(&key)
        .ok()
        .and_then(|key| Credential::new(key.trim().to_owned()));
    key.fill(0);
    std::hint::black_box(&key);
    found
}

/// The first settings of a connection.
fn setup(provider: Provider, opening: &session::Opening) -> Setup {
    let hint = opening.language.as_deref().and_then(|tag| language_hint(provider, tag));
    Setup {
        instructions: opening.instructions(),
        tools: opening.tools(),
        language_prompt: hint.map(str::to_owned),
        task: opening.task.clone(),
    }
}

fn refusal(fault: ConnFault) -> &'static str {
    match fault {
        ConnFault::Capped => CAPPED,
        ConnFault::Transport(TransportFault::Refused) | ConnFault::Setup(SetupFault::Refused) => REFUSED,
        ConnFault::Voice(Fault::UnpricedModel) => UNPRICED,
        _ => NOT_CONNECTED,
    }
}

/// Only settings that the service itself refused may be tried again without the person's language.
fn unreached(fault: ConnFault) -> (Unreached, &'static str) {
    let why = match fault {
        ConnFault::Setup(SetupFault::Refused) => Unreached::Refused,
        _ => Unreached::Failed,
    };
    (why, refusal(fault))
}

/// With a proxy in between, a connection that never opened is about the proxy first.
fn through_proxy(host: Option<&str>, fault: ConnFault) -> (Unreached, &'static str) {
    let network = matches!(
        fault,
        ConnFault::Transport(TransportFault::Failed | TransportFault::Timeout)
    );
    let (why, text) = unreached(fault);
    let proxy = host.filter(|_| network).and_then(transport::proxy_trouble);
    (why, proxy.unwrap_or(text))
}

impl From<Provider> for session::Provider {
    fn from(provider: Provider) -> Self {
        match provider {
            Provider::OpenAi => Self::OpenAi,
            Provider::Qwen => Self::Qwen,
            Provider::Gemini => Self::Gemini,
            Provider::OpenRouter => Self::OpenRouter,
        }
    }
}

struct Local {
    dir: PathBuf,
    provider: Provider,
    workspace: OnceLock<Endpoint>,
}

fn saved(name: &str) -> Option<String> {
    keys::find_key(name, &login_env::lookup, &keys::SystemVault)
}

impl Local {
    // Never consult the voice model or the control message for a hostname.
    // A reconfiguration during a retry requires a new voice worker.
    fn qwen(&self, lookup: impl Fn(&str) -> Option<String>) -> Option<(Endpoint, Credential)> {
        if self.provider != Provider::Qwen {
            return None;
        }
        let [key, region, workspace] = crate::brain::NEEDS;
        let region = Region::parse(&lookup(region)?)?;
        let endpoint = Endpoint::qwen(region, &lookup(workspace)?)?;
        if self.workspace.get_or_init(|| endpoint.clone()) != &endpoint {
            return None;
        }
        Some((endpoint, credential(lookup(key)?)?))
    }

    /// Where this voice connects to. Qwen's address is known once it was looked up.
    fn host(&self) -> Option<String> {
        let endpoint = match self.provider {
            Provider::OpenAi => Endpoint::openai(),
            Provider::Gemini => Endpoint::gemini(),
            Provider::OpenRouter => Endpoint::openrouter(),
            Provider::Qwen => self.workspace.get()?.clone(),
        };
        Some(endpoint.host().to_owned())
    }

    fn account<T>(&self, act: impl FnOnce(&mut Ledger) -> T) -> Option<T> {
        let mut account = ACCOUNT.lock().unwrap_or_else(|e| e.into_inner());
        if account.is_none() {
            *account = Some(Ledger::new(Some(ledger_file()?)));
        }
        account.as_mut().map(act)
    }
}

impl Studio for Local {
    type Socket = transport::WinHttpSocket;
    type Library = vayun_speech::sherpa::Runtime;

    fn provider(&self) -> Provider {
        self.provider
    }

    fn ready(&self) -> Result<(), &'static str> {
        if !windows::vad_ready(&self.dir) {
            return Err(strings::NO_VAD_MODEL);
        }
        if !windows::models_ready(&self.dir) {
            return Err(strings::NO_COMMAND_MODEL);
        }
        let (key, missing) = match self.provider {
            Provider::OpenAi => (saved(KEY_VARIABLE).and_then(credential), NO_KEY),
            Provider::Qwen => (self.qwen(saved).map(|(_, key)| key), QWEN_MISSING),
            Provider::Gemini => {
                if gemini::model(login_env::lookup(gemini::MODEL_VARIABLE).as_deref()).is_none() {
                    return Err(UNPRICED);
                }
                (saved(gemini::KEY_VARIABLE).and_then(credential), GEMINI_NO_KEY)
            }
            Provider::OpenRouter => (saved(OPENROUTER_KEY_VARIABLE).and_then(credential), OPENROUTER_NO_KEY),
        };
        key.map(drop).ok_or(missing)
    }

    fn library(&self) -> Option<Self::Library> {
        windows::library(&self.dir)
    }

    fn listener(&self, library: &Self::Library) -> Option<Box<dyn Listener>> {
        Some(Box::new(windows::silero(&self.dir, library)?))
    }

    fn ear(&self, library: &Self::Library) -> Option<Box<dyn Ear>> {
        Some(Box::new(windows::commands(&self.dir, library)?))
    }

    fn spent(&self) -> Option<(f64, f64)> {
        self.account(|book| book.snapshot(windows::clock()))
    }

    fn charge(&self, usd: f64) {
        // Nothing connects before `spent` opened the same account.
        self.account(|book| book.add(windows::clock(), usd));
    }

    fn connect(
        &self,
        opening: &session::Opening,
        shares: Shares,
        budget: Budget,
        cancel: &Cancel,
    ) -> Result<VoiceConnection<Self::Socket>, (Unreached, &'static str)> {
        let mut options = Options::new(cancel.clone());
        options.limits.poll = POLL;
        // The person's own switches gave this consent.
        let consent = Consent {
            cloud_voice: true,
            screen: shares.task,
        };
        let setup = setup(self.provider, opening);
        let result = match self.provider {
            Provider::OpenAi => transport::open_voice(consent, setup, budget, options, || {
                saved(KEY_VARIABLE).and_then(credential)
            }),
            Provider::Qwen => transport::open_qwen_voice(consent, setup, budget, options, || self.qwen(saved)),
            Provider::Gemini => {
                // Only ever a reason to refuse: it picks no model, address or key.
                let model = login_env::lookup(gemini::MODEL_VARIABLE);
                transport::open_gemini_voice(model.as_deref(), consent, setup, budget, options, || {
                    saved(gemini::KEY_VARIABLE).and_then(credential)
                })
            }
            // Its own key only: the OpenAI one is never sent to OpenRouter.
            Provider::OpenRouter => transport::open_openrouter_voice(consent, setup, budget, options, || {
                saved(OPENROUTER_KEY_VARIABLE).and_then(credential)
            }),
        };
        let mut connection = result.map_err(|fault| through_proxy(self.host().as_deref(), fault))?;
        connection.share_idle_screen(shares.idle);
        Ok(connection)
    }

    fn screen(&self, stop: &dyn Fn() -> bool) -> Option<Vec<u8>> {
        screen::main_display(stop)
    }
}

/// The conversations of this app.
static ROOMS: LazyLock<Arc<Rooms>> = LazyLock::new(Arc::default);

/// For the end of the app, once every conversation was ended: until what the connections cost is booked, and no longer
/// than `most`. False when one still hangs in a system call. Its last replies then count for nothing.
pub(crate) fn settle(most: Duration) -> bool {
    settled(&ROOMS, most)
}

fn settled(rooms: &Rooms, most: Duration) -> bool {
    let began = Instant::now();
    while !rooms.settled() {
        if began.elapsed() >= most {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
    true
}

// --- the worker ----------------------------------------------------------------------------------------------------

/// The worker for one opted-in person. `dir` is the folder with what comes beside the program, `language` the tag picked in Settings and
/// `shares` what `bar::shares` read of the person's choices. `emit` and `on_exit` are called only from the worker's own
/// thread, `on_exit` once. The feed is for the worker that runs tasks (`TaskControl::attach`), and stays good for as long
/// as this worker lives.
pub(crate) fn open(
    provider: Provider,
    dir: PathBuf,
    language: Option<String>,
    shares: Shares,
    emit: impl Fn(String) + Send + Sync + 'static,
    on_exit: impl FnOnce() + Send + 'static,
) -> io::Result<(Box<dyn AgentBackend>, VoiceFeed)> {
    let studio = Local {
        dir,
        provider,
        workspace: OnceLock::new(),
    };
    let backend = launch(studio, language, shares, emit, on_exit, ROOMS.clone())?;
    let feed = backend.hub.feed();
    Ok((Box::new(backend), feed))
}

fn launch<S: Studio>(
    studio: S,
    language: Option<String>,
    shares: Shares,
    emit: impl Fn(String) + Send + 'static,
    on_exit: impl FnOnce() + Send + 'static,
    rooms: Arc<Rooms>,
) -> io::Result<Backend> {
    let provider = studio.provider();
    let mailbox = Mailbox::default();
    let hub = Hub::new(mailbox.clone(), shares);
    let closed = Arc::new(AtomicBool::new(false));
    let (mail, desk, done) = (mailbox.clone(), hub.clone(), closed.clone());
    thread::Builder::new().name("vayun-cloud-voice".into()).spawn(move || {
        let mut director = Director::new(Arc::new(studio), mail.clone(), desk, emit);
        let worker = std::panic::AssertUnwindSafe(|| director.run());
        let broke = std::panic::catch_unwind(worker).is_err();
        done.store(true, Ordering::Release);
        mail.close();
        let mut on_exit = Some(on_exit);
        if let Some(exit) = on_exit.take_if(|_| broke) {
            exit();
        }
        // A "stop" said to a request that is on its way still counts, so the exit, which gives up the task, comes after.
        let end = std::panic::AssertUnwindSafe(|| director.linger(!broke));
        let _ = std::panic::catch_unwind(end);
        director.close();
        if let Some(exit) = on_exit {
            exit();
        }
    })?;
    Ok(Backend {
        provider,
        shares,
        language: language.filter(|tag| self::language(tag).is_some()),
        mailbox,
        hub,
        rooms,
        closed,
        private: false,
        live: None,
    })
}

/// Core calls this under its own locks: nothing here waits, reads a key or a file, or emits.
struct Backend {
    provider: Provider,
    /// What the saved settings allow. The switch may ask for less, never for more.
    shares: Shares,
    language: Option<String>,
    mailbox: Mailbox,
    hub: Hub,
    rooms: Arc<Rooms>,
    closed: Arc<AtomicBool>,
    private: bool,
    live: Option<Line>,
}

/// The switch as the overlay sends it: the sound it asks for, what it shares and the speaker's language, or why it is
/// not taken. A field this voice does not know, an address or a key among them, refuses the request.
fn request(provider: Provider, granted: Shares, msg: &Value) -> Result<Asked, &'static str> {
    let fields = msg.as_object().ok_or(UNSUPPORTED)?;
    let mut asked = Asked {
        sound: true,
        // The saved setting alone decides this one. No line asks for it.
        shares: Shares {
            early: granted.early,
            ..Shares::default()
        },
        language: None,
    };
    let agreed = |value: &Value, granted: bool| match value.as_bool() {
        Some(true) if !granted => Err(UNSUPPORTED),
        Some(on) => Ok(on),
        None => Err(UNSUPPORTED),
    };
    for (name, value) in fields {
        let known = match name.as_str() {
            "dir" | "type" | "on" => true,
            "voice_provider" => value == provider.id(),
            "voice_sound" => {
                asked.sound = value.as_bool().ok_or(UNSUPPORTED)?;
                true
            }
            "voice_screen" => {
                asked.shares.task = agreed(value, granted.task)?;
                true
            }
            "voice_screen_idle" => {
                asked.shares.idle = agreed(value, granted.idle)?;
                true
            }
            "voice_answers" => {
                asked.shares.answers = agreed(value, granted.answers)?;
                true
            }
            "voice_continuous" => !agreed(value, false)?,
            // Core puts the person's own setting here in place of the page's (`language::with_language`).
            "language" => {
                asked.language = value.as_str().map(str::to_owned);
                asked.language.as_deref().and_then(language).is_some()
            }
            _ => false,
        };
        if !known {
            return Err(UNSUPPORTED);
        }
    }
    if msg["on"] != true || msg["voice_provider"] != provider.id() {
        return Err(UNSUPPORTED);
    }
    Ok(asked)
}

/// A short id of a task or a question, or None.
fn id(value: &Value) -> Option<String> {
    let id = value.as_str().filter(|id| !id.is_empty() && id.len() <= MAX_ID)?;
    Some(id.to_owned())
}

/// What the page did not pass on to the task, or None for a line that is not exactly that.
fn refused(msg: &Value) -> Option<Refused> {
    let why = msg["why"].as_str()?;
    if !matches!(why, "look" | "busy" | "gone" | "off") {
        return None;
    }
    let task = id(&msg["task"])?;
    match msg["what"].as_str()? {
        "answer" => Some(Refused::Answer(id(&msg["id"])?)),
        "steer" => Some(Refused::Steer(task)),
        _ => None,
    }
}

/// What the page says when the microphone or the speaker stopped (`session.device_failure`): the switch of Windows only
/// for a denial, or when nothing says why, and else the device's own words.
fn device_failure(msg: &Value) -> String {
    let told = msg["reason"].as_str().filter(|_| msg["denied"] != true).unwrap_or("");
    let told = told.split_whitespace().collect::<Vec<_>>().join(" ");
    let told: String = told.chars().take(240).collect();
    match told.trim_end_matches([' ', '.']) {
        "" => NO_DEVICE.to_owned(),
        why => format!("Cloud voice stopped: {why}. Check audio devices, then turn Cloud voice on again."),
    }
}

impl Backend {
    fn control(&mut self, control: Control) -> io::Result<()> {
        if self.mailbox.control(control) {
            return Ok(());
        }
        self.shutdown();
        Err(io::ErrorKind::BrokenPipe.into())
    }

    /// One thing for the conversation of the moment. One that takes nothing more is looked at.
    fn order(&mut self, order: Order) -> io::Result<()> {
        match &self.live {
            Some(live) if !live.inbox.control(order) => {
                let id = live.id;
                self.control(Control::Watch(id))
            }
            _ => Ok(()),
        }
    }

    /// Every connection of the conversation is given up before this returns. False when none was on.
    fn end(&mut self, order: Order) -> bool {
        let Some(live) = self.live.take() else { return false };
        live.inbox.control(order);
        live.cancels.cancel_all();
        true
    }

    /// Something else than the switch ends it. Nothing of a task reaches it any more either.
    fn revoke(&mut self, reason: &'static str) -> io::Result<()> {
        self.hub.mute();
        if self.end(Order::Closed(reason)) {
            self.control(Control::Revoke(reason))
        } else {
            Ok(())
        }
    }

    fn shutdown(&mut self) {
        self.hub.mute();
        self.end(Order::Closed(CUT_OFF));
        self.closed.store(true, Ordering::Release);
        self.mailbox.close();
    }

    fn open(&mut self, msg: &Value) -> io::Result<()> {
        self.end(Order::Off("replaced"));
        let mut asked = match request(self.provider, self.shares, msg) {
            _ if self.private => return self.control(Control::Refuse(strings::PRIVATE_REFUSAL)),
            Err(reason) => return self.control(Control::Refuse(reason)),
            Ok(asked) => asked,
        };
        asked.language = asked.language.or_else(|| self.language.clone());
        let opening = Opening::new(&self.mailbox, &self.hub, &self.rooms, asked);
        self.live = Some(opening.line.clone());
        self.control(Control::On(opening))
    }

    fn hear(&mut self, msg: &Value) -> io::Result<()> {
        let Some(live) = self.live.as_ref().filter(|live| live.inbox.listens()) else {
            return Ok(());
        };
        let Some(frame) = Frame::parse(msg) else {
            // The task waits first, and then voice goes off.
            live.inbox.listen(false);
            return self.deaf(BAD_AUDIO.into());
        };
        if live.inbox.frame(frame) {
            return Ok(());
        }
        let id = live.id;
        self.control(Control::Watch(id))
    }

    /// Nothing more is heard. The conversation holds the task and says so. One that hangs does neither, and no later
    /// sound would show that, so it is looked at now.
    fn deaf(&mut self, reason: String) -> io::Result<()> {
        self.order(Order::Device(reason))?;
        match self.live.as_ref().map(|live| live.id) {
            Some(id) => self.control(Control::Watch(id)),
            None => Ok(()),
        }
    }
}

impl AgentBackend for Backend {
    fn send(&mut self, line: &str) -> io::Result<()> {
        if self.closed.load(Ordering::Acquire) {
            self.shutdown();
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let command = (line.len() <= MAX_COMMAND)
            .then(|| parse_json(line.as_bytes()))
            .flatten()
            .filter(|msg| msg["dir"] == "command");
        let Some((msg, kind)) = command.as_ref().and_then(|msg| Some((msg, msg["type"].as_str()?))) else {
            self.shutdown();
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid voice command"));
        };
        match kind {
            "voice_pcm" => self.hear(msg),
            // Anything but a clear "on" is silence.
            "voice_sound" => self.order(Order::Sound(msg["on"] == true)),
            "set_live_voice" if msg["on"] == true => self.open(msg),
            "set_live_voice" => {
                // In this order: what the conversation itself says of its end comes too late, and the page hears of it once.
                let told = self.control(Control::Off);
                self.end(Order::Off("switch"));
                told
            }
            "voice_device_failed" => self.deaf(device_failure(msg)),
            "private_mode" => {
                self.private = msg["on"] != false;
                self.revoke(strings::PRIVATE_REFUSAL)
            }
            "voice_queue_cancel" => self.order(Order::CancelQueue),
            "voice_refused" => match refused(msg) {
                Some(what) => self.order(Order::Refused(what)),
                None => Ok(()),
            },
            // The bar and the Agent run the task beside it. No such line can start, change or answer anything here.
            _ => Ok(()),
        }
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        // Core holds its lifecycle lock here: never join a thread.
        self.shutdown();
    }
}
