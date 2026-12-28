//! The rules that hold whatever the model, with a task, a recognizer, a model and a clock that a test drives. The names
//! are those of `bridge/tests/test_live_voice*.py`, `test_voice_*.py`, `test_early_start.py` and `test_local_words.py`.

use serde_json::{json, Map, Value};
use vayun_realtime::port::{Call, LiveEvent, Usage, INTENT};

use crate::hands::{Hands, Held, Ledger, Question, Text, World};
use crate::output::{ConnId, Field, Mark, Opening, Output, Send};
use crate::speech::{Block, Ear, EarFault, EarState, Edge};
use crate::{AtStart, Event, Finished, Limits, Profile, Provider, Session, Start, Unreached};

mod card;
mod clarify;
mod decide;
mod early;
mod echo;
mod events;
mod gaps;
mod interrupt;
mod join;
mod live;
mod local;
mod numbers;
mod picture;
mod quiet;
mod races;
mod resume;
mod review;
mod sound;
mod undelivered;
mod windows;

pub const BLOCK_S: f64 = 0.02;
/// How long [`Voice::speak`] speaks: longer than a noise or an acknowledgement.
const SENTENCE_S: f64 = 1.2;

pub fn loud() -> Vec<u8> {
    level(4000)
}

pub fn level(value: i16) -> Vec<u8> {
    value.to_le_bytes().repeat(320)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Stop,
    Withdraw,
}

/// The engine's side: one task, what holds it and its card.
pub struct App {
    pub now: f64,
    pub running: bool,
    pub task: String,
    pub tasks: usize,
    pub request: String,
    pub last_request: String,
    pub held: Held,
    /// The person's hands are on the mouse or keyboard.
    pub desk: bool,
    pub question: Option<Question>,
    pub asking: bool,
    /// The task takes a spoken change that the bar passed on, or refuses it. None: the bar never passes it on.
    pub takes: Option<bool>,
    /// The bar passes a spoken answer on to the card.
    pub answers: bool,
    pub steered: Vec<String>,
    pub heard: Vec<String>,
    pub screen: bool,
    pub idle_screen: bool,
    pub progress: String,
    pub listens: bool,
    pub may_start: bool,
    pub ending: Option<End>,
    pub ended: Vec<End>,
    /// The task lets go at once when it is stopped.
    pub lets_go: bool,
    pub pauses: usize,
}

impl Default for App {
    fn default() -> Self {
        Self {
            now: 0.0,
            running: false,
            task: String::new(),
            tasks: 0,
            request: String::new(),
            last_request: String::new(),
            held: Held::No,
            desk: false,
            question: None,
            asking: false,
            takes: Some(true),
            answers: true,
            steered: Vec::new(),
            heard: Vec::new(),
            screen: false,
            idle_screen: false,
            progress: String::new(),
            listens: false,
            may_start: true,
            ending: None,
            ended: Vec::new(),
            lets_go: true,
            pauses: 0,
        }
    }
}

impl App {
    /// The hands-off watch: a touch pauses the task, whatever voice holds.
    pub fn touch(&mut self) {
        if self.running && self.question.is_none() && self.held != Held::Other {
            self.held = Held::Hands { since: self.now };
        }
    }
}

impl Hands for App {
    fn running(&self) -> bool {
        self.running
    }
    fn task(&self) -> String {
        self.task.clone()
    }
    fn held(&self) -> Held {
        self.held
    }
    fn soft_hold(&mut self) -> bool {
        if !self.running || self.question.is_some() {
            return false;
        }
        if self.held == Held::No {
            self.held = Held::Speaking;
        }
        self.held == Held::Speaking
    }
    fn release_soft_hold(&mut self) -> bool {
        if self.held != Held::Speaking {
            return false;
        }
        self.held = Held::No;
        if self.desk {
            self.touch();
        }
        !self.desk
    }
    fn pause(&mut self) -> bool {
        let pauses = self.running && matches!(self.held, Held::No | Held::Speaking);
        if pauses {
            self.held = Held::Voice;
            self.pauses += 1;
        }
        pauses
    }
    fn resume(&mut self) -> bool {
        let resumes = self.running && !matches!(self.held, Held::No | Held::Other);
        if resumes {
            self.held = Held::No;
        }
        resumes
    }
    fn stop(&mut self) {
        self.ending = Some(End::Stop);
    }
    fn withdraw(&mut self) {
        self.ending = Some(End::Withdraw);
    }
    fn steer(&mut self, _text: &str) -> bool {
        self.running
    }
    fn answer(&mut self, id: &str, _allow: bool) -> bool {
        self.question.as_ref().is_some_and(|q| q.id == id)
    }
    fn question(&self) -> Option<Question> {
        self.question.clone().filter(|_| self.running)
    }
    fn asking(&self) -> bool {
        self.running && self.asking
    }
    fn progress(&self) -> String {
        self.progress.clone()
    }
    fn last_request(&self) -> String {
        self.last_request.clone()
    }
    fn may_show(&self) -> bool {
        self.screen && self.running && matches!(self.held, Held::No | Held::Speaking)
    }
    fn may_show_idle(&self) -> bool {
        self.idle_screen && !self.running
    }
    fn listens(&self) -> bool {
        self.listens
    }
    fn hear(&mut self, words: &str) {
        self.heard.push(words.to_owned());
    }
    fn may_start(&self) -> bool {
        self.may_start
    }
}

/// The recognizer's words for the next sentences, given all at once.
#[derive(Default)]
pub struct Recognizer {
    pub words: String,
    /// Its final words, when they differ.
    pub last: Option<String>,
    pub fails: bool,
    pub fails_at_start: bool,
    pub fails_at_end: bool,
    pub begun: usize,
}

impl Ear for Recognizer {
    fn begin(&mut self) -> Result<(), EarFault> {
        self.begun += 1;
        if self.fails_at_start {
            return Err(EarFault);
        }
        Ok(())
    }
    fn accept(&mut self, _pcm: &[u8]) -> Result<String, EarFault> {
        if self.fails {
            return Err(EarFault);
        }
        Ok(self.words.clone())
    }
    fn finish(&mut self) -> Result<String, EarFault> {
        if self.fails || self.fails_at_end {
            return Err(EarFault);
        }
        Ok(self.last.take().unwrap_or_else(|| self.words.clone()))
    }
}

#[derive(Default)]
pub struct Meter {
    pub spent: Vec<f64>,
    pub broken: bool,
}

impl Ledger for Meter {
    fn snapshot(&mut self) -> Option<(f64, f64)> {
        (!self.broken).then(|| (self.spent.iter().sum(), self.spent.last().copied().unwrap_or(0.0)))
    }
    fn add(&mut self, usd: f64) {
        self.spent.push(usd);
    }
}

pub struct Checks;

impl Text for Checks {
    fn scrub(&self, text: &str) -> String {
        text.replace("sk-secret", "[redacted]")
    }
    fn plain(&self, text: &str) -> bool {
        !text.contains("://") && !text.starts_with('/')
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Line {
    Opens,
    Hangs,
    Fails,
    Refuses,
}

pub struct Voice {
    pub s: Session,
    pub app: App,
    pub ear: Recognizer,
    pub meter: Meter,
    pub now: f64,
    pub line: Line,
    pub events: Vec<Event>,
    pub sent: Vec<Send>,
    pub openings: Vec<Opening>,
    pub closed: Vec<ConnId>,
    pub marks: Vec<Mark>,
    pub pictures: Vec<(u32, bool)>,
    pub resets: usize,
}

/// As the app connects each provider in the Python tests: every ability, so each rule is seen.
pub fn able() -> Profile {
    Profile {
        pictures: true,
        task: true,
        context: true,
        say: true,
        language_at_setup: true,
        ..Profile::of(Provider::OpenAi)
    }
}

impl Voice {
    pub fn off(limits: Limits, profile: Profile) -> Self {
        Self {
            s: Session::new(limits, profile),
            app: App::default(),
            ear: Recognizer::default(),
            meter: Meter::default(),
            now: 100.0,
            line: Line::Opens,
            events: Vec::new(),
            sent: Vec::new(),
            openings: Vec::new(),
            closed: Vec::new(),
            marks: Vec::new(),
            pictures: Vec::new(),
            resets: 0,
        }
    }

    /// Voice on, its connection open.
    pub fn on() -> Self {
        Self::with_limits(Limits::default())
    }

    pub fn with_limits(limits: Limits) -> Self {
        let mut voice = Self::off(limits, able());
        voice.turn_on(false);
        voice
    }

    /// Voice on, and a task runs.
    pub fn running() -> Self {
        let mut voice = Self::on();
        voice.start("Export this report");
        voice
    }

    /// The same, with spoken answers.
    pub fn answering() -> Self {
        let mut voice = Self::off(Limits::default(), able());
        voice.turn_on(true);
        voice.start("Export this report");
        voice
    }

    pub fn turn_on(&mut self, answers: bool) {
        self.turn_on_with(Start {
            ear: EarState::Ready,
            sound: true,
            answers,
            language: None,
        });
    }

    pub fn turn_on_with(&mut self, start: Start) {
        self.with(|s, w, _| s.turn_on(w, start));
    }

    pub fn with<R>(&mut self, f: impl FnOnce(&mut Session, &mut World<'_>, &mut Recognizer) -> R) -> R {
        let result = self.call(f);
        self.pump();
        result
    }

    fn call<R>(&mut self, f: impl FnOnce(&mut Session, &mut World<'_>, &mut Recognizer) -> R) -> R {
        self.app.now = self.now;
        let mut w = World {
            now: self.now,
            hands: &mut self.app,
            ledger: &mut self.meter,
            text: &Checks,
        };
        f(&mut self.s, &mut w, &mut self.ear)
    }

    /// Does what the session asks for, as the host would.
    fn pump(&mut self) {
        loop {
            let out = self.s.drain();
            let ending = if self.app.lets_go { self.app.ending.take() } else { None };
            if out.is_empty() && ending.is_none() {
                return;
            }
            for output in out {
                self.perform(output);
            }
            if let Some(end) = ending {
                self.let_go(end);
            }
        }
    }

    fn perform(&mut self, output: Output) {
        match output {
            Output::Event(event) => {
                self.events.push(event.clone());
                match event {
                    Event::Steer { task, text } => {
                        if let Some(taken) = self.app.takes {
                            self.app.steered.extend(taken.then(|| text.clone()));
                            self.call(|s, w, _| s.steered(w, &task, &text, taken));
                        }
                    }
                    Event::Answer { id, allow, .. } if self.app.answers => {
                        self.app.question = None;
                        self.app.asking = false;
                        self.call(|s, w, _| s.answered(w, &id, allow));
                    }
                    _ => {}
                }
            }
            Output::Connect(opening) => {
                let id = opening.id;
                self.openings.push(opening);
                let result = match self.line {
                    Line::Opens => Ok(()),
                    Line::Hangs => return,
                    Line::Fails => Err(Unreached::Failed),
                    Line::Refuses => Err(Unreached::Refused),
                };
                self.call(|s, w, _| s.connected(w, id, result));
            }
            Output::Close(id) => self.closed.push(id),
            Output::Send(id, send) => {
                assert_eq!(
                    Some(id),
                    self.s.link.or(Some(id)),
                    "sent to a connection that is not open"
                );
                self.sent.push(send);
            }
            Output::TakePicture { sentence, task } => self.pictures.push((sentence, task)),
            Output::ResetDetector => self.resets += 1,
            Output::Mark(mark) => self.marks.push(mark),
        }
    }

    /// The stopped task has let go.
    pub fn let_go(&mut self, end: End) {
        self.app.ended.push(end);
        self.ends(None);
    }

    fn ends(&mut self, result: Option<&str>) {
        (self.app.running, self.app.held) = (false, Held::No);
        (self.app.question, self.app.asking) = (None, false);
        self.app.last_request = if result.is_some() {
            std::mem::take(&mut self.app.request)
        } else {
            String::new()
        };
        let finished = result.map(|result| Finished { result, language: None });
        self.call(|s, w, _| s.task_ended(w, finished));
    }

    // --- the task -------------------------------------------------------------------------------------------------

    pub fn start(&mut self, request: &str) -> AtStart {
        if self.app.running {
            self.stop();
        }
        self.app.tasks += 1;
        self.app.task = format!("t{}", self.app.tasks);
        self.app.request = request.to_owned();
        (self.app.running, self.app.held) = (true, Held::No);
        let at_start = self.with(|s, w, _| s.task_begins(w, request));
        if matches!(at_start, AtStart::Stopped | AtStart::Withdrawn) {
            self.stop();
        }
        at_start
    }

    /// The task ends by itself with its answer.
    pub fn finish(&mut self, result: &str) {
        self.ends(Some(result));
        self.pump();
    }

    pub fn stop(&mut self) {
        self.ends(None);
        self.pump();
    }

    pub fn ask(&mut self, id: &str) {
        self.app.question = Some(Question {
            id: id.into(),
            words: "Allow paste?".into(),
        });
        self.app.asking = true;
    }

    // --- the person -----------------------------------------------------------------------------------------------

    pub fn begin(&mut self) {
        self.now += BLOCK_S;
        self.block(&loud(), &[Edge::Start(&loud())], true, BLOCK_S);
    }

    pub fn block(&mut self, pcm: &[u8], edges: &[Edge<'_>], speaking: bool, speech_s: f64) {
        let block = Block {
            pcm,
            edges,
            speaking,
            speech_s,
        };
        self.with(|s, w, ear| s.mic(w, ear, &block));
    }

    /// Goes on speaking this long.
    pub fn go_on(&mut self, seconds: f64) {
        let mut said = BLOCK_S;
        while said < seconds {
            said += BLOCK_S;
            self.now += BLOCK_S;
            self.block(&loud(), &[], true, said);
        }
    }

    pub fn end(&mut self) {
        self.now += BLOCK_S;
        self.block(&level(0), &[Edge::End], false, 0.0);
    }

    pub fn knock_taken_back(&mut self) {
        self.now += BLOCK_S;
        self.block(&level(0), &[Edge::Cancel], false, 0.0);
    }

    /// One sentence as this computer hears it. The model says nothing yet.
    pub fn utter(&mut self, local: &str) {
        self.utter_for(local, SENTENCE_S);
    }

    pub fn utter_for(&mut self, local: &str, seconds: f64) {
        self.ear.words = local.to_owned();
        self.begin();
        self.go_on(seconds);
        self.end();
        self.ear.words.clear();
    }

    /// One sentence that this computer could not read, with the cloud's words for it.
    pub fn speak(&mut self, heard: &str) {
        self.utter("");
        self.now += 0.3;
        if !heard.is_empty() {
            self.says([self::heard(heard)]);
        }
    }

    /// The person's hands are on the mouse or keyboard.
    pub fn touch(&mut self) {
        self.app.now = self.now;
        self.app.touch();
    }

    pub fn wait(&mut self, seconds: f64) {
        let end = self.now + seconds;
        while self.now + 0.05 < end {
            self.now += 0.05;
            self.with(|s, w, _| s.tick(w));
        }
        self.now = end;
        self.with(|s, w, _| s.tick(w));
    }

    // --- the model ------------------------------------------------------------------------------------------------

    pub fn conn(&self) -> ConnId {
        self.openings.last().expect("a connection").id
    }

    pub fn says(&mut self, events: impl IntoIterator<Item = LiveEvent>) {
        let id = self.conn();
        self.says_on(id, events);
    }

    pub fn says_on(&mut self, id: ConnId, events: impl IntoIterator<Item = LiveEvent>) {
        for event in events {
            self.with(|s, w, _| s.model(w, id, event));
        }
    }

    // --- what came of it ------------------------------------------------------------------------------------------

    pub fn kinds(&self) -> Vec<&'static str> {
        self.events.iter().map(Event::kind).collect()
    }

    /// (intent, heard, done, note)
    pub fn intents(&self) -> Vec<(&str, &str, bool, &str)> {
        self.events
            .iter()
            .filter_map(|e| match e {
                Event::Intent {
                    intent,
                    heard,
                    done,
                    note,
                    ..
                } => Some((*intent, heard.as_str(), *done, note.as_str())),
                _ => None,
            })
            .collect()
    }

    pub fn last_intent(&self) -> (&str, &str, bool, &str) {
        *self.intents().last().expect("an intent")
    }

    pub fn intent_names(&self) -> Vec<&str> {
        self.intents().iter().map(|i| i.0).collect()
    }

    /// (text, heard, submit)
    pub fn requests(&self) -> Vec<(&str, &str, bool)> {
        self.events
            .iter()
            .filter_map(|e| match e {
                Event::Request {
                    text, heard, submit, ..
                } => Some((text.as_str(), heard.as_str(), *submit)),
                _ => None,
            })
            .collect()
    }

    pub fn request_texts(&self) -> Vec<&str> {
        self.requests().iter().map(|r| r.0).collect()
    }

    pub fn alerts(&self) -> Vec<&str> {
        self.events
            .iter()
            .filter_map(|e| match e {
                Event::Alert(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    pub fn queue(&self) -> Option<(&str, usize)> {
        self.events.iter().rev().find_map(|e| match e {
            Event::Queue { text, count } => Some((text.as_str(), *count)),
            _ => None,
        })
    }

    pub fn steers(&self) -> Vec<&str> {
        self.events
            .iter()
            .filter_map(|e| match e {
                Event::Steer { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    pub fn answers(&self) -> Vec<(&str, bool)> {
        self.events
            .iter()
            .filter_map(|e| match e {
                Event::Answer { id, allow, .. } => Some((id.as_str(), *allow)),
                _ => None,
            })
            .collect()
    }

    /// The last state told: (on, connected, reason).
    pub fn state(&self) -> (bool, bool, &str) {
        let last = self.events.iter().rev().find_map(|e| match e {
            Event::State {
                on, connected, reason, ..
            } => Some((*on, *connected, reason.as_str())),
            _ => None,
        });
        last.expect("a state")
    }

    pub fn reasons(&self) -> Vec<&str> {
        self.events
            .iter()
            .filter_map(|e| match e {
                Event::State { reason, .. } if !reason.is_empty() => Some(reason.as_str()),
                _ => None,
            })
            .collect()
    }

    /// The last activity told: (state, text, resumes).
    pub fn activity(&self) -> (&str, &str, bool) {
        let last = self.events.iter().rev().find_map(|e| match e {
            Event::Activity { state, text, resumes } => Some((*state, text.as_str(), *resumes)),
            _ => None,
        });
        last.expect("an activity")
    }

    pub fn audio(&self) -> Vec<&[u8]> {
        self.events
            .iter()
            .filter_map(|e| match e {
                Event::Audio(pcm) => Some(pcm.as_slice()),
                _ => None,
            })
            .collect()
    }

    /// Results the model says nothing after.
    pub fn results(&self) -> Vec<&str> {
        self.sent
            .iter()
            .filter_map(|s| match s {
                Send::ToolResult { result, .. } => Some(result.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Results it answers aloud.
    pub fn responses(&self) -> Vec<&str> {
        self.sent
            .iter()
            .filter_map(|s| match s {
                Send::Respond { result, .. } => Some(result.as_str()),
                _ => None,
            })
            .collect()
    }

    pub fn said_aloud(&self) -> Vec<&str> {
        self.sent
            .iter()
            .filter_map(|s| match s {
                Send::Say(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    pub fn count(&self, send: &Send) -> usize {
        self.sent.iter().filter(|s| *s == send).count()
    }

    pub fn audio_sent(&self) -> usize {
        self.sent
            .iter()
            .map(|s| if let Send::Audio(pcm) = s { pcm.len() } else { 0 })
            .sum()
    }

    pub fn marked(&self, event: &str) -> Vec<&Mark> {
        self.marks.iter().filter(|m| m.event == event).collect()
    }

    /// The code of a field in the last such line.
    pub fn code(&self, event: &str, field: &str) -> &'static str {
        let mark = *self.marked(event).last().expect("a mark");
        match mark.fields.iter().find(|(name, _)| *name == field) {
            Some((_, Field::Code(code))) => code,
            _ => "",
        }
    }
}

// --- what the model may send ------------------------------------------------------------------------------------------

fn args(value: Value) -> Map<String, Value> {
    value.as_object().cloned().expect("an object")
}

fn call(name: &str, value: Value) -> LiveEvent {
    LiveEvent::Call(Call {
        call_id: "c1".into(),
        name: name.into(),
        args: args(value),
    })
}

/// A call of the tools before `intent`.
pub fn old(name: &str) -> LiveEvent {
    call(name, json!({}))
}

pub fn old_text(name: &str, text: &str) -> LiveEvent {
    call(name, json!({"text": text}))
}

/// The one tool: the kind of what was said, and the words it rests on.
pub fn ear(kind: &str, evidence: &str) -> LiveEvent {
    call(INTENT, json!({"kind": kind, "evidence": evidence}))
}

pub fn ear_with(kind: &str, evidence: &str, more: Value) -> LiveEvent {
    let mut all = args(json!({"kind": kind, "evidence": evidence}));
    all.extend(args(more));
    call(INTENT, Value::Object(all))
}

pub fn heard(text: &str) -> LiveEvent {
    LiveEvent::Heard {
        text: text.into(),
        one_hearing: false,
    }
}

pub fn heard_once(text: &str) -> LiveEvent {
    LiveEvent::Heard {
        text: text.into(),
        one_hearing: true,
    }
}

pub fn said(text: &str) -> LiveEvent {
    LiveEvent::Said(text.into())
}

pub fn done() -> LiveEvent {
    LiveEvent::TurnDone
}

pub fn cost(usd: f64) -> LiveEvent {
    LiveEvent::Usage(Usage {
        usd,
        input_tokens: None,
        output_tokens: None,
        transcription: false,
    })
}

/// Reply audio that lasts this long, loud enough to count as playing.
pub fn reply(seconds: f64) -> LiveEvent {
    let samples = (seconds * 24_000.0) as usize;
    LiveEvent::Audio(1000_i16.to_le_bytes().repeat(samples))
}
