//! One conversation, on a thread of its own. `vayun-voice-session` decides everything; here its inputs come from the
//! inbox and its outputs go where they belong: the page, a connection, the running task. This thread waits for the
//! inbox only, never for the network, the page or the task, so that a spoken "stop" is heard while all of them hang.
use super::director::Rooms;
use super::hub::{Hub, Pulse};
use super::inbox::{Control, Inbox, Input, News, Refused};
use super::mailbox::{Mailbox, Out};
use super::pictures::{Painter, Subject};
use super::playback::{Playback, PACKET};
use super::wire::{Cancels, Tally, Wire};
use super::{line_of, state, Provider, ANSWER_ALOUD, CAPPED, CUT_OFF, NO_AUDIO, REFUSED};
use crate::native_agent::holds::TaskNote;
use crate::native_voice::bar::Shares;
use crate::native_voice::desk::{Desk, Over};
use crate::native_voice::ear::{Found, Listener};
use crate::native_voice::realtime::{
    connection::{Cancel, Transport, VoiceConnection},
    port::Call,
    wire::Budget,
};
use crate::native_voice::text::{language_of, Checks};
use crate::native_voice::Frame;
use std::fmt::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant};
use vayun_voice_session::{
    strings, Block, ConnId, Ear, EarFault, EarState, Edge, Event, Field, Finished, Hands as _, Ledger, Limits,
    LiveEvent, Mark, Opening, Output, Profile, Send as Say, Session, Start, Unreached, World,
};

/// What cloud voice may spend in any hour, in dollars, whichever voice spent it (`live_voice.CAP_USD_PER_HOUR`).
pub(super) const CAP_USD: f64 = 5.0;
/// The session core wants to know the time ten times a second.
const TICK: Duration = Duration::from_millis(100);
/// The longest look at the inbox, so that playback and the clock go on.
const WAIT: Duration = Duration::from_millis(50);
/// A working microphone always sends sound. Without any for this long it is broken, and a "stop" would go unheard.
const MIC_SILENT: Duration = Duration::from_secs(10);
/// How long a conversation that is over waits for the cost of its connections. A later one books by itself.
const LAST_BILLS: Duration = Duration::from_secs(2);
/// 16 kHz PCM16.
const BYTES_PER_S: f64 = 32_000.0;

/// What a conversation needs of this computer. The listener and the ear are created and used on its own thread.
pub(super) trait Studio: std::marker::Send + Sync + 'static {
    type Socket: Transport;
    fn provider(&self) -> Provider;
    /// Whether it may control a task. Without that it only talks.
    fn controls(&self) -> bool {
        self.provider().controls_tasks()
    }
    /// Whether a spoken request may be offered in the bar as a draft. Off, unless the person's own opt-in says so.
    fn drafts(&self) -> bool {
        false
    }
    /// Whether the speech models, the key and the address are here, or what is missing. It connects to nothing.
    fn ready(&self) -> Result<(), &'static str>;
    /// The local speech detector. Without one nothing is heard, and nothing is connected.
    fn listener(&self) -> Option<Box<dyn Listener>>;
    /// The local recognizer of short commands. Only a conversation that controls tasks asks for it.
    fn ear(&self) -> Option<Box<dyn Ear>>;
    /// What all voices spent in the last hour, and the last reply's cost. None when it cannot be told.
    fn spent(&self) -> Option<(f64, f64)>;
    fn charge(&self, usd: f64);
    /// Reads the key and opens one connection, or says why not, also in this app's words.
    fn connect(
        &self,
        opening: &Opening,
        shares: Shares,
        budget: Budget,
        cancel: &Cancel,
    ) -> Result<VoiceConnection<Self::Socket>, (Unreached, &'static str)>;
    /// One small JPEG of the main display, if the person is there to see it too.
    fn screen(&self, stop: &dyn Fn() -> bool) -> Option<Vec<u8>>;
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// What is left of the hour, or None at the cap. As before each sentence in the bridge, twice the last reply's cost
/// must still fit. It is read from the shared file, so turning voice off and on, or restarting, gives nothing back.
pub(super) fn left(studio: &impl Studio) -> Option<f64> {
    let (hour, last) = studio.spent()?;
    let known = hour.is_finite() && last.is_finite() && hour >= 0.0 && last >= 0.0;
    (known && hour + 2.0 * last < CAP_USD).then_some(CAP_USD - hour)
}

struct Book<S> {
    studio: Arc<S>,
    /// This conversation's part.
    spent: f64,
}

impl<S: Studio> Ledger for Book<S> {
    fn snapshot(&mut self) -> Option<(f64, f64)> {
        self.studio.spent()
    }

    fn add(&mut self, usd: f64) {
        self.spent += usd;
        self.studio.charge(usd);
    }
}

/// The ear of a voice that only talks. No word can hold a task there, so none is listened for.
struct NoWords;

impl Ear for NoWords {
    fn begin(&mut self) -> Result<(), EarFault> {
        Ok(())
    }

    fn accept(&mut self, _: &[u8]) -> Result<String, EarFault> {
        Ok(String::new())
    }

    fn finish(&mut self) -> Result<String, EarFault> {
        Ok(String::new())
    }
}

/// What a conversation shares with the worker that owns it.
#[derive(Clone)]
pub(super) struct Line {
    pub(super) id: u64,
    pub(super) inbox: Inbox,
    pub(super) cancels: Cancels,
    pub(super) mailbox: Mailbox,
    pub(super) hub: Hub,
    pub(super) pulse: Arc<Pulse>,
    pub(super) rooms: Arc<Rooms>,
}

/// What the person's switch says.
#[derive(Clone)]
pub(super) struct Asked {
    pub(super) sound: bool,
    pub(super) shares: Shares,
    /// The tag of "My language".
    pub(super) language: Option<String>,
}

/// Runs until it is given up or voice must go off. The reason is for one that said none itself.
pub(super) fn converse<S: Studio>(studio: &Arc<S>, line: &Line, asked: &Asked) -> &'static str {
    let mut talk = match Talk::open(studio, line, asked) {
        Ok(talk) => talk,
        Err(reason) => return reason,
    };
    talk.begin(asked);
    talk.run();
    talk.leave();
    CUT_OFF
}

/// What an output led to. The core must hear of it only after the rest of its batch was done.
enum Next {
    Failed(ConnId),
    Lost(ConnId),
    NoPicture(u32),
    Capped,
    /// The detector could not start again.
    Deaf,
    /// The page does not keep up. What it was not told may have mattered.
    Unseen,
}

struct Talk<'a, S: Studio> {
    studio: &'a Arc<S>,
    line: &'a Line,
    shares: Shares,
    /// It may control a task. Without that nothing it says reaches one.
    controls: bool,
    session: Session,
    desk: Desk,
    book: Book<S>,
    checks: Checks,
    listener: Box<dyn Listener>,
    ear: Box<dyn Ear>,
    playback: Playback,
    /// The open one, and those that still have to say what they cost.
    wires: Vec<Wire>,
    painter: Option<Painter>,
    /// The detector hears speech.
    speaking: bool,
    /// Nobody speaks and no reply is due, as the bar was told.
    idle: bool,
    /// The replies that are due on the open connection.
    tally: Tally,
    /// The next sentence that ends was cut off at its longest.
    cut_off: bool,
    /// The last sentence was whole, no other one waited with it, and nothing was said over it.
    alone: bool,
    /// Why the last connection did not open.
    unreached: &'static str,
    /// Whether a connection is open, and the note next to it, as the page was told.
    told: (bool, String),
    unseen: bool,
    behind: usize,
    ticked: Instant,
    heard_at: Instant,
}

impl<'a, S: Studio> Talk<'a, S> {
    /// Everything that can be missing, before anything is connected or the microphone opens.
    fn open(studio: &'a Arc<S>, line: &'a Line, asked: &Asked) -> Result<Self, &'static str> {
        left(&**studio).ok_or(CAPPED)?;
        studio.ready()?;
        let controls = studio.controls();
        // Loading takes a moment, and a person who turned voice off meanwhile does not wait for the rest.
        let wanted = || if line.inbox.is_over() { Err(CUT_OFF) } else { Ok(()) };
        wanted()?;
        let listener = studio.listener().ok_or(strings::NO_VAD_MODEL)?;
        wanted()?;
        let ear = if controls {
            studio.ear().ok_or(strings::NO_COMMAND_MODEL)?
        } else {
            Box::new(NoWords)
        };
        wanted()?;
        let mut profile = Profile::of(studio.provider().into());
        if !controls {
            (profile.pictures, profile.task, profile.context, profile.say) = (false, false, false, false);
        }
        let limits = Limits {
            cap_usd_per_hour: CAP_USD,
            ..Limits::default()
        };
        let now = studio.now();
        Ok(Self {
            studio,
            line,
            shares: asked.shares,
            controls,
            session: Session::new(limits, profile),
            desk: Desk::new(now, asked.shares, controls),
            book: Book {
                studio: studio.clone(),
                spent: 0.0,
            },
            checks: Checks {
                drafts: studio.drafts(),
            },
            listener,
            ear,
            playback: Playback::default(),
            wires: Vec::new(),
            painter: None,
            speaking: false,
            idle: false,
            tally: Tally::default(),
            cut_off: false,
            alone: false,
            unreached: "",
            told: (false, String::new()),
            unseen: false,
            behind: 0,
            ticked: now,
            heard_at: now,
        })
    }

    fn begin(&mut self, asked: &Asked) {
        if self.controls {
            self.line.hub.attach(self.line.id);
            self.line.hub.set_ready(self.line.id, true);
        }
        let start = Start {
            ear: EarState::Ready,
            sound: asked.sound,
            answers: asked.shares.answers,
            language: asked.language.clone(),
        };
        self.line.inbox.listen(true);
        self.tell(|session, world| session.turn_on(world, start));
    }

    fn run(&mut self) {
        while self.session.is_on() {
            self.step();
        }
    }

    fn step(&mut self) {
        let input = self.line.inbox.next(WAIT);
        self.line.pulse.go_on();
        self.take(input);
        let behind = self.wires.last().map_or(0, Wire::behind);
        if std::mem::replace(&mut self.behind, behind) != behind {
            self.tell(|session, world| session.sent_behind(world, behind as f64 / BYTES_PER_S));
        }
        let now = self.studio.now();
        if now.saturating_duration_since(self.ticked) >= TICK {
            self.ticked = now;
            self.desk.look();
            self.wires.retain(|wire| !wire.is_done());
            self.tell(|session, world| session.tick(world));
        }
        if self.session.is_on() && now.saturating_duration_since(self.heard_at) >= MIC_SILENT {
            self.device(NO_AUDIO);
        }
        self.play(now);
    }

    // --- the core -----------------------------------------------------------------------------------------------------

    fn with<R>(&mut self, call: impl FnOnce(&mut Session, &mut World<'_>) -> R) -> R {
        let mut world = World {
            now: self.desk.seconds(self.studio.now()),
            hands: &mut self.desk,
            ledger: &mut self.book,
            text: &self.checks,
        };
        call(&mut self.session, &mut world)
    }

    /// One input, and all that follows from it.
    fn tell<R>(&mut self, call: impl FnOnce(&mut Session, &mut World<'_>) -> R) -> R {
        let said = self.with(call);
        self.perform();
        said
    }

    fn perform(&mut self) {
        loop {
            let outputs = self.session.drain();
            if outputs.is_empty() {
                return;
            }
            let mut after = Vec::new();
            for output in outputs {
                after.extend(self.act(output));
            }
            for next in after {
                self.follow(next);
            }
        }
    }

    fn follow(&mut self, next: Next) {
        match next {
            // Given up with the conversation, whose own end is on its way. A connection that is lost by itself pauses the
            // task for a sentence nobody answered.
            Next::Failed(_) | Next::Lost(_) if self.line.cancels.are_over() => {}
            Next::Failed(id) => self.with(|session, w| session.connected(w, id, Err(Unreached::Failed))),
            Next::Lost(id) => self.with(|session, w| session.link_lost(w, id)),
            Next::NoPicture(sentence) => self.with(|session, w| session.picture(w, sentence, None)),
            Next::Capped => self.with(|session, w| session.turn_off(w, CAPPED, "capped")),
            Next::Deaf => self.with(|session, w| session.detector_failed(w)),
            Next::Unseen => {
                self.line.mailbox.end(self.line.id, CUT_OFF);
                self.desk.pause();
                self.with(|session, w| session.turn_off(w, CUT_OFF, "behind"));
            }
        }
    }

    fn act(&mut self, output: Output) -> Option<Next> {
        match output {
            Output::Event(event) => return self.show(event),
            Output::Connect(opening) => return self.connect(opening),
            Output::Close(id) => {
                if let Some(wire) = self.wires.iter().find(|wire| wire.id == id) {
                    wire.cancel();
                }
            }
            Output::Send(id, what) => {
                match what {
                    Say::SpeechStart => self.alone = false,
                    Say::SpeechEnd => self.alone = !self.tally.waits() && !std::mem::take(&mut self.cut_off),
                    _ => {}
                }
                self.tally.sent(&what);
                let what = if self.controls { what } else { talk_only(what) };
                let wire = self.wires.iter().find(|wire| wire.id == id);
                let sent = wire.is_some_and(|wire| wire.send(what));
                return (!sent).then_some(Next::Lost(id));
            }
            Output::TakePicture { sentence, task } => {
                return (!self.ask_for_picture(sentence, task)).then_some(Next::NoPicture(sentence));
            }
            Output::ResetDetector => {
                self.cut_off |= std::mem::take(&mut self.speaking);
                return (!self.listener.reset()).then_some(Next::Deaf);
            }
            Output::Mark(mark) => diagnostic!("{}", note_of(&mark)),
        }
        None
    }

    fn connect(&mut self, opening: Opening) -> Option<Next> {
        if left(&**self.studio).is_none() {
            return Some(Next::Capped);
        }
        let id = opening.id;
        self.tally = Tally::default();
        let Line {
            inbox, cancels, rooms, ..
        } = self.line;
        match Wire::open(self.studio, inbox, cancels, rooms, opening, self.shares) {
            Some(wire) => self.wires.push(wire),
            None => return Some(Next::Failed(id)),
        }
        None
    }

    fn ask_for_picture(&mut self, sentence: u32, task: bool) -> bool {
        let subject = if task {
            self.desk.shot().map(Subject::Task)
        } else {
            Some(Subject::Display)
        };
        let Some(subject) = subject else { return false };
        if self.painter.is_none() {
            self.painter = Painter::start(self.studio, &self.line.inbox, &self.line.cancels);
        }
        self.painter
            .as_ref()
            .is_some_and(|painter| painter.ask(sentence, subject))
    }

    // --- the page -----------------------------------------------------------------------------------------------------

    fn show(&mut self, mut event: Event) -> Option<Next> {
        match &mut event {
            Event::Audio(pcm) => {
                self.playback.push(pcm);
                return None;
            }
            Event::Cut => self.playback.clear(),
            Event::Activity { state, text, resumes } => {
                self.idle = *state == "listening";
                if !self.controls {
                    (*text, *resumes) = (String::new(), false);
                }
            }
            // The core has one text for both, and only this one says what the person can do.
            Event::State { reason, .. } if *reason == strings::UNREACHABLE && self.unreached == REFUSED => {
                REFUSED.clone_into(reason);
            }
            Event::Intent { text, heard, .. } if !self.controls => {
                text.clear();
                heard.clear();
            }
            // The note next to the request says it already.
            Event::Alert(text) if !self.controls && *text == strings::TYPE_IT => return None,
            // A voice that only talks hands on a draft at most, and that without a transcript next to it.
            Event::Request { heard, submit, .. } if !self.controls && (*submit || !heard.is_empty()) => return None,
            Event::Steer { .. } | Event::Answer { .. } | Event::Queue { .. } if !self.controls => return None,
            _ => {}
        }
        let sent = match &event {
            Event::Request { text, submit: true, .. } => Some(text.clone()),
            _ => None,
        };
        let line = line_of(event.to_json());
        let out = match event {
            Event::State {
                on,
                connected,
                spent_usd,
                reason,
                ..
            } => {
                self.told = (connected, reason);
                Out::State {
                    on,
                    spent: spent_usd,
                    line,
                }
            }
            Event::Cut => Out::Cut(line),
            _ => Out::Say(line),
        };
        // The page may act on it before this thread goes on.
        let at = self.studio.now();
        let shown = self.post(out);
        if let Some(words) = sent.filter(|_| shown.is_none()) {
            self.desk.request_sent(at, &words);
        }
        shown
    }

    /// The core tells the cost only when something else changes. The person sees it after every reply.
    fn show_cost(&mut self) {
        if !self.session.is_on() {
            return;
        }
        let (connected, reason) = &self.told;
        let spent = self.book.spent;
        let line = state(self.studio.provider(), true, *connected, spent, reason);
        if let Some(next) = self.post(Out::State { on: true, spent, line }) {
            self.follow(next);
            self.perform();
        }
    }

    /// A page that is told nothing any more must not leave a task running unheard. One that ended this is only gone.
    fn post(&mut self, out: Out) -> Option<Next> {
        let last = matches!(out, Out::State { on: false, .. });
        if self.unseen || self.line.mailbox.post(self.line.id, out) {
            return None;
        }
        if last {
            self.line.mailbox.end(self.line.id, CUT_OFF);
        }
        if !self.session.is_on() || self.line.inbox.is_over() {
            return None;
        }
        self.unseen = true;
        Some(Next::Unseen)
    }

    fn play(&mut self, now: Instant) {
        while let Some(packet) = self.playback.next(now) {
            debug_assert!(packet.len() <= PACKET);
            if let Some(next) = self.post(Out::Audio(line_of(Event::Audio(packet).to_json()))) {
                self.follow(next);
                return self.perform();
            }
        }
    }

    // --- what comes in ------------------------------------------------------------------------------------------------

    fn take(&mut self, input: Input) {
        match input {
            Input::Control(control) => self.control(control),
            Input::Worker(worker) => self.desk.take(worker),
            Input::LostNote => {
                self.desk.pause();
                self.turn_off(CUT_OFF, "behind");
            }
            Input::Note(note) => self.note(note),
            Input::LostSound => self.fell_behind(),
            Input::Frame(frame) => self.hear(&frame),
            Input::Wire(id, news) => self.news(id, news),
            Input::Picture(sentence, jpeg) => self.tell(|session, w| session.picture(w, sentence, jpeg)),
            Input::Nothing => {}
            Input::Gone => self.turn_off(CUT_OFF, "closed"),
        }
    }

    fn turn_off(&mut self, reason: &str, why: &'static str) {
        self.tell(|session, w| session.turn_off(w, reason, why));
    }

    /// Nothing more is heard, so the task waits first.
    fn device(&mut self, reason: &str) {
        self.desk.pause();
        self.turn_off(reason, "input_failed");
    }

    fn control(&mut self, control: Control) {
        match control {
            Control::Off(why) => self.turn_off("", why),
            Control::Closed(reason) => {
                self.desk.close();
                self.turn_off(reason, "closed");
            }
            Control::Device(reason) => self.device(&reason),
            Control::Sound(on) => self.tell(|session, w| session.set_sound(w, on)),
            Control::CancelQueue => self.tell(|session, w| session.cancel_queue(w)),
            // The core takes the opposite answer as "not taken", and has the person answer on the screen.
            Control::Refused(Refused::Answer(id)) => {
                if let Some(allow) = self.desk.answer_refused(&id) {
                    self.tell(|session, w| session.answered(w, &id, !allow));
                }
            }
            Control::Refused(Refused::Steer(task)) => self.change_refused(&task),
        }
    }

    fn change_refused(&mut self, task: &str) {
        if let Some(words) = self.desk.change_refused(task) {
            self.tell(|session, w| session.steered(w, task, &words, false));
        }
    }

    fn note(&mut self, note: TaskNote) {
        match note {
            TaskNote::Worker(worker) => self.desk.take(worker),
            TaskNote::Begun { task, request } => {
                let request = self.desk.begun(task.clone(), request);
                let start = self.with(|session, w| session.task_begins(w, &request));
                self.desk.decided(&task, start);
                self.perform();
            }
            TaskNote::Asked { id, words, .. } => {
                let Some(words) = words.filter(|_| self.desk.is_open(&id)) else {
                    return;
                };
                let language = language_of(self.desk.request());
                self.tell(|session, w| session.asks(w, &words, language));
            }
            TaskNote::Answered { id, allow, .. } => {
                self.desk.answer_refused(&id);
                self.tell(|session, w| session.answered(w, &id, allow));
            }
            TaskNote::Steered { task, text, taken } => {
                if self.tell(|session, w| session.steered(w, &task, &text, taken)) {
                    self.desk.change_over(&task, &text);
                }
            }
            TaskNote::NotTaken { task } => self.change_refused(&task),
            TaskNote::Resumed { .. } => self.tell(|session, w| session.resumed_by_button(w)),
            TaskNote::Ended { task, done } => match self.desk.ended(&task, done.is_some()) {
                Over::Nobodys => {}
                Over::NotBegun => self.tell(|session, w| session.task_ended(w, None)),
                Over::Task { request, leaves } => {
                    let finished = done.as_deref().map(|summary| Finished {
                        result: if leaves { summary } else { "" },
                        language: language_of(&request),
                    });
                    self.tell(|session, w| session.task_ended(w, finished));
                }
            },
        }
    }

    fn hear(&mut self, frame: &Frame) {
        self.heard_at = self.studio.now();
        let Some(mut heard) = self.listener.feed(&frame.0) else {
            return self.tell(|session, w| session.detector_failed(w));
        };
        self.speaking = heard.speaking;
        let edge = match &heard.found {
            None => None,
            Some(Found::Start(preroll)) => Some(Edge::Start(preroll)),
            Some(Found::Cancel) => Some(Edge::Cancel),
            Some(Found::End) => Some(Edge::End),
        };
        let block = Block {
            pcm: &frame.0,
            edges: edge.as_slice(),
            speaking: heard.speaking,
            speech_s: heard.speech_s,
        };
        self.mic(&block);
        if let Some(Found::Start(preroll)) = &mut heard.found {
            preroll.fill(0);
        }
        self.perform();
    }

    fn mic(&mut self, block: &Block<'_>) {
        let mut world = World {
            now: self.desk.seconds(self.studio.now()),
            hands: &mut self.desk,
            ledger: &mut self.book,
            text: &self.checks,
        };
        self.session.mic(&mut world, &mut *self.ear, block);
    }

    /// The sound that did not fit is gone, and a "stop" may be in it. The core holds the task and drops the sentence. The
    /// detector starts anew, so that no later piece is joined to an earlier one.
    fn fell_behind(&mut self) {
        self.tell(|session, w| session.fell_behind(w));
        let speaking = std::mem::take(&mut self.speaking);
        if !self.listener.reset() {
            return self.tell(|session, w| session.detector_failed(w));
        }
        if speaking {
            self.mic(&Block {
                pcm: &[],
                edges: &[Edge::End],
                speaking: false,
                speech_s: 0.0,
            });
            self.perform();
        }
    }

    fn news(&mut self, id: ConnId, news: News) {
        match news {
            News::Unreached(..) if self.line.cancels.are_over() => {}
            News::Up => self.tell(|session, w| session.connected(w, id, Ok(()))),
            News::Unreached(why, text) => {
                self.unreached = text;
                self.tell(|session, w| session.connected(w, id, Err(why)));
            }
            // Between sentences only, or the one being said goes with the connection. It is told again.
            News::Event(LiveEvent::GoingAway) if self.in_use(id) => {}
            News::Event(mut event) => {
                if let LiveEvent::Call(call) = &mut event {
                    self.only_a_sure_draft(call);
                }
                let open = self.wires.last().is_some_and(|wire| wire.id == id);
                let ended = open.then(|| self.tally.told(&event)).flatten();
                self.tell(|session, w| session.model(w, id, event));
                if let Some(ended) = ended {
                    self.playback.finish();
                    if ended.unknown {
                        self.not_written();
                    }
                    self.show_cost();
                }
            }
            News::Lost => self.tell(|session, w| session.link_lost(w, id)),
        }
    }

    /// OpenRouter writes the words down in a request of its own. When that failed there is nothing to decide by, and with
    /// no task to hold the core says nothing of it.
    fn not_written(&mut self) {
        if !self.idle || self.studio.provider() != Provider::OpenRouter || self.desk.running() {
            return;
        }
        if let Some(next) = self.show(Event::Alert(strings::SAY_AGAIN.to_owned())) {
            self.follow(next);
            self.perform();
        }
    }

    /// Words that may be another sentence's, or not all of this one, are no draft. The core takes four fields and no other
    /// for one, and refuses the request aloud otherwise.
    fn only_a_sure_draft(&self, call: &mut Call) {
        if self.checks.drafts && !self.alone {
            call.args.insert("unsure".into(), true.into());
        }
    }

    fn in_use(&self, id: ConnId) -> bool {
        !self.idle || self.wires.iter().any(|wire| wire.id == id && wire.is_busy())
    }

    // --- the end ------------------------------------------------------------------------------------------------------

    /// Voice is off. A "stop" may still be on its way to a request that voice sent: it counts when that begins.
    fn leave(&mut self) {
        let Line {
            id,
            inbox,
            hub,
            pulse,
            rooms,
            ..
        } = self.line;
        inbox.listen(false);
        self.playback.clear();
        self.desk.close();
        pulse.set_waits(true);
        while self.desk.waits(self.studio.now()) && rooms.is_newest(*id) {
            let input = inbox.next(WAIT);
            pulse.go_on();
            if matches!(input, Input::Gone) {
                break;
            }
            self.take(input);
        }
        hub.set_ready(*id, false);
        self.desk.let_go(true);
        pulse.set_waits(false);
        pulse.leave();
        self.painter = None;
        for wire in &self.wires {
            wire.cancel();
        }
        let until = Instant::now() + LAST_BILLS;
        while self.wires.iter().any(|wire| !wire.is_done()) && Instant::now() < until {
            match inbox.next(WAIT) {
                Input::Wire(id, news) => self.news(id, news),
                Input::Gone => break,
                _ => {}
            }
        }
    }
}

/// The core tells the model to say what it cannot find out. This voice has no screen, so it must not guess at one.
fn talk_only(what: Say) -> Say {
    match what {
        Say::Respond { call_id, result } if result == strings::ANSWER_ALOUD => Say::Respond {
            call_id,
            result: ANSWER_ALOUD.into(),
        },
        what => what,
    }
}

/// A line of the log. A mark holds codes, sizes and times only.
fn note_of(mark: &Mark) -> String {
    let mut line = format!("voice {}", mark.event);
    for (name, value) in &mark.fields {
        let _ = match value {
            Field::Code(code) => write!(line, " {name}={code}"),
            Field::Count(n) => write!(line, " {name}={n}"),
            Field::Number(n) => write!(line, " {name}={n:.3}"),
            Field::Flag(on) => write!(line, " {name}={on}"),
        };
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_is_one_line_of_codes_and_numbers() {
        let mark = Mark {
            event: "live_intent",
            fields: vec![
                ("intent", Field::Code("question")),
                ("turn", Field::Count(3)),
                ("after_s", Field::Number(0.5)),
                ("done", Field::Flag(false)),
            ],
        };
        assert_eq!(
            note_of(&mark),
            "voice live_intent intent=question turn=3 after_s=0.500 done=false"
        );
    }

    #[test]
    fn only_the_answer_about_the_screen_is_worded_anew() {
        let respond = |result: &str| Say::Respond {
            call_id: "c".into(),
            result: result.into(),
        };
        assert!(talk_only(respond(strings::ANSWER_ALOUD)) == respond(ANSWER_ALOUD));
        assert!(talk_only(respond(strings::NOT_DONE)) == respond(strings::NOT_DONE));
    }
}
