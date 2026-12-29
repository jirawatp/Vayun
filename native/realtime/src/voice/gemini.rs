//! The voice on the Gemini Live API (`live_gemini.GeminiLive`, `BidiGenerateContent`): a reducer with the same inputs,
//! [`Step`]s and [`Fault`]s as [`super::Session`].
//!
//! * Manual activity only: `automaticActivityDetection` is off. Audio (16 kHz PCM16, as the device gives it) goes only
//!   between `activityStart` and `activityEnd`; silence is never sent, so never billed. The reply is 24 kHz PCM16.
//! * Messages have no type and replies no id: the server answers in order, and every reply ends with `turnComplete`,
//!   a cut one too. What it sends belongs to the oldest sentence still owed its reply.
//! * A call the person's words decide waits for them ([`WAITS_FOR_WORDS`]); an answer, a resume or a stop waits until
//!   the reply ended and no more of them came for [`WORDS_SETTLE`], as nothing marks a transcript's last piece.
//! * A sentence the server found no speech in gets nothing back at all: it ends here after [`UNHEARD_WAIT`].
//! * Tool results are `SILENT`; [`Session::respond`] lets the model speak once more, the only speech that is played.
//! * The task state picks the rules and tools (`contextUpdate` before a sentence when it changed). Status, saved text
//!   and the question on screen go as turns that ask for no reply, one picture on the video channel. The person's
//!   consent decides what of the screen goes, as for the other services ([`Consent`], [`Picture`]).
//! * Opened with no task it only talks: no picture, saved text, note or task state is ever sent, so no answer to a
//!   question on screen is offered either.
//!
//! Only [`MODEL`] is used, because only its prices are known ([`cost_usd`]): see [`model`].

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Map, Value};

use super::{
    emit, remember, uncounted, Brief, Capabilities, Consent, Fault, IdKind, Phase, Picture, Setup,
    Step, Steps, TurnId, CONTEXT_HEAD, MAX_ARGUMENTS, MAX_AUDIO_BYTES, MAX_FRAME_BYTES,
    MAX_PENDING, ONE_CALL, UNREADABLE, UNREPORTED_REPLY_USD, WORDS_WAIT,
};
use crate::port::{
    Call, LiveEvent, Progress, SetupFault, Tool, Usage, ANSWER, INTENT, RESUME, STOP,
    WAITS_FOR_WORDS,
};
use crate::rules::{rules, TaskView};
use crate::wire::{count, Wire};

pub const MODEL: &str = "gemini-4-live";
pub const URL: &str = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
/// The key goes only into the transport's `x-goog-api-key` header, never into the address.
pub const KEY_VARIABLE: &str = "GEMINI_API_KEY";
/// Where a person may have named another model. It never selects one here: see [`model`].
pub const MODEL_VARIABLE: &str = "VAYUN_LIVE_MODEL";
/// The server closes a connection that carried nothing for 120 s; pings do not count.
pub const KEEP_ALIVE: Duration = Duration::from_secs(60);
/// A connection gets `goAway` at about 57 minutes.
pub const RENEW_AFTER: Duration = Duration::from_secs(50 * 60);
/// `ACTIVITY_START` comes 0.1-0.4 s after the speech in a sentence is sent. None this long after its end: there was none.
pub const UNHEARD_WAIT: Duration = Duration::from_secs(2);
/// No more of a sentence's words for this long after its reply ended: they are all here.
pub const WORDS_SETTLE: Duration = Duration::from_millis(300);
/// The reply after [`Session::respond`] came about 0.7 s after the tool result. It is not sure to come.
pub const REPLY_WAIT: Duration = Duration::from_secs(4);
pub(crate) const TAKES: Capabilities = Capabilities {
    task: true,
    task_picture: true,
    idle_picture: true,
    say: true,
    notes: true,
};
const COMPRESS_AT: u32 = 8_000;
const COMPRESS_TO: u32 = 5_000;
const SPEECH_END: &str = r#"","mimeType":"audio/pcm;rate=16000"}}}"#;
const REPLY_RATE: &str = "24000";
const SILENT: &str = "SILENT";
const WHEN_IDLE: &str = "WHEN_IDLE";

/// Paid list prices of [`MODEL`] in USD per 1M tokens (ai.google.dev pricing, read 2026-12-15).
const TEXT_IN: f64 = 0.75;
const AUDIO_IN: f64 = 3.00;
const PICTURE_IN: f64 = 1.00;
const TEXT_OUT: f64 = 4.50;
const AUDIO_OUT: f64 = 12.00;

/// The model to use for what the person set, or None for one whose spend could not be held to the cap. Ask before
/// a key is read or anything is connected.
pub fn model(wanted: Option<&str>) -> Option<&'static str> {
    let wanted = wanted.map(str::trim).unwrap_or_default();
    (wanted.is_empty() || wanted == MODEL).then_some(MODEL)
}

/// The tokens of one modality list, with their price.
fn detailed(details: &Value, price: impl Fn(&str) -> f64) -> (f64, f64) {
    let (mut tokens, mut usd) = (0.0, 0.0);
    for detail in details.as_array().into_iter().flatten() {
        let n = count(&detail["tokenCount"]) as f64;
        tokens += n;
        usd += n * price(detail["modality"].as_str().unwrap_or_default());
    }
    (tokens, usd)
}

/// The cost of one `usageMetadata`. Thoughts are text. Tokens whose modality is missing or unknown cost what the
/// dearest one does, so that the cap is never passed on a guess.
pub fn cost_usd(usage: &Value) -> f64 {
    let (told, input) = detailed(&usage["promptTokensDetails"], |modality| match modality {
        "TEXT" => TEXT_IN,
        "IMAGE" | "VIDEO" => PICTURE_IN,
        _ => AUDIO_IN,
    });
    let (spoken, output) = detailed(&usage["responseTokensDetails"], |modality| match modality {
        "TEXT" => TEXT_OUT,
        _ => AUDIO_OUT,
    });
    let tokens = |field: &str| count(&usage[field]) as f64;
    let usd = input
        + output
        + (tokens("promptTokenCount") - told).max(0.0) * AUDIO_IN
        + tokens("toolUsePromptTokenCount") * AUDIO_IN
        + (tokens("responseTokenCount") - spoken).max(0.0) * AUDIO_OUT
        + tokens("thoughtsTokenCount") * TEXT_OUT;
    usd / 1e6
}

/// What a sentence waits for, with one timer at a time.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wait {
    /// The server to find speech in it.
    Speech,
    /// Its first words, after its reply ended.
    Words,
    /// Its last words, after its reply ended.
    Settled,
    /// The reply after a tool result to begin.
    Reply,
}

impl Wait {
    fn time(self) -> Duration {
        match self {
            Self::Speech => UNHEARD_WAIT,
            Self::Words => WORDS_WAIT,
            Self::Settled => WORDS_SETTLE,
            Self::Reply => REPLY_WAIT,
        }
    }
}

/// One sentence sent to the model, until its reply ends and the call that waits on its words is settled.
#[derive(Default)]
struct Turn {
    /// A reply of its own after a tool result or a text to read out: the only kind that is played.
    continuation: bool,
    /// It is the reply to a text to read out.
    read_out: bool,
    interrupted: bool,
    /// Something of its reply came.
    started: bool,
    /// The server found speech in it.
    voiced: bool,
    /// Its transcript, in pieces: those not passed on yet, and the size of all.
    words: Vec<String>,
    words_bytes: usize,
    heard: bool,
    /// More words came since the wait for the last ones began.
    fresh: bool,
    audio_started: bool,
    held: Option<Call>,
    accepted_call: bool,
    /// Its `turnComplete` came while its call waits.
    ended: bool,
    /// Its words did not come in time: late ones are dropped.
    gave_up: bool,
    unheard: bool,
    continue_after: bool,
    /// The server said what it cost.
    priced: bool,
    wait: Option<(TurnId, Wait)>,
}

/// An answer, a resume or a stop: "可以" may go on "等一下再说吗？", so it needs all of the sentence's words.
fn decisive(call: &Call) -> bool {
    let kind = if call.name == INTENT {
        call.args
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default()
    } else {
        call.name.as_str()
    };
    [ANSWER, RESUME, STOP].contains(&kind)
}

fn realtime(out: &mut Vec<Step>, kind: &'static str, input: Value) {
    let mut message = Map::new();
    message.insert(kind.to_owned(), input);
    out.push(Step::Send(Wire::untyped(
        kind,
        json!({"realtimeInput": message}),
    )));
}

/// Something the model is told and does not answer.
fn tell(out: &mut Vec<Step>, text: &str) {
    let content =
        json!({"turns": [{"role": "user", "parts": [{"text": text}]}], "turnComplete": false});
    out.push(Step::Send(Wire::untyped(
        "clientContent",
        json!({"clientContent": content}),
    )));
}

/// `th-TH` or `cmn-Hans-CN`: a language with its script or region. Any other text would have the whole setup refused.
fn is_code(code: &str) -> bool {
    code.len() <= 35
        && code.contains('-')
        && code.split('-').all(|part| {
            (2..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

/// `audio/pcm` at 24 kHz. Anything else would be played as noise.
fn is_reply_audio(kind: &str) -> bool {
    let mut parts = kind.split(';').map(str::trim);
    let pcm = parts
        .next()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("audio/pcm"));
    pcm && parts.all(|part| match part.split_once('=') {
        Some((name, rate)) if name.trim().eq_ignore_ascii_case("rate") => rate.trim() == REPLY_RATE,
        _ => true,
    })
}

/// The speech in one part of the model's turn, if it has any.
fn speech(part: &Value) -> Result<Option<Vec<u8>>, Fault> {
    let inline = &part["inlineData"];
    let data = match &inline["data"] {
        Value::Null => return Ok(None),
        data => data
            .as_str()
            .filter(|d| d.len() <= 2 * MAX_FRAME_BYTES)
            .ok_or(Fault::Malformed)?,
    };
    let known = match &inline["mimeType"] {
        Value::Null => true,
        kind => kind.as_str().is_some_and(is_reply_audio),
    };
    if !known {
        return Err(Fault::Malformed);
    }
    let pcm = STANDARD.decode(data).map_err(|_| Fault::Malformed)?;
    Ok((!pcm.is_empty()).then_some(pcm))
}

pub struct Session {
    phase: Phase,
    instructions: String,
    tools: Vec<Tool>,
    brief: Brief,
    pending: VecDeque<Turn>,
    // Retained for the whole connection: a call sent twice gets one result.
    ids: HashSet<(IdKind, String)>,
    /// The name of each call that has no result yet: a result goes back under it.
    calls: HashMap<String, String>,
    waits: u64,
    speaking: bool,
    has_audio: bool,
    /// The server was told that an activity began, and not yet that it ended.
    activity: bool,
    /// The server found speech in the sentence being said.
    voiced: bool,
    /// The server said that it will close the connection.
    leaving: bool,
    /// The person spoke before a text was read out: what the server still sends for it is not their sentence's.
    cut_read_out: bool,
}

impl Session {
    /// A session and its `setup`, to send once the connection is open. Then feed every message to [`Self::setup`]
    /// until it is ready. Without a task it only talks: consent that shares the screen is refused, and it is told no
    /// task, saved text or status afterwards.
    /// [`Setup::language_prompt`] goes along as a language code. Without one the service finds the language itself.
    pub fn open(consent: Consent, setup: Setup) -> Result<(Self, Wire), Fault> {
        if !consent.cloud_voice {
            return Err(Fault::NoConsent);
        }
        if consent.screen && setup.task.is_none() {
            return Err(Fault::AudioOnly);
        }
        let transcription = match setup
            .language_prompt
            .as_deref()
            .filter(|code| is_code(code))
        {
            Some(code) => json!({"languageCodes": [code]}),
            None => json!({}),
        };
        let session = Self {
            phase: Phase::Setup,
            instructions: setup.instructions,
            tools: setup.tools,
            brief: Brief::new(consent, setup.task, false),
            pending: VecDeque::new(),
            ids: HashSet::new(),
            calls: HashMap::new(),
            waits: 0,
            speaking: false,
            has_audio: false,
            activity: false,
            voiced: false,
            leaving: false,
            cut_read_out: false,
        };
        let generation = json!({
            "responseModalities": ["AUDIO"],
            "mediaResolution": "MEDIA_RESOLUTION_LOW",
            "thinkingConfig": {"thinkingLevel": "minimal"},
        });
        let compression = json!({
            "triggerTokens": COMPRESS_AT,
            "slidingWindow": {"targetTokens": COMPRESS_TO},
        });
        let (instruction, declarations) = session.rules();
        let first = json!({"setup": {
            "model": format!("models/{MODEL}"),
            "generationConfig": generation,
            "systemInstruction": instruction,
            "tools": declarations,
            "realtimeInputConfig": {"automaticActivityDetection": {"disabled": true}},
            "contextWindowCompression": compression,
            "inputAudioTranscription": transcription,
            "outputAudioTranscription": {},
        }});
        Ok((session, Wire::untyped("setup", first)))
    }

    /// The instruction and the tools for the task as it is now.
    fn rules(&self) -> (Value, Value) {
        let (instructions, tools) = rules(&self.instructions, &self.tools, self.brief.state());
        let functions: Vec<Value> = tools
            .into_iter()
            .map(|t| {
                json!({"name": t.name, "description": t.description, "parametersJsonSchema": t.parameters})
            })
            .collect();
        (
            json!({"parts": [{"text": instructions}]}),
            json!([{"functionDeclarations": functions}]),
        )
    }

    /// The task as the caller sees it now; told to the model before the next sentence. Nothing changes in a session that
    /// was opened with none.
    pub fn set_task(&mut self, task: Option<TaskView>) {
        self.brief.set_task(task);
    }

    /// As [`super::Session::share_idle_screen`].
    pub fn share_idle_screen(&mut self, on: bool) {
        self.brief.share_idle_screen(on);
    }

    /// How long a connection stays open before it is renewed between sentences: no longer once the server said it will
    /// close it.
    pub fn renew_after(&self) -> Duration {
        if self.leaving {
            Duration::ZERO
        } else {
            RENEW_AFTER
        }
    }

    pub fn keep_alive_after(&self) -> Duration {
        KEEP_ALIVE
    }

    /// One message before the session is ready: `Ok(true)` once it is.
    pub fn setup(&mut self, message: &Value) -> Result<bool, SetupFault> {
        if self.phase != Phase::Setup {
            return Err(SetupFault::Failed);
        }
        if message.get("error").is_some() {
            self.phase = Phase::Closed;
            return Err(SetupFault::Failed);
        }
        let complete = message["setupComplete"].is_object();
        if complete {
            self.phase = Phase::Ready;
        }
        Ok(complete)
    }

    fn ready(&self) -> Result<(), Fault> {
        match self.phase {
            Phase::Ready => Ok(()),
            Phase::Setup => Err(Fault::NotReady),
            Phase::Closed => Err(Fault::Closed),
        }
    }

    fn fail(&mut self, fault: Fault) -> Fault {
        self.phase = Phase::Closed;
        self.speaking = false;
        self.has_audio = false;
        fault
    }

    // --- what the server sends -----------------------------------------------------------------------------------

    /// One server message once the session is ready. Unknown ones change nothing.
    pub fn receive(&mut self, message: &Value) -> Steps {
        self.ready()?;
        let mut out = Vec::new();
        match self.reduce(message, &mut out) {
            Ok(()) => Ok(out),
            Err(fault) => Err(self.fail(fault)),
        }
    }

    fn reduce(&mut self, message: &Value, out: &mut Vec<Step>) -> Result<(), Fault> {
        if message.get("error").is_some() {
            return Err(Fault::Provider);
        }
        let content = &message["serverContent"];
        let mut interrupted = content["interrupted"] == true;
        let mut complete = content["turnComplete"] == true;
        let calls = message["toolCall"]["functionCalls"].as_array();
        let mut said = content["outputTranscription"]["text"]
            .as_str()
            .filter(|text| !text.is_empty());
        let mut speaks =
            content["modelTurn"].is_object() || calls.is_some_and(|calls| !calls.is_empty());
        let late = self.is_late(interrupted || complete, speaks || said.is_some());
        if late {
            self.cut_read_out = !complete;
            (interrupted, complete, speaks, said) = (false, false, false, None);
        }
        let replies = complete || speaks;
        // The next sentence's reply has begun: the words an ended one still waits for did not come in time.
        if replies && self.pending.len() > 1 && self.pending[0].ended {
            self.end(out)?;
        }
        if replies || interrupted || said.is_some() {
            if let Some(turn) = self.pending.front_mut() {
                turn.started = true;
                self.cut_read_out = false; // their own reply began: nothing of the text comes after it
            }
        }
        match message["voiceActivity"]["type"].as_str() {
            Some("ACTIVITY_START") => self.speech_found(),
            Some("ACTIVITY_END") => emit(out, LiveEvent::Progress(Progress::Committed)),
            _ => {}
        }
        let words = content["inputTranscription"]["text"].as_str();
        if let Some(text) = words.filter(|text| !text.is_empty()) {
            self.words(text, out)?;
        }
        for call in calls.into_iter().flatten() {
            self.call(call, late, out)?;
        }
        if let Some(turn) = self.pending.front_mut().filter(|_| !late) {
            turn.interrupted |= interrupted;
            if !turn.interrupted {
                if let Some(text) = said {
                    emit(out, LiveEvent::Said(text.to_owned()));
                }
                // The model speaks next to its calls too. That is never played.
                let parts = content["modelTurn"]["parts"].as_array();
                for part in parts.filter(|_| turn.continuation).into_iter().flatten() {
                    if let Some(pcm) = speech(part)? {
                        turn.audio_started = true;
                        emit(out, LiveEvent::Audio(pcm));
                    }
                }
            }
        }
        self.charge(&message["usageMetadata"], late, out);
        if complete {
            self.completed(out)?;
        }
        if message.get("goAway").is_some() {
            self.leaving = true;
            emit(out, LiveEvent::GoingAway);
        }
        Ok(())
    }

    /// Whether this is what the server still sends for a text that the person cut before it was read out, and not the
    /// reply to their own sentence: that one has begun with the first of its words, or with a reply after the server
    /// found speech in it, which it looks for only once the text was cut. What is spoken while another text is owed
    /// its reading is that one: a text the server never answered would silence all those after it.
    fn is_late(&self, ends: bool, speaks: bool) -> bool {
        let next = self.pending.front();
        self.cut_read_out
            && next.is_none_or(|t| !t.started && t.words_bytes == 0)
            && (ends || (speaks && !next.is_some_and(|t| t.voiced || t.read_out)))
    }

    /// Speech found in an activity: the one being said, else the oldest ended one still without it.
    fn speech_found(&mut self) {
        if self.speaking {
            self.voiced = true;
        } else if let Some(turn) = self
            .pending
            .iter_mut()
            .find(|t| !t.voiced && !t.continuation && !t.unheard)
        {
            turn.voiced = true;
        }
    }

    /// Bills what the server counted. Without a count that costs something, the reply is billed as unreported when it
    /// ends. `late`: it is the cost of a text that was cut, not of the oldest sentence.
    fn charge(&mut self, usage: &Value, late: bool, out: &mut Vec<Step>) {
        let usd = cost_usd(usage);
        if usd <= 0.0 {
            return;
        }
        if let Some(turn) = self.pending.front_mut().filter(|_| !late) {
            turn.priced = true;
        }
        let usage = Usage {
            usd,
            input_tokens: usage.get("promptTokenCount").map(count),
            output_tokens: usage.get("responseTokenCount").map(count),
            transcription: false,
        };
        emit(out, LiveEvent::Usage(usage));
    }

    /// A piece of the person's transcript. It comes once a sentence's end is sent, so it is the newest ended one's.
    fn words(&mut self, text: &str, out: &mut Vec<Step>) -> Result<(), Fault> {
        emit(out, LiveEvent::Progress(Progress::Hearing));
        let newest = self
            .pending
            .iter()
            .rposition(|t| !t.continuation && !t.gave_up);
        let Some(at) = newest else {
            return Ok(()); // a given-up sentence's late words never join the next one
        };
        let turn = &mut self.pending[at];
        if self.speaking && turn.heard {
            return Ok(());
        }
        turn.words_bytes += text.len();
        if turn.words_bytes > MAX_ARGUMENTS {
            return Err(Fault::Malformed);
        }
        turn.words.push(text.to_owned());
        turn.heard = true;
        turn.fresh = true;
        if at == 0 {
            self.pass_on(out)?;
        }
        Ok(())
    }

    /// The oldest sentence's words so far, then the call that waited for them, then its end if that came first.
    fn pass_on(&mut self, out: &mut Vec<Step>) -> Result<(), Fault> {
        let Some(turn) = self.pending.front_mut() else {
            return Ok(());
        };
        for text in turn.words.drain(..) {
            emit(
                out,
                LiveEvent::Heard {
                    text,
                    one_hearing: false,
                },
            );
        }
        if !turn.heard {
            return Ok(());
        }
        let (decides, ended) = (turn.held.as_ref().map(decisive), turn.ended);
        match decides {
            Some(true) if ended => self.wait(0, Wait::Settled, out),
            Some(false) if ended => return self.end(out),
            Some(false) => {
                if let Some(call) = turn.held.take() {
                    emit(out, LiveEvent::Call(call));
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// One call of a reply. `late`: what is left of a text that was cut. A text of this computer can ask for nothing: its
    /// calls are answered here and never passed on.
    fn call(&mut self, call: &Value, late: bool, out: &mut Vec<Step>) -> Result<(), Fault> {
        let call_id = match &call["id"] {
            Value::Null => String::new(),
            Value::String(id) if id.is_empty() => String::new(),
            id => match remember(&mut self.ids, IdKind::Call, id)? {
                Some(id) => id,
                None => return Ok(()),
            },
        };
        let name = call["name"]
            .as_str()
            .filter(|n| !n.is_empty() && n.len() <= 128 && !n.chars().any(char::is_control))
            .ok_or(Fault::Malformed)?
            .to_owned();
        self.calls.insert(call_id.clone(), name.clone());
        let given = &call["args"];
        let args = match given {
            Value::Null => Some(Map::new()),
            Value::Object(args) if given.to_string().len() <= MAX_ARGUMENTS => Some(args.clone()),
            _ => None,
        };
        let Some(args) = args else {
            self.result(&call_id, UNREADABLE, SILENT, out);
            return Ok(());
        };
        let call = Call {
            call_id,
            name,
            args,
        };
        if late || self.pending.front().is_some_and(|t| t.read_out) {
            self.result(&call.call_id, ONE_CALL, SILENT, out);
            return Ok(());
        }
        let Some(turn) = self.pending.front_mut() else {
            emit(out, LiveEvent::Call(call)); // no sentence is owed a reply: the caller refuses it
            return Ok(());
        };
        // A call for a sentence the person has spoken over goes on too: the caller decides what of it still counts.
        if std::mem::replace(&mut turn.accepted_call, true) {
            self.result(&call.call_id, ONE_CALL, SILENT, out);
        } else if WAITS_FOR_WORDS.contains(&call.name.as_str())
            && !turn.continuation
            && (!turn.heard || decisive(&call))
        {
            turn.held = Some(call); // the call can beat the transcript: it waits for the words that decide it
        } else {
            emit(out, LiveEvent::Call(call));
        }
        Ok(())
    }

    /// The oldest sentence's reply ended.
    fn completed(&mut self, out: &mut Vec<Step>) -> Result<(), Fault> {
        let Some(turn) = self.pending.front_mut().filter(|t| !t.ended) else {
            return Ok(());
        };
        let wait = match turn.held.as_ref().map(decisive) {
            Some(_) if turn.interrupted => None,
            Some(_) if !turn.heard => Some(Wait::Words),
            Some(true) => Some(Wait::Settled),
            _ => None,
        };
        let Some(wait) = wait else {
            return self.end(out);
        };
        turn.ended = true;
        self.wait(0, wait, out);
        Ok(())
    }

    fn wait(&mut self, at: usize, wait: Wait, out: &mut Vec<Step>) {
        let Some(turn) = self.pending.get_mut(at) else {
            return;
        };
        if turn.wait.is_some_and(|(_, current)| current == wait) {
            return;
        }
        self.waits += 1;
        let id = TurnId(self.waits);
        turn.wait = Some((id, wait));
        turn.fresh = false;
        out.push(Step::WaitForWords {
            turn: id,
            after: wait.time(),
        });
    }

    /// A wait asked for with [`Step::WaitForWords`] is over. A late or repeated call is harmless.
    pub fn words_timed_out(&mut self, wait: TurnId) -> Steps {
        self.ready()?;
        let mut out = Vec::new();
        match self.waited(wait, &mut out) {
            Ok(()) => Ok(out),
            Err(fault) => Err(self.fail(fault)),
        }
    }

    fn waited(&mut self, id: TurnId, out: &mut Vec<Step>) -> Result<(), Fault> {
        let waiting = self
            .pending
            .iter()
            .position(|t| t.wait.is_some_and(|(due, _)| due == id));
        let Some(at) = waiting else {
            return Ok(());
        };
        let turn = &mut self.pending[at];
        let Some((_, wait)) = turn.wait.take() else {
            return Ok(());
        };
        match wait {
            Wait::Speech if turn.voiced || turn.started || turn.heard => return Ok(()),
            // Nothing of it will come. It ends in its place, so the next one's reply is not taken for it.
            Wait::Speech => {
                turn.unheard = true;
                turn.gave_up = true;
                self.cut_read_out = false;
            }
            Wait::Words => turn.gave_up = true,
            Wait::Settled if turn.fresh => {
                self.wait(at, Wait::Settled, out);
                return Ok(());
            }
            Wait::Settled => {}
            Wait::Reply if turn.started => return Ok(()),
            // What still comes of a text to read out, later than this, is nobody's sentence's either.
            Wait::Reply => self.cut_read_out |= turn.read_out,
        }
        if at == 0 {
            self.end(out)?;
        }
        Ok(())
    }

    /// Ends the oldest sentence, and those right behind it that nothing will come of.
    fn end(&mut self, out: &mut Vec<Step>) -> Result<(), Fault> {
        while let Some(mut turn) = self.pending.pop_front() {
            if let Some(call) = turn.held.take() {
                emit(out, LiveEvent::Call(call)); // with its words or not, spoken over or not: the caller decides
            }
            if turn.unheard {
                emit(out, LiveEvent::Progress(Progress::NoSpeech));
            }
            if !turn.priced {
                emit(out, LiveEvent::Usage(uncounted(UNREPORTED_REPLY_USD)));
            }
            emit(out, LiveEvent::TurnDone);
            let Some(next) = self.pending.front() else {
                if turn.continue_after && !turn.interrupted && !self.speaking {
                    self.expect_reply(out)?;
                }
                return Ok(());
            };
            if !next.unheard {
                return if next.interrupted {
                    Ok(())
                } else {
                    self.pass_on(out)
                };
            }
        }
        Ok(())
    }

    /// The reply the model owes after [`Self::respond`].
    fn expect_reply(&mut self, out: &mut Vec<Step>) -> Result<(), Fault> {
        let at = self.pending.len();
        if at >= MAX_PENDING {
            return Err(Fault::Backlog);
        }
        self.pending.push_back(Turn {
            continuation: true,
            heard: true,
            ..Turn::default()
        });
        self.wait(at, Wait::Reply, out);
        Ok(())
    }

    // --- what this machine sends ---------------------------------------------------------------------------------

    /// Stops an audible reply at local speech onset, even if the new words stay on this machine: its late audio is
    /// dropped here. The server finishes it unheard; a new activity would cut it there.
    pub fn interrupt_playback(&mut self) -> Steps {
        self.ready()?;
        if let Some(turn) = self.pending.back_mut().filter(|t| t.audio_started) {
            turn.interrupted = true;
        }
        Ok(Vec::new())
    }

    /// The local detector hears the person. The new activity cuts the reply in progress on the server; here its late
    /// audio is dropped.
    pub fn speech_start(&mut self) -> Steps {
        self.ready()?;
        let mut out = Vec::new();
        self.speaking = true;
        self.has_audio = false;
        self.voiced = false;
        let unread = self
            .pending
            .back()
            .is_some_and(|t| t.read_out && !t.started);
        // One cut before is still to end while no sentence was sent since.
        self.cut_read_out = unread || (self.cut_read_out && self.pending.is_empty());
        // A reply that is owed and has not begun ends unanswered: the new activity's reply is not it.
        let owed = |t: &Turn| t.continuation && !t.started;
        if self.pending.len() == 1 && self.pending.front().is_some_and(owed) {
            if let Err(fault) = self.end(&mut out) {
                return Err(self.fail(fault));
            }
        }
        if let Some(last) = self.pending.back_mut() {
            last.interrupted = true;
        }
        if self.brief.configure() {
            self.update(&mut out);
        }
        for text in self.brief.notes() {
            tell(&mut out, &text);
        }
        // One that had no speech in it was never ended: this sentence goes on in it.
        if !std::mem::replace(&mut self.activity, true) {
            realtime(&mut out, "activityStart", json!({}));
        }
        Ok(out)
    }

    /// 16 kHz PCM16 of the sentence being said. Nothing is sent outside a sentence.
    pub fn audio(&mut self, pcm16_16k: &[u8]) -> Steps {
        self.ready()?;
        if pcm16_16k.len() > MAX_AUDIO_BYTES {
            return Err(Fault::TooLarge);
        }
        let mut out = Vec::new();
        // Whole samples only: an odd byte would garble all that follows.
        let pcm = &pcm16_16k[..pcm16_16k.len() & !1];
        if self.speaking && !pcm.is_empty() {
            out.push(Step::Send(Wire::sound(
                "audio",
                r#"{"realtimeInput":{"audio":{"data":""#,
                pcm,
                SPEECH_END,
            )));
            self.has_audio = true;
        }
        Ok(out)
    }

    /// Whether this picture may go with the sentence now: one a sentence, while it is said, after some of its speech.
    pub fn accepts(&self, picture: Picture) -> bool {
        self.phase == Phase::Ready && self.speaking && self.has_audio && self.brief.accepts(picture)
    }

    /// [`Self::accepts`] for the running task's picture.
    pub fn accepts_frame(&self) -> bool {
        self.accepts(Picture::Task)
    }

    /// One JPEG with the sentence being said. One that may not go now, or is no JPEG or too large, changes nothing.
    pub fn picture(&mut self, picture: Picture, jpeg: &[u8]) -> Steps {
        self.ready()?;
        let mut out = Vec::new();
        if self.accepts(picture) {
            if let Some(image) = self.brief.picture(picture, jpeg) {
                let video = json!({"data": image, "mimeType": "image/jpeg"});
                realtime(&mut out, "video", video);
            }
        }
        Ok(out)
    }

    /// The running task's picture ([`Picture::Task`]).
    pub fn frame(&mut self, jpeg: &[u8]) -> Steps {
        self.picture(Picture::Task, jpeg)
    }

    /// The sentence ended. The server answers it without being asked again.
    pub fn speech_end(&mut self) -> Steps {
        self.ready()?;
        self.speaking = false;
        if !std::mem::take(&mut self.has_audio) {
            return Err(Fault::NoSpeech);
        }
        let at = self.pending.len();
        if at >= MAX_PENDING {
            return Err(self.fail(Fault::Backlog));
        }
        let mut out = Vec::new();
        self.activity = false;
        realtime(&mut out, "activityEnd", json!({}));
        self.brief.sentence_sent();
        let voiced = std::mem::take(&mut self.voiced);
        self.pending.push_back(Turn {
            voiced,
            ..Turn::default()
        });
        if !voiced {
            self.wait(at, Wait::Speech, &mut out);
        }
        Ok(out)
    }

    fn update(&self, out: &mut Vec<Step>) {
        let (instruction, declarations) = self.rules();
        let update = json!({"contextUpdate": {
            "systemInstruction": instruction,
            "tools": {"tools": declarations},
        }});
        out.push(Step::Send(Wire::untyped("contextUpdate", update)));
    }

    /// Tells an idle connection it is still wanted: the current rules again, nothing the model answers.
    pub fn keep_alive(&mut self) -> Steps {
        self.ready()?;
        self.brief.configure();
        let mut out = Vec::new();
        self.update(&mut out);
        Ok(out)
    }

    /// What came before, said by this machine, as untrusted context: the person's own words, nothing of the screen.
    pub fn context(&mut self, summary: &str) -> Steps {
        self.ready()?;
        let mut out = Vec::new();
        if !summary.is_empty() && self.brief.takes_task() {
            tell(&mut out, &format!("{CONTEXT_HEAD}\n{summary}"));
        }
        Ok(out)
    }

    /// A line of status that asks for no reply.
    pub fn note(&mut self, text: &str) -> Steps {
        self.ready()?;
        let mut out = Vec::new();
        if self.brief.takes_task() {
            tell(&mut out, text);
        }
        Ok(out)
    }

    /// A result goes once, and only to a call the model made: it is sent back under the call's own name.
    fn result(
        &mut self,
        call_id: &str,
        result: &str,
        scheduling: &'static str,
        out: &mut Vec<Step>,
    ) -> bool {
        let Some(name) = self.calls.remove(call_id) else {
            return false;
        };
        // `scheduling` sits beside `response`: inside it, it was ignored and the model spoke after every call.
        let response = json!({"id": call_id, "name": name, "response": {"result": result}, "scheduling": scheduling});
        out.push(Step::Send(Wire::untyped(
            "toolResponse",
            json!({"toolResponse": {"functionResponses": [response]}}),
        )));
        true
    }

    /// A tool result the model says nothing about.
    pub fn tool_result(&mut self, call_id: &str, result: &str) -> Steps {
        self.ready()?;
        let mut out = Vec::new();
        self.result(call_id, result, SILENT, &mut out);
        Ok(out)
    }

    /// A tool result the model says something after, in a reply of its own.
    pub fn respond(&mut self, call_id: &str, result: &str) -> Steps {
        self.ready()?;
        let mut out = Vec::new();
        if !self.result(call_id, result, WHEN_IDLE, &mut out) {
            return Ok(out);
        }
        if let Some(turn) = self.pending.front_mut() {
            turn.continue_after = true;
        } else if !self.speaking {
            if let Err(fault) = self.expect_reply(&mut out) {
                return Err(self.fail(fault));
            }
        }
        Ok(out)
    }

    /// A text of this computer that the model reads out, in a reply of its own: it is played, and can call nothing.
    /// Nothing is sent while the person speaks or a reply is owed.
    pub fn say(&mut self, text: &str) -> Steps {
        self.ready()?;
        let mut out = Vec::new();
        if self.speaking || !self.pending.is_empty() || text.trim().is_empty() {
            return Ok(out);
        }
        if !std::mem::take(&mut self.activity) {
            realtime(&mut out, "activityStart", json!({}));
        }
        realtime(&mut out, "text", json!(text));
        realtime(&mut out, "activityEnd", json!({}));
        self.brief.sentence_sent(); // with the picture of one begun and never ended
        if let Err(fault) = self.expect_reply(&mut out) {
            return Err(self.fail(fault));
        }
        if let Some(turn) = self.pending.back_mut() {
            turn.read_out = true;
        }
        Ok(out)
    }

    /// Ends the session. A reply that ended while its call waited for words is billed all the same; one that never
    /// ended is the caller's to count.
    pub fn close(&mut self) -> Vec<Step> {
        let mut out = Vec::new();
        for _ in self.pending.iter().filter(|t| t.ended && !t.priced) {
            emit(&mut out, LiveEvent::Usage(uncounted(UNREPORTED_REPLY_USD)));
        }
        self.pending.clear();
        self.ids.clear();
        self.calls.clear();
        self.phase = Phase::Closed;
        self.speaking = false;
        self.has_audio = false;
        out
    }
}

#[cfg(test)]
mod tests;
