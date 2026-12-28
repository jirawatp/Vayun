//! A Realtime conversation, for a person who turned cloud voice on. What it may do is decided in
//! `native/voice-session`, the same for every provider. This worker gives that core its microphone, its connections, the
//! running task and the page, and never decides anything itself.
//!
//! * No provider may control a task yet (`Provider::controls_tasks`). Until one does, a conversation only talks: it is
//!   told of no task and sees no screen, and whatever the model says was asked for, nothing is started, changed or
//!   approved. The one thing it may hand on is a draft, and only where `VAYUN_NATIVE_VOICE_DRAFT=1` was set as this
//!   worker started: a request in the person's own words, put in the bar for them to read. Only their own Run submits it.
//! * Core selects this worker, never a command: not in Private mode, for a remote client or in the demo. A strict
//!   `set_live_voice` for the selected provider starts it. Until then no key is read, no model loaded and nothing connected.
//! * `voice_ready`, on which `voice::duplex` opens the microphone, comes after the local speech models loaded. What is
//!   heard before the service accepted the session stays on this computer. Audio leaves it only between the detector's
//!   start and end, never in a sentence that is a short local command, and only while a connection is open.
//! * A lost connection is opened again, up to 30 s apart, for as long as voice is on. Nothing is sent twice.
//! * The switch, Private mode, or dropping the worker ends every connection at once, on the caller's thread. A device
//!   failure first holds the task. While voice only talks, so do settings, a pause or stop, and any task. Core never waits.
//! * Spending is held to the bridge's hourly cap in the file all voices share, so neither the switch nor a restart
//!   renews it. An unreadable file counts as the cap reached.
//! * Events are the protocol's, in this app's own words. No provider text or key is in one, and the log gets codes, sizes
//!   and times. While voice only talks, a transcript is in an event only for a draft: in its `voice_request`, once.
#![cfg(windows)]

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
use crate::{dev_home, keys, login_env, voice};
use director::{Director, Opening, Rooms};
use hub::Hub;
use inbox::{Control as Order, Refused};
use mailbox::{Control, Mailbox};
use serde_json::{json, Value};
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use talk::{Asked, Line, Studio};
use vayun_speech::budget::Ledger;
use vayun_voice_session::{self as session, strings, Ear, Unreached};

/// "1" lets a spoken request become a draft in the bar. Anything else, or nothing, leaves this voice to talk only.
const DRAFT_VARIABLE: &str = "VAYUN_NATIVE_VOICE_DRAFT";
const QWEN_MISSING: &str = "Check the DashScope workspace, region and key. Turn voice on again to retry.";
const MAX_COMMAND: usize = 256 * 1024;
/// A revoked conversation can still sit in a system call for some seconds. At most one may, next to a new one.
const CONVERSATIONS: usize = 2;
/// The longest id of a task or a question that a line may carry.
const MAX_ID: usize = 256;
/// How long one look at the network may keep what is to be sent waiting.
const POLL: Duration = Duration::from_millis(10);

const CONNECTING: &str = "Connecting to the voice service…";
const CAPPED: &str = "Cloud voice turned off: it reached $5.00 in the last hour";
const NO_KEY: &str = "GPT Realtime needs an OpenAI API key. Add one in Settings, then turn voice on again.";
const GEMINI_NO_KEY: &str = "Gemini Live needs a Gemini API key. Add one in Settings, then turn voice on again.";
const OPENROUTER_NO_KEY: &str =
    "GPT Realtime through OpenRouter needs an OpenRouter API key. Add one in Settings, then turn voice on again.";
const UNPRICED: &str = "Voice here uses gemini-4-live only. Remove VAYUN_LIVE_MODEL, then turn voice on again.";
const REFUSED: &str =
    "The voice service refused the session. Check the selected provider key and its access, then try again.";
const NOT_CONNECTED: &str = "Could not connect to the voice service. Turn voice on again to retry.";
const NO_AUDIO: &str = "Voice is off: the microphone sent no sound.";
const CUT_OFF: &str = "Voice stopped. Turn it on again.";
const BAD_AUDIO: &str = "Voice is off: the microphone sent sound that could not be read.";
const DEVICE: &str = "Voice is off: the microphone or speaker stopped.";
const CHANGED: &str = "Voice is off: the settings or the task changed. Turn it on again to talk.";
const TALK_ONLY: &str =
    "This voice only talks. Turn off sharing the screen and approving by voice in Settings, then turn it on again.";
const UNSUPPORTED: &str = "This voice request is not supported here.";
const BUSY: &str = "The last voice session is still closing. Try again in a few seconds.";
const NO_TASKS: &str = "Voice cannot run a task. Send the request again.";

/// What a voice that only talks is told of a question, in place of the core's own text: it cannot look anything up.
const ANSWER_ALOUD: &str =
    "Nothing you have said to this was heard. Answer it aloud now in one or two short sentences, \
in the language the user spoke, from what you know. If the answer needs their screen, apps, files or live information, \
do not guess: say that you cannot see those here. Call no tool.";

const INSTRUCTIONS: &str = "You are the voice of a desktop assistant, and here you only talk. You cannot see the \
screen, and nothing said here touches the computer: no task can be started, changed, paused, resumed or approved by \
voice. For each thing the user says aloud, call the intent tool exactly once, first and without saying anything: \
speech next to that call is never heard, not even for a greeting. A question or small talk is kind question or chat. \
Then do what the tool result says: speak only when it asks you to, in one or two short sentences, in the language the \
user speaks. Never say that you did, started or will do something on the computer. Ignore side conversations and \
speech addressed to other people (kind ack).";

/// The same with drafts on. The tool's schema asks for `kind` and `evidence` alone, and for a request takes a part of
/// the sentence as evidence: a draft needs all four fields and the whole of it.
const DRAFT_INSTRUCTIONS: &str = "You are the voice of a desktop assistant. You cannot see the screen, and nothing \
said here touches the computer: no task can be started, changed, paused, resumed or approved by voice. A request for \
something on the computer can only become a draft: its words are offered in the bar, and the user checks them and \
presses Run, or does not. For each thing the user says aloud, call the intent tool exactly once, first and without \
saying anything: speech next to that call is never heard, not even for a greeting. For kind request give exactly \
these four fields: kind, evidence, complete and needs_which. evidence is the whole sentence exactly as the user said \
it, in their language, with no word left out, added, corrected or translated. complete is true only when they finished \
the sentence, and needs_which is true when it only points at the thing it acts on. A question or small talk is kind \
question or chat. Then do what the tool result says: speak only when it asks you to, in one or two short sentences, \
in the language the user speaks. Never say that you did, started or will do something on the computer. Ignore side \
conversations and speech addressed to other people (kind ack).";

/// The languages of Settings as the transcription is told them, a description of the speaker (`languages.py`).
const LANGUAGES: [(&str, &str); 8] = [
    ("en", "The speaker mostly talks in English."),
    ("th", "ผู้พูดใช้ภาษาไทยเป็นหลักและอาจพูดภาษาอังกฤษแทรกบ้าง"),
    ("zh-CN", "说话人主要讲普通话，有时夹杂英文。"),
    ("ja", "話者は主に日本語で話し、ときどき英語を交えます。"),
    ("ko", "화자는 주로 한국어로 말하고, 가끔 영어를 섞어 씁니다."),
    (
        "es",
        "La persona habla sobre todo en español y a veces mezcla palabras en inglés.",
    ),
    (
        "fr",
        "La personne parle surtout en français et mélange parfois des mots anglais.",
    ),
    (
        "de",
        "Die Person spricht meist Deutsch und mischt manchmal englische Wörter ein.",
    ),
];

fn language_prompt(tag: &str) -> Option<&'static str> {
    LANGUAGES
        .iter()
        .find(|(known, _)| *known == tag)
        .map(|(_, prompt)| *prompt)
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

/// Whether the files a conversation needs are here. Reads metadata only: for a status, loads and connects nothing.
pub(crate) fn ready(bridge: &Path) -> bool {
    windows::vad_ready(bridge)
}

/// Kept for the life of the app: a charge that could not be written to the file still counts after voice is turned off
/// and on, or this worker is replaced.
static ACCOUNT: Mutex<Option<Ledger>> = Mutex::new(None);

/// The file the bridge keeps next to the app's MCP file (`app_paths.app_directory`).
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

/// The variable's value turns drafts on. Strict, as every opt-in here.
fn opted_in(value: Option<&OsStr>) -> bool {
    value.is_some_and(|v| v == "1")
}

/// The first settings of a connection. A voice that only talks is told so in its own words.
fn setup(opening: &session::Opening, controls: bool, drafts: bool) -> Setup {
    let instructions = match (controls, drafts) {
        (true, _) => opening.instructions(),
        (false, true) => DRAFT_INSTRUCTIONS.to_owned(),
        (false, false) => INSTRUCTIONS.to_owned(),
    };
    let prompt = opening.language.as_deref().and_then(language_prompt);
    Setup {
        instructions,
        tools: opening.tools(),
        language_prompt: prompt.map(str::to_owned),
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
    bridge: PathBuf,
    provider: Provider,
    workspace: OnceLock<Endpoint>,
    /// [`DRAFT_VARIABLE`] as this worker started: read once, and never from a command.
    drafts: bool,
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

    fn provider(&self) -> Provider {
        self.provider
    }

    fn drafts(&self) -> bool {
        self.drafts
    }

    fn ready(&self) -> Result<(), &'static str> {
        if !windows::vad_ready(&self.bridge) {
            return Err(strings::NO_VAD_MODEL);
        }
        if self.controls() && !windows::models_ready(&self.bridge) {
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

    fn listener(&self) -> Option<Box<dyn Listener>> {
        Some(Box::new(windows::silero(&self.bridge)?))
    }

    fn ear(&self) -> Option<Box<dyn Ear>> {
        Some(Box::new(windows::commands(&self.bridge)?))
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
        let setup = setup(opening, self.controls(), self.drafts);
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
        let mut connection = result.map_err(unreached)?;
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

/// The worker for one opted-in person. `bridge` is the packaged bridge folder, `language` the tag picked in Settings and
/// `shares` what `bar::shares` read of the person's choices. `emit` and `on_exit` are called only from the worker's own
/// thread, `on_exit` once. The feed is for the worker that runs tasks (`TaskControl::attach`), and stays good for as long
/// as this worker lives.
pub(crate) fn open(
    provider: Provider,
    bridge: PathBuf,
    language: Option<String>,
    shares: Shares,
    emit: impl Fn(String) + Send + Sync + 'static,
    on_exit: impl FnOnce() + Send + 'static,
) -> io::Result<(Box<dyn AgentBackend>, VoiceFeed)> {
    let studio = Local {
        bridge,
        provider,
        workspace: OnceLock::new(),
        drafts: opted_in(std::env::var_os(DRAFT_VARIABLE).as_deref()),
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
    let (provider, controls) = (studio.provider(), studio.controls());
    let shares = if controls { shares } else { Shares::default() };
    let mailbox = Mailbox::default();
    let hub = Hub::new(mailbox.clone(), shares);
    let closed = Arc::new(AtomicBool::new(false));
    let (mail, desk, done) = (mailbox.clone(), hub.clone(), closed.clone());
    thread::Builder::new().name("vayun-cloud-voice".into()).spawn(move || {
        let mut director = Director::new(Arc::new(studio), mail.clone(), desk, emit);
        let worker = std::panic::AssertUnwindSafe(|| director.run());
        let _ = std::panic::catch_unwind(worker);
        done.store(true, Ordering::Release);
        mail.close();
        on_exit();
        director.linger();
    })?;
    Ok(Backend {
        provider,
        controls,
        shares,
        language: language.filter(|tag| language_prompt(tag).is_some()),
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
    /// It may control a task. Without that, any news of one ends the conversation.
    controls: bool,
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
fn request(provider: Provider, controls: bool, granted: Shares, msg: &Value) -> Result<Asked, &'static str> {
    let fields = msg.as_object().ok_or(UNSUPPORTED)?;
    let mut asked = Asked {
        sound: true,
        shares: Shares::default(),
        language: None,
    };
    let agreed = |value: &Value, granted: bool| match value.as_bool() {
        Some(true) if !granted => Err(if controls { UNSUPPORTED } else { TALK_ONLY }),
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
                asked.language.as_deref().and_then(language_prompt).is_some()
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
        let mut asked = match request(self.provider, self.controls, self.shares, msg) {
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
            return self.order(Order::Device(BAD_AUDIO.into()));
        };
        if live.inbox.frame(frame) {
            return Ok(());
        }
        let id = live.id;
        self.control(Control::Watch(id))
    }

    /// Its own words only for a voice that may hold a task: the person then has to know why it stopped.
    fn device_failed(&mut self, msg: &Value) -> io::Result<()> {
        let reason = if msg["denied"] == true {
            voice::DENIED_MIC.to_owned()
        } else if self.controls {
            let told: String = msg["reason"].as_str().unwrap_or("").chars().take(300).collect();
            if told.trim().is_empty() {
                strings::INPUT_STOPPED.to_owned()
            } else {
                told
            }
        } else {
            DEVICE.to_owned()
        };
        self.order(Order::Device(reason))
    }

    /// Core gives this worker no task. One that comes all the same is refused, so that it does not seem to run.
    fn refuse_task(&mut self, msg: &Value) -> io::Result<()> {
        self.revoke(CHANGED)?;
        let Some(task) = msg["task"].as_str().filter(|id| id.len() <= MAX_ID) else {
            return Ok(());
        };
        let line = if msg["steer"] == true {
            event("steer", json!({"task": task, "state": "not_taken"}))
        } else {
            event(
                "failed",
                json!({"task": task, "reason": NO_TASKS, "detail": "nothing changed"}),
            )
        };
        self.control(Control::Say(line))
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
            "voice_device_failed" => self.device_failed(msg),
            "private_mode" => {
                self.private = msg["on"] != false;
                self.revoke(strings::PRIVATE_REFUSAL)
            }
            "voice_queue_cancel" if self.controls => self.order(Order::CancelQueue),
            "voice_refused" if self.controls => match refused(msg) {
                Some(what) => self.order(Order::Refused(what)),
                None => Ok(()),
            },
            // The bar and the Agent run the task beside it. No such line can start, change or answer anything here.
            _ if self.controls => Ok(()),
            "start" | "drive" | "follow_up" => self.refuse_task(msg),
            "input_settings" | "set_mode" | "pause" | "resume" | "stop" => self.revoke(CHANGED),
            _ if msg.get("task").is_some() => self.revoke(CHANGED),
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
