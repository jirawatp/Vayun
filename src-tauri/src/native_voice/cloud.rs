//! A Realtime conversation, for a person who turned cloud voice on. It talks, and only that: it has no
//! task, sees no screen, and whatever the model says was asked for, nothing is started, changed or approved here.
//!
//! * The one thing it may hand on is a draft, and only where `VAYUN_NATIVE_VOICE_DRAFT=1` was set as this worker
//!   started: a request in the person's own words, put in the bar for them to read. Only their own Run submits it. No
//!   command, setting or model turns drafts on, and without them nothing said is passed on at all.
//! * Core selects this worker, never a command: not in Private mode, for a remote client or in the demo. A strict
//!   `set_live_voice` for the selected provider starts it. Until then no key is read, no model loaded and nothing connected.
//! * `voice_ready`, on which `voice::duplex` opens the microphone, comes after the local Silero detector loaded and the
//!   service accepted the session. Audio leaves this computer only between the detector's start and end.
//! * Every other control of the person or the app revokes it at once, on the caller's thread: the switch, a pause or
//!   stop, Private mode, settings, a device failure, any task, or dropping the worker. Core never waits for it.
//! * Spending is held to the bridge's hourly cap in the file all voices share, so neither the switch nor a restart
//!   renews it. An unreadable file counts as the cap reached.
//! * Events are the protocol's, in this app's own words. No provider text, device text or key is in one, and nothing is
//!   logged. A transcript is in one only for a draft: in its `voice_request`, once, with `submit` false.
#![cfg(windows)]

mod draft;
mod mailbox;
mod playback;
mod talk;
#[cfg(all(test, any(feature = "qa-agent", not(feature = "qa-shell"))))]
mod tests;

use super::bar::Provider;
use super::realtime::{
    brain::Region,
    connection::{Cancel, ConnFault, Credential, Endpoint, Options, TransportFault, VoiceConnection},
    port::{self, SetupFault},
    voice::{gemini, Consent, Fault, Setup, KEY_VARIABLE, OPENROUTER_KEY_VARIABLE},
    wire::Budget,
};
use super::{transport, windows, Frame, FRAME};
use crate::backend::AgentBackend;
use crate::mcp_native::parse_json;
use crate::{dev_home, keys, login_env, voice};
use mailbox::{Control, Mailbox, Note, Out};
use serde_json::{json, Value};
use std::cell::Cell;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, TrySendError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;
use talk::{converse, Line, Studio};

/// "1" lets a spoken request become a draft in the bar. Anything else, or nothing, leaves this voice to talk only.
const DRAFT_VARIABLE: &str = "VAYUN_NATIVE_VOICE_DRAFT";
const QWEN_MISSING: &str = "Check the DashScope workspace, region and key. Turn voice on again to retry.";
const MAX_COMMAND: usize = 256 * 1024;
/// Three seconds of the microphone, for a slow send. Past it a sentence would have a gap: voice goes off instead.
const FRAMES: usize = 150;
/// A revoked conversation can still sit in a system call for some seconds. At most one may, next to a new one.
const CONVERSATIONS: usize = 2;
/// How long one look at the network may keep the microphone and the speaker waiting.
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
const NO_DETECTOR: &str = "Cloud voice needs the Silero speech model on this computer (docs/live-voice.md)";
const NO_AUDIO: &str = "Voice is off: the microphone sent no sound.";
const LOST: &str = "Voice is off: the connection to the voice service keeps failing.";
const UNUSABLE: &str = "Voice is off: the voice service reported a problem. Turn it on again to retry.";
const CUT_OFF: &str = "Voice stopped. Turn it on again.";
const BEHIND: &str = "Voice is off: the network was too slow for your words.";
const BAD_AUDIO: &str = "Voice is off: the microphone sent sound that could not be read.";
const DEVICE: &str = "Voice is off: the microphone or speaker stopped.";
const PRIVATE: &str = "Cloud voice is off in Private mode";
const CHANGED: &str = "Voice is off: the settings or the task changed. Turn it on again to talk.";
const TALK_ONLY: &str =
    "This voice only talks. Turn off sharing the screen and approving by voice in Settings, then turn it on again.";
const UNSUPPORTED: &str = "This voice request is not supported here.";
const BUSY: &str = "The last voice session is still closing. Try again in a few seconds.";
const NO_TASKS: &str = "Voice cannot run a task. Send the request again.";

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

/// What one 20 ms microphone frame is, by the local detector.
pub(super) enum Activity {
    Quiet,
    /// The person began to speak. The audio just before, up to and including this frame.
    Start(Vec<u8>),
    Speech,
    End,
}

pub(super) trait Detector {
    /// None when it failed. That is never taken for silence.
    fn feed(&mut self, frame: &[u8; FRAME]) -> Option<Activity>;
}

fn event(kind: &'static str, fields: Value) -> String {
    let mut event = json!({"dir": "event", "type": kind});
    if let (Some(event), Value::Object(fields)) = (event.as_object_mut(), fields) {
        event.extend(fields);
    }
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
static ACCOUNT: Mutex<Option<windows::Ledger>> = Mutex::new(None);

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

fn setup(prompt: Option<&'static str>, drafts: bool) -> Setup {
    let instructions = if drafts { DRAFT_INSTRUCTIONS } else { INSTRUCTIONS };
    Setup {
        instructions: instructions.to_owned(),
        tools: vec![port::intent_tool()],
        language_prompt: prompt.map(str::to_owned),
        task: None,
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

struct Local {
    bridge: PathBuf,
    provider: Provider,
    workspace: OnceLock<Endpoint>,
    /// [`DRAFT_VARIABLE`] as this worker started: read once, and never from a command.
    drafts: bool,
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

    fn account<T>(&self, act: impl FnOnce(&mut windows::Ledger) -> T) -> Option<T> {
        let mut account = ACCOUNT.lock().unwrap_or_else(|e| e.into_inner());
        if account.is_none() {
            *account = windows::open_ledger(&self.bridge, &ledger_file()?);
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

    fn detector(&self) -> Option<Box<dyn Detector>> {
        Some(Box::new(windows::open_vad(&self.bridge)?))
    }

    fn spent(&self) -> Option<(f64, f64)> {
        self.account(windows::Ledger::hour).flatten()
    }

    fn charge(&self, usd: f64) {
        // Nothing connects before `spent` opened the same account.
        self.account(|book| book.charge(usd));
    }

    fn connect(
        &self,
        budget: Budget,
        cancel: &Cancel,
        prompt: Option<&'static str>,
    ) -> Result<VoiceConnection<Self::Socket>, &'static str> {
        let mut options = Options::new(cancel.clone());
        options.limits.poll = POLL;
        // The person's own switch gave this consent. The screen is never part of it.
        let consent = Consent {
            cloud_voice: true,
            screen: false,
        };
        let missing = Cell::new(false);
        let setup = setup(prompt, self.drafts);
        let lookup = |name: &str| keys::find_key(name, &login_env::lookup, &keys::SystemVault);
        let result = match self.provider {
            Provider::OpenAi => transport::open_voice(consent, setup, budget, options, || {
                let key = lookup(KEY_VARIABLE).and_then(credential);
                missing.set(key.is_none());
                key
            }),
            Provider::Qwen => transport::open_qwen_voice(consent, setup, budget, options, || {
                let route = self.qwen(lookup);
                missing.set(route.is_none());
                route
            }),
            Provider::Gemini => {
                // Only ever a reason to refuse: it picks no model, address or key.
                let model = login_env::lookup(gemini::MODEL_VARIABLE);
                transport::open_gemini_voice(model.as_deref(), consent, setup, budget, options, || {
                    let key = lookup(gemini::KEY_VARIABLE).and_then(credential);
                    missing.set(key.is_none());
                    key
                })
            }
            // Its own key only: the OpenAI one is never sent to OpenRouter.
            Provider::OpenRouter => transport::open_openrouter_voice(consent, setup, budget, options, || {
                let key = lookup(OPENROUTER_KEY_VARIABLE).and_then(credential);
                missing.set(key.is_none());
                key
            }),
        };
        result.map_err(|fault| match (missing.get(), self.provider) {
            (true, Provider::OpenAi) => NO_KEY,
            (true, Provider::Qwen) => QWEN_MISSING,
            (true, Provider::Gemini) => GEMINI_NO_KEY,
            (true, Provider::OpenRouter) => OPENROUTER_NO_KEY,
            _ => refusal(fault),
        })
    }
}

// --- the worker ----------------------------------------------------------------------------------------------------

/// The worker for one opted-in person. `bridge` is the packaged bridge folder and `language` the tag picked in Settings.
/// `emit` and `on_exit` are called only from the worker's own thread, `on_exit` once.
pub(crate) fn start(
    provider: Provider,
    bridge: PathBuf,
    language: Option<String>,
    emit: impl Fn(String) + Send + Sync + 'static,
    on_exit: impl FnOnce() + Send + 'static,
) -> io::Result<Box<dyn AgentBackend>> {
    let prompt = language.as_deref().and_then(language_prompt);
    // Old workers can still be winding down in WinHTTP. Count them across
    // replacements, including a rapid off/on with the same saved profile.
    static RUNNING: std::sync::LazyLock<Arc<AtomicUsize>> = std::sync::LazyLock::new(|| Arc::new(AtomicUsize::new(0)));
    Ok(Box::new(launch(
        Local {
            bridge,
            provider,
            workspace: OnceLock::new(),
            drafts: opted_in(std::env::var_os(DRAFT_VARIABLE).as_deref()),
        },
        prompt,
        emit,
        on_exit,
        RUNNING.clone(),
    )?))
}

fn launch<S: Studio>(
    studio: S,
    prompt: Option<&'static str>,
    emit: impl Fn(String) + Send + 'static,
    on_exit: impl FnOnce() + Send + 'static,
    running: Arc<AtomicUsize>,
) -> io::Result<Backend> {
    let provider = studio.provider();
    let mailbox = Mailbox::default();
    let closed = Arc::new(AtomicBool::new(false));
    let (mail, done) = (mailbox.clone(), closed.clone());
    thread::Builder::new().name("vayun-cloud-voice".into()).spawn(move || {
        let worker = std::panic::AssertUnwindSafe(|| direct(&Arc::new(studio), &mail, &emit, &running));
        let _ = std::panic::catch_unwind(worker);
        done.store(true, Ordering::Release);
        mail.close();
        on_exit();
    })?;
    Ok(Backend {
        provider,
        mailbox,
        closed,
        prompt,
        sound: Arc::new(AtomicBool::new(true)),
        private: false,
        sessions: 0,
        live: None,
    })
}

/// What a conversation is started with.
struct Opening {
    id: u64,
    cancel: Cancel,
    frames: mpsc::Receiver<Frame>,
    sound: Arc<AtomicBool>,
    deaf: Arc<AtomicBool>,
    prompt: Option<&'static str>,
}

/// The conversation the overlay was told of. However the worker ends, that conversation does not outlive it.
struct Current {
    id: u64,
    cancel: Cancel,
    spent: f64,
}

impl Drop for Current {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// The only thread that emits. It never waits for a conversation, so an end is told at once.
fn direct<S: Studio>(studio: &Arc<S>, mailbox: &Mailbox, emit: &impl Fn(String), running: &Arc<AtomicUsize>) {
    let mut current: Option<Current> = None;
    while let Some(note) = mailbox.next() {
        match note {
            Note::Control(Control::On(opening)) => {
                if let Some(ended) = current.take() {
                    emit(state(studio.provider(), false, false, ended.spent, ""));
                }
                if opening.cancel.is_cancelled() {
                    // Its queued Off/Revoke owns the final notification.
                    // Never start another session on a revoked request.
                    current = Some(Current {
                        id: opening.id,
                        cancel: opening.cancel,
                        spent: 0.0,
                    });
                    continue;
                }
                current = Some(Current {
                    id: opening.id,
                    cancel: opening.cancel.clone(),
                    spent: 0.0,
                });
                emit(state(studio.provider(), true, false, 0.0, CONNECTING));
                if !begin(studio, mailbox, running, opening) {
                    current = None;
                    emit(state(studio.provider(), false, false, 0.0, BUSY));
                }
            }
            Note::Control(Control::Off) => {
                let spent = current.take().map_or(0.0, |ended| ended.spent);
                emit(state(studio.provider(), false, false, spent, ""));
            }
            Note::Control(Control::Revoke(reason)) => {
                if let Some(ended) = current.take() {
                    emit(state(studio.provider(), false, false, ended.spent, reason));
                }
            }
            Note::Control(Control::Refuse(reason)) => {
                current = None;
                emit(state(studio.provider(), false, false, 0.0, reason));
            }
            Note::Control(Control::Say(line)) => emit(line),
            Note::Event(id, out) => {
                let Some(live) = current.as_mut().filter(|live| live.id == id) else {
                    continue; // of a conversation that was revoked
                };
                match out {
                    Out::State {
                        connected,
                        spent,
                        reason,
                    } => {
                        live.spent = spent;
                        emit(state(studio.provider(), true, connected, spent, reason));
                    }
                    Out::Say(line) => emit(line),
                    Out::Ended(reason) => {
                        let spent = live.spent;
                        current = None;
                        emit(state(studio.provider(), false, false, spent, reason));
                    }
                }
            }
        }
    }
}

struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Starts the conversation on a thread of its own, or false when it cannot.
fn begin<S: Studio>(studio: &Arc<S>, mailbox: &Mailbox, running: &Arc<AtomicUsize>, opening: Opening) -> bool {
    if opening.cancel.is_cancelled()
        || running
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < CONVERSATIONS).then_some(n + 1)
            })
            .is_err()
    {
        return false;
    }
    let slot = Slot(running.clone());
    let studio = studio.clone();
    let line = Line {
        id: opening.id,
        cancel: opening.cancel,
        sound: opening.sound,
        deaf: opening.deaf,
        mailbox: mailbox.clone(),
    };
    let (frames, prompt) = (opening.frames, opening.prompt);
    let conversation = move || {
        let _slot = slot;
        let talk = std::panic::AssertUnwindSafe(|| converse(&*studio, &line, &frames, prompt));
        let reason = std::panic::catch_unwind(talk).unwrap_or(CUT_OFF);
        line.deaf.store(true, Ordering::Release);
        if !line.cancel.is_cancelled() {
            line.mailbox.end(line.id, reason);
        }
    };
    thread::Builder::new()
        .name("vayun-cloud-talk".into())
        .spawn(conversation)
        .is_ok()
}

struct Live {
    cancel: Cancel,
    frames: mpsc::SyncSender<Frame>,
    deaf: Arc<AtomicBool>,
}

/// Core calls this under its own locks: nothing here waits, reads a key or a file, or emits.
struct Backend {
    provider: Provider,
    mailbox: Mailbox,
    closed: Arc<AtomicBool>,
    prompt: Option<&'static str>,
    sound: Arc<AtomicBool>,
    private: bool,
    sessions: u64,
    live: Option<Live>,
}

/// The switch as the overlay sends it: the sound it asks for and the speaker's language, or why it is not taken. A field
/// this voice does not know, an address or a key among them, refuses the request.
fn request(provider: Provider, msg: &Value) -> Result<(bool, Option<&'static str>), &'static str> {
    let fields = msg.as_object().ok_or(UNSUPPORTED)?;
    let (mut sound, mut prompt) = (true, None);
    for (name, value) in fields {
        let known = match name.as_str() {
            "dir" | "type" | "on" => true,
            "voice_provider" => value == provider.id(),
            "voice_sound" => {
                sound = value.as_bool().ok_or(UNSUPPORTED)?;
                true
            }
            "voice_screen" | "voice_screen_idle" | "voice_answers" | "voice_continuous" => {
                if *value == Value::Bool(true) {
                    return Err(TALK_ONLY);
                }
                *value == Value::Bool(false)
            }
            // Core puts the person's own setting here in place of the page's (`language::with_language`).
            "language" => {
                prompt = value.as_str().and_then(language_prompt);
                prompt.is_some()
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
    Ok((sound, prompt))
}

impl Backend {
    fn control(&mut self, control: Control) -> io::Result<()> {
        if self.mailbox.control(control) {
            return Ok(());
        }
        self.shutdown();
        Err(io::ErrorKind::BrokenPipe.into())
    }

    /// The conversation's next step fails and its microphone queue is gone before this returns.
    fn cancel(&mut self) -> bool {
        let Some(live) = self.live.take() else { return false };
        live.cancel.cancel();
        true
    }

    fn revoke(&mut self, reason: &'static str) -> io::Result<()> {
        if self.cancel() {
            self.control(Control::Revoke(reason))
        } else {
            Ok(())
        }
    }

    fn shutdown(&mut self) {
        self.cancel();
        self.closed.store(true, Ordering::Release);
        self.mailbox.close();
    }

    fn open(&mut self, msg: &Value) -> io::Result<()> {
        self.cancel();
        let (sound, prompt) = match request(self.provider, msg) {
            _ if self.private => return self.control(Control::Refuse(PRIVATE)),
            Err(reason) => return self.control(Control::Refuse(reason)),
            Ok(asked) => asked,
        };
        self.sound.store(sound, Ordering::Release);
        self.sessions += 1;
        let (tx, frames) = mpsc::sync_channel(FRAMES);
        let cancel = Cancel::default();
        let deaf = Arc::new(AtomicBool::new(true));
        self.live = Some(Live {
            cancel: cancel.clone(),
            frames: tx,
            deaf: deaf.clone(),
        });
        self.control(Control::On(Opening {
            id: self.sessions,
            cancel,
            frames,
            sound: self.sound.clone(),
            deaf,
            prompt: prompt.or(self.prompt),
        }))
    }

    fn hear(&mut self, msg: &Value) -> io::Result<()> {
        let Some(live) = self.live.as_ref().filter(|live| !live.deaf.load(Ordering::Acquire)) else {
            return Ok(());
        };
        let Some(frame) = Frame::parse(msg) else {
            return self.revoke(BAD_AUDIO);
        };
        match live.frames.try_send(frame) {
            Err(TrySendError::Full(_)) => self.revoke(BEHIND),
            // It ended by itself and has said so.
            Ok(()) | Err(TrySendError::Disconnected(_)) => Ok(()),
        }
    }

    /// Core gives this worker no task. One that comes all the same is refused, so that it does not seem to run.
    fn refuse_task(&mut self, msg: &Value) -> io::Result<()> {
        self.revoke(CHANGED)?;
        let Some(task) = msg["task"].as_str().filter(|id| id.len() <= 256) else {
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
            self.cancel();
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
            "voice_sound" => {
                // Anything but a clear "on" is silence.
                self.sound.store(msg["on"] == true, Ordering::Release);
                Ok(())
            }
            "set_live_voice" if msg["on"] == true => self.open(msg),
            "set_live_voice" => {
                self.cancel();
                self.control(Control::Off)
            }
            // The device's own words stay out of the event. Only the permission has a text the panel acts on.
            "voice_device_failed" => self.revoke(if msg["denied"] == true {
                voice::DENIED_MIC
            } else {
                DEVICE
            }),
            "private_mode" => {
                self.private = msg["on"] != false;
                self.revoke(PRIVATE)
            }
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
