//! The voice session's state, and what the host tells it. Every input returns at once. What it leads to is in
//! [`Session::drain`], in order.
//!
//! Where the Python session awaits something (a change taken, a card answered, a task begun or over), a [`Flow`] is
//! parked with a deadline. The model's later events wait in line behind its own flow. Speech, buttons and ticks do not.

use std::collections::{BTreeSet, VecDeque};

use vayun_realtime::port::{LiveEvent, START_TASK, STEER};
use vayun_realtime::rules::TaskView;
use vayun_speech::overlap::Overlap;

use crate::event::Event;
use crate::hands::World;
use crate::link::{Connecting, Keeper};
use crate::model::Step;
use crate::output::{ConnId, Field, Mark, Output, Send};
use crate::profile::Profile;
use crate::reply::Waiting;
use crate::speech::EarState;
use crate::strings;
use crate::turn::{Turns, NO_EPOCH};

pub(crate) const STEER_WAIT_S: f64 = 3.0;
pub(crate) const ANSWER_WAIT_S: f64 = 2.0;
/// The most a sentence waits for the task its first words asked for.
const EARLY_WAIT_S: f64 = 2.0;
/// The most a stopped task may take to let go before the next thing said is looked at.
const OVER_WAIT_S: f64 = 10.0;
/// A request sent to start that has not begun after this is taken as not started.
pub(crate) const START_WAIT_S: f64 = 10.0;
/// Speech shown on the bar while it is said.
const HEARING_SHOWN: usize = 80;
/// Model events in line at most, and their bytes of sound and text. More than a reply of 30 s in small pieces; past it
/// the connection is closed.
const MAX_INBOX: usize = 4096;
const MAX_INBOX_BYTES: usize = 8 * 1024 * 1024;
/// Sentences looked back at. The model keeps far fewer waiting.
const TURNS_KEPT: u32 = 32;

/// What the host may set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub cap_usd_per_hour: f64,
    /// Without `keep_open`, a connection idle for this long is closed.
    pub idle_close_s: f64,
    pub reply_timeout_s: f64,
    /// The connection stays open while voice is on, and is reopened when it drops.
    pub keep_open: bool,
    /// A task may start on the first words of a sentence.
    pub early_start: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            cap_usd_per_hour: 5.0,
            idle_close_s: 60.0,
            reply_timeout_s: 8.0,
            keep_open: true,
            early_start: false,
        }
    }
}

/// The overlay's switch-on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub ear: EarState,
    pub sound: bool,
    /// "Approve confirmations by voice".
    pub answers: bool,
    /// "My language" by its tag, or None for automatic.
    pub language: Option<String>,
}

/// How a task begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtStart {
    Run,
    /// The person said pause to it before it began: it begins paused by voice.
    Paused,
    /// They cancelled it: end it before its first step, as stopped.
    Stopped,
    /// Voice gave it up: end it before its first step, as withdrawn.
    Withdrawn,
}

/// A task that ended by itself with its answer.
pub struct Finished<'a> {
    pub result: &'a str,
    /// The language of its request by name, when that is clear.
    pub language: Option<&'a str>,
}

/// Why a connection did not open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unreached {
    /// The provider answered and refused its settings (`SetupFault::Refused`).
    Refused,
    Failed,
}

/// A request sent to start, until its task begins.
pub(crate) struct Sent {
    pub at: f64,
}

/// The sentence whose request started last, for the rest of it said right after.
pub(crate) struct StartedBy {
    pub n: u32,
    pub ended: f64,
    pub words: String,
    pub epoch: i64,
}

/// A request that waits for the sentence said after it.
pub(crate) struct Deferred {
    pub n: u32,
    pub epoch: i64,
    pub words: String,
    pub heard: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartHold {
    Pause,
    Stop,
    Withdrawn,
}

/// A request on its way to start that was held, stopped or given up meanwhile.
pub(crate) struct HoldStart {
    pub words: String,
    pub at: f64,
    pub kind: StartHold,
}

/// A request whose number was read back, or that did not say which.
#[derive(Clone)]
pub(crate) struct Unchecked {
    pub n: u32,
    pub epoch: i64,
    pub name: &'static str,
    pub words: String,
}

#[derive(Clone)]
pub(crate) struct Vague {
    pub n: u32,
    pub epoch: i64,
    pub words: String,
}

/// What a flow waits for.
pub(crate) enum Wait {
    /// The task this sentence's first words asked for begins.
    Begun(u32),
    /// The task of this epoch has let go.
    Over(i64),
    Steer {
        task: String,
        text: String,
    },
    Answer {
        id: String,
        allow: bool,
    },
}

/// Steps that follow each other, the next one last.
pub(crate) struct Flow {
    /// The connection it came from: that one's later events wait.
    pub model: Option<ConnId>,
    pub steps: Vec<Step>,
    /// How the last wait ended.
    pub taken: bool,
}

struct Parked {
    flow: Flow,
    wait: Wait,
    until: f64,
    result: Option<bool>,
}

/// One voice session, on or off. No Debug: it holds what the person said.
pub struct Session {
    pub(crate) limits: Limits,
    pub(crate) profile: Profile,
    pub(crate) now: f64,
    pub(crate) on: bool,
    pub(crate) ear: EarState,
    pub(crate) sound: bool,
    pub(crate) answers: bool,
    pub(crate) language: Option<String>,
    out: Vec<Output>,

    // The connection.
    pub(crate) link: Option<ConnId>,
    pub(crate) last_id: u64,
    pub(crate) connecting: Option<Connecting>,
    pub(crate) keeper: Keeper,
    /// Seconds of speech not yet with the network.
    pub(crate) backlog_s: f64,
    pub(crate) told_task: Option<TaskView>,
    inbox: VecDeque<(ConnId, LiveEvent)>,
    parked: Vec<Parked>,

    // Sentences.
    pub(crate) turns: Turns,
    pub(crate) last_n: u32,
    /// The sentence being said, or whose reply may still ask for something.
    pub(crate) turn: Option<u32>,
    /// The one in progress when the latest began.
    pub(crate) before: Option<u32>,
    /// Those the model was given, oldest first, each until its reply ends. It answers in order.
    pub(crate) pending: VecDeque<u32>,
    pub(crate) waiting: Option<Waiting>,
    /// Those that ended while the connection was still opening.
    pub(crate) after_open: Vec<u32>,
    pub(crate) speech_started: f64,
    pub(crate) last_speech: f64,
    pub(crate) checked: f64,
    pub(crate) last_end: Option<(u32, f64)>,
    /// Sentences the ear said were cut off in the middle.
    pub(crate) incomplete: BTreeSet<u32>,
    /// The newest ended sentence that said, or may have said, pause or stop.
    pub(crate) stop_said: u32,
    /// A sentence spoken over that delivered nothing: the task is owed a pause.
    pub(crate) owed_pause: Option<u32>,
    /// "Continue" alone does not go on past this sentence.
    pub(crate) retry_after: u32,
    pub(crate) behind: bool,
    pub(crate) listening: bool,

    // Tasks.
    /// Counts the tasks that began or ended.
    pub(crate) epoch: i64,
    pub(crate) sent: Option<Sent>,
    pub(crate) sent_words: String,
    pub(crate) began_words: String,
    pub(crate) started_by: Option<StartedBy>,
    pub(crate) hold_start: Option<HoldStart>,
    /// A request on its way, all of its words, and when they were said.
    pub(crate) rest_on_start: Option<(String, String, f64)>,
    pub(crate) early_turn: Option<u32>,
    /// It was refused as it began: its end is not the end of a task that ran.
    refused_at_start: bool,
    pub(crate) queued: Vec<String>,
    pub(crate) behind_start: bool,
    pub(crate) deferred: Vec<Deferred>,
    pub(crate) vague: Option<Vague>,
    pub(crate) unchecked: Option<Unchecked>,
    /// The person's own words, for a connection that is opened later.
    pub(crate) lines: VecDeque<String>,

    // Playback, spending and the bar.
    pub(crate) overlap: Overlap,
    pub(crate) app_said: Vec<(Option<u32>, String)>,
    pub(crate) spent_usd: f64,
    pub(crate) reported: bool,
    pub(crate) last_frame: Option<u64>,
    activity: Option<(&'static str, String, bool)>,
}

impl Session {
    pub fn new(limits: Limits, profile: Profile) -> Self {
        Self {
            limits,
            profile,
            now: 0.0,
            on: false,
            ear: EarState::Missing,
            sound: true,
            answers: false,
            language: None,
            out: Vec::new(),
            link: None,
            last_id: 0,
            connecting: None,
            keeper: Keeper::default(),
            backlog_s: 0.0,
            told_task: None,
            inbox: VecDeque::new(),
            parked: Vec::new(),
            turns: Turns::default(),
            last_n: 0,
            turn: None,
            before: None,
            pending: VecDeque::new(),
            waiting: None,
            after_open: Vec::new(),
            speech_started: 0.0,
            last_speech: 0.0,
            checked: 0.0,
            last_end: None,
            incomplete: BTreeSet::new(),
            stop_said: 0,
            owed_pause: None,
            retry_after: 0,
            behind: false,
            listening: false,
            epoch: 0,
            sent: None,
            sent_words: String::new(),
            began_words: String::new(),
            started_by: None,
            hold_start: None,
            rest_on_start: None,
            early_turn: None,
            refused_at_start: false,
            queued: Vec::new(),
            behind_start: false,
            deferred: Vec::new(),
            vague: None,
            unchecked: None,
            lines: VecDeque::new(),
            overlap: Overlap::default(),
            app_said: Vec::new(),
            spent_usd: 0.0,
            reported: false,
            last_frame: None,
            activity: None,
        }
    }

    // --- what the host may ask ------------------------------------------------------------------------------------

    pub fn is_on(&self) -> bool {
        self.on
    }

    pub fn is_connected(&self) -> bool {
        self.link.is_some()
    }

    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    /// What to do now, in order. Take it after every input, and do all of it before the next one.
    pub fn drain(&mut self) -> Vec<Output> {
        std::mem::take(&mut self.out)
    }

    // --- on and off -----------------------------------------------------------------------------------------------

    /// The provider is picked while voice is off.
    pub fn set_profile(&mut self, profile: Profile) -> bool {
        if !self.on {
            self.profile = profile;
        }
        self.profile == profile
    }

    /// The overlay's switch, on. With no recognizer nothing turns on: "stop" would have to wait for the cloud.
    pub fn turn_on(&mut self, w: &mut World<'_>, start: Start) {
        self.at(w);
        if self.on {
            return;
        }
        (self.ear, self.sound) = (start.ear, start.sound);
        if start.ear == EarState::Missing {
            self.say_state(strings::NO_COMMAND_MODEL);
            return self.settle(w);
        }
        self.on = true;
        (self.answers, self.language) = (start.answers, start.language);
        self.activity = None;
        self.keeper = Keeper::default();
        (self.last_speech, self.checked) = (self.now, self.now);
        if start.ear == EarState::Loading {
            self.say_state(strings::LOADING_SPEECH);
        } else {
            self.say_state("");
            self.emit(Event::Ready);
        }
        self.settle(w);
    }

    /// The recognizer finished loading, or could not.
    pub fn ear_loaded(&mut self, w: &mut World<'_>, ready: bool) {
        self.at(w);
        let was = std::mem::replace(&mut self.ear, if ready { EarState::Ready } else { EarState::Missing });
        self.mark("live_spotter", vec![("ready", Field::Flag(ready))]);
        if self.on && !ready {
            if self.turn.is_some_and(|n| self.turns.get(n).withheld) {
                w.hands.pause(); // nothing here heard it: it may be "stop"
            }
            self.go_off(w, strings::NO_COMMAND_MODEL, "bridge");
        } else if self.on && was == EarState::Loading {
            self.say_state("");
            self.emit(Event::Ready);
        }
        self.settle(w);
    }

    /// Voice off. `reason` is shown to the person, `why` only goes to the log.
    pub fn turn_off(&mut self, w: &mut World<'_>, reason: &str, why: &'static str) {
        self.at(w);
        self.answers = false;
        self.go_off(w, reason, why);
        self.settle(w);
    }

    pub(crate) fn go_off(&mut self, w: &mut World<'_>, reason: &str, why: &'static str) {
        self.on = false;
        self.deferred.clear();
        self.waiting = None;
        (self.listening, self.behind) = (false, false);
        self.mark("live_turned_off", vec![("why", Field::Code(why))]);
        let unfinished = std::mem::take(&mut self.after_open).into_iter().chain(self.turn.take());
        // What the person said goes with the switch: nothing said later answers it or goes on from it. A "stop" to a task
        // on its way (`hold_start`) still counts.
        self.lines.clear();
        self.app_said.clear();
        (self.unchecked, self.vague, self.started_by, self.last_end) = (None, None, None, None);
        self.drop_queue();
        if self.steering() && w.hands.running() {
            w.hands.pause(); // a change still on its way: never on with the old plan
        } else {
            w.hands.release_soft_hold();
        }
        if let Some(connecting) = self.connecting.take() {
            self.out.push(Output::Close(connecting.id));
        }
        self.close(w);
        for n in unfinished {
            self.turns.at(n).forget_sound();
            self.begin(w, vec![Step::DropEarly(n)]);
        }
        self.say_state(reason);
    }

    /// The speaker button. Off also cuts what is being said.
    pub fn set_sound(&mut self, w: &mut World<'_>, on: bool) {
        self.at(w);
        self.sound = on;
        if self.on && !on {
            self.cut_reply();
        }
        self.settle(w);
    }

    // --- tasks ----------------------------------------------------------------------------------------------------

    /// A task begins: called once [`crate::Hands::running`] is true for it, before its first step, with the words it was
    /// asked for. Whatever the answer, [`Session::task_ended`] follows when it is over.
    pub fn task_begins(&mut self, w: &mut World<'_>, request: &str) -> AtStart {
        self.at(w);
        self.forget();
        let request = request.trim();
        self.began_words = request.to_owned();
        if let Some((sent, whole, at)) = self.rest_on_start.take() {
            if sent.trim() == request && self.now - at < START_WAIT_S {
                self.begin(
                    w,
                    vec![Step::SteerRest {
                        words: whole,
                        then: None,
                    }],
                );
            }
        }
        let hold = self
            .hold_start
            .take()
            .filter(|hold| hold.words.trim() == request && self.now - hold.at < START_WAIT_S);
        let at_start = match hold.map(|hold| hold.kind) {
            None => AtStart::Run,
            Some(StartHold::Pause) => {
                w.hands.pause();
                AtStart::Paused
            }
            Some(StartHold::Stop) => AtStart::Stopped,
            Some(StartHold::Withdrawn) => AtStart::Withdrawn,
        };
        self.refused_at_start = matches!(at_start, AtStart::Stopped | AtStart::Withdrawn);
        self.settle(w);
        at_start
    }

    /// The task is over and has let go: with its answer, or None after a stop, a failure or a refusal at its start.
    /// Called once [`crate::Hands::running`] is false.
    pub fn task_ended(&mut self, w: &mut World<'_>, finished: Option<Finished<'_>>) {
        self.at(w);
        self.forget();
        let refused = std::mem::take(&mut self.refused_at_start);
        if refused {
            // It never ran, so nothing that waited behind it is lost with it.
            self.behind_start = true;
            self.start_queue_head(w);
        } else {
            self.after_task(w, finished.is_some());
        }
        if let Some(done) = finished {
            let text = w.text.scrub(done.result);
            self.say(w, strings::SAY_RESULT, &text, done.language);
        }
        self.settle(w);
    }

    /// A card is on screen now: it is read out.
    pub fn asks(&mut self, w: &mut World<'_>, question: &str, language: Option<&str>) {
        self.at(w);
        let text = w.text.scrub(question);
        let mut template = strings::SAY_QUESTION.to_owned();
        if !self.answers {
            template.push_str(strings::ON_SCREEN);
        }
        self.say(w, &template, &text, language);
        self.settle(w);
    }

    /// Resume was pressed and did something: the person goes on with the plan as it is, whatever was lost before.
    pub fn resumed_by_button(&mut self, w: &mut World<'_>) {
        self.at(w);
        (self.retry_after, self.owed_pause) = (0, None);
        self.settle(w);
    }

    /// The cancel button by the queued request.
    pub fn cancel_queue(&mut self, w: &mut World<'_>) {
        self.at(w);
        self.drop_queue();
        self.settle(w);
    }

    /// A follow-up came for this task, and the task took it or did not. Matched by its words to the change that
    /// `voice_steer` sent; any other is the person's own and changes nothing here. True when it was voice's.
    pub fn steered(&mut self, w: &mut World<'_>, task: &str, text: &str, taken: bool) -> bool {
        self.at(w);
        let ours = self.parked.iter_mut().find(|p| {
            p.result.is_none()
                && matches!(&p.wait, Wait::Steer { task: t, text: said } if t == task && said.trim() == text.trim())
        });
        let found = ours.map(|parked| parked.result = Some(taken)).is_some();
        self.settle(w);
        found
    }

    /// This question was answered: by its button, or because voice asked for it.
    pub fn answered(&mut self, w: &mut World<'_>, id: &str, allowed: bool) {
        self.at(w);
        for parked in &mut self.parked {
            if let Wait::Answer { id: asked, allow } = &parked.wait {
                if asked == id && parked.result.is_none() {
                    parked.result = Some(allowed == *allow);
                }
            }
        }
        self.settle(w);
    }

    /// The time, at least ten times a second while voice is on, also when nothing else happens.
    pub fn tick(&mut self, w: &mut World<'_>) {
        self.at(w);
        self.settle(w);
    }

    /// The model's events of a connection, in the order it gave them.
    pub fn model(&mut self, w: &mut World<'_>, id: ConnId, event: LiveEvent) {
        self.at(w);
        let waiting: usize = self.inbox.iter().map(|(_, event)| bytes(event)).sum();
        let full = self.inbox.len() >= MAX_INBOX || waiting + bytes(&event) > MAX_INBOX_BYTES;
        if self.link == Some(id) && full {
            // Closed first: what waits is then only billed.
            self.mark("live_inbox_full", Vec::new());
            self.close(w);
            self.say_state("");
        }
        self.inbox.push_back((id, event));
        self.settle(w);
    }

    // --- inside ---------------------------------------------------------------------------------------------------

    /// The time of this input. A clock that went back or is no number stands still.
    pub(crate) fn at(&mut self, w: &World<'_>) {
        if w.now.is_finite() {
            self.now = self.now.max(w.now);
        }
    }

    pub(crate) fn emit(&mut self, event: Event) {
        self.out.push(Output::Event(event));
    }

    pub(crate) fn push(&mut self, output: Output) {
        self.out.push(output);
    }

    pub(crate) fn mark(&mut self, event: &'static str, fields: Vec<(&'static str, Field)>) {
        self.out.push(Output::Mark(Mark { event, fields }));
    }

    pub(crate) fn alert(&mut self, text: impl Into<String>) {
        self.emit(Event::Alert(text.into()));
    }

    pub(crate) fn say_state(&mut self, reason: &str) {
        let state = Event::State {
            provider: self.profile.provider.id(),
            on: self.on,
            connected: self.link.is_some(),
            spent_usd: self.spent_usd,
            reason: reason.to_owned(),
        };
        self.emit(state);
    }

    /// One thing for the open connection, if there is one.
    pub(crate) fn send(&mut self, what: Send) -> bool {
        let Some(id) = self.link else {
            return false;
        };
        self.out.push(Output::Send(id, what));
        true
    }

    pub(crate) fn begin(&mut self, w: &mut World<'_>, steps: Vec<Step>) {
        let flow = Flow {
            model: None,
            steps,
            taken: false,
        };
        self.run(w, flow);
    }

    pub(crate) fn begin_model(&mut self, w: &mut World<'_>, id: ConnId, steps: Vec<Step>) {
        let flow = Flow {
            model: Some(id),
            steps,
            taken: false,
        };
        self.run(w, flow);
    }

    fn run(&mut self, w: &mut World<'_>, mut flow: Flow) {
        while let Some(step) = flow.steps.pop() {
            let Some(wait) = self.step(w, step, &mut flow) else {
                continue;
            };
            let most = match &wait {
                Wait::Begun(_) => EARLY_WAIT_S,
                Wait::Over(_) => OVER_WAIT_S,
                Wait::Steer { .. } => STEER_WAIT_S,
                Wait::Answer { .. } => ANSWER_WAIT_S,
            };
            self.parked.push(Parked {
                flow,
                wait,
                until: self.now + most,
                result: None,
            });
            return;
        }
    }

    /// Something the open connection sent is still being done: its later events wait.
    pub(crate) fn model_busy(&self) -> bool {
        self.link.is_some() && self.parked.iter().any(|p| p.flow.model == self.link)
    }

    /// Something a connection asked for is still being done, also when that one is gone.
    pub(crate) fn parked_for_model(&self) -> bool {
        self.parked.iter().any(|p| p.flow.model.is_some())
    }

    /// Whether a spoken change is on its way to the task.
    pub(crate) fn steering(&self) -> bool {
        self.parked.iter().any(|p| matches!(p.wait, Wait::Steer { .. }))
    }

    /// How a wait ended, or None while it goes on.
    fn over(&self, w: &World<'_>, parked: &Parked) -> Option<bool> {
        if parked.result.is_some() {
            return parked.result;
        }
        let late = self.now >= parked.until;
        match &parked.wait {
            Wait::Begun(n) if !(self.turns.get(*n).early && self.starting(w)) => Some(true),
            Wait::Begun(_) => (late || !self.on).then_some(false),
            Wait::Over(epoch) => (*epoch != self.epoch || !w.hands.running() || late).then_some(true),
            // The task ended meanwhile: nobody will take it.
            Wait::Steer { .. } => (late || !w.hands.running()).then_some(false),
            Wait::Answer { .. } => late.then_some(false),
        }
    }

    /// Goes on with whatever can go on, until nothing can.
    pub(crate) fn settle(&mut self, w: &mut World<'_>) {
        loop {
            let ready = (0..self.parked.len()).find_map(|i| Some((i, self.over(w, &self.parked[i])?)));
            if let Some((i, result)) = ready {
                let Parked { mut flow, wait, .. } = self.parked.remove(i);
                if let (Wait::Begun(n), false) = (&wait, result) {
                    self.give_up_start(*n);
                }
                flow.taken = result;
                self.run(w, flow);
                continue;
            }
            if !self.model_busy() {
                if let Some((id, event)) = self.inbox.pop_front() {
                    self.model_event(w, id, event);
                    continue;
                }
            }
            if self.opening_over(w) || self.reply_over(w) || self.keep_connected(w) {
                continue;
            }
            break;
        }
        self.show_activity(w);
        self.forget_old_turns();
    }

    /// A task began or ended: the person's earlier words go, and a reply to anything said until now acts on no later one.
    fn forget(&mut self) {
        let was_starting = self.sent_recently();
        self.overlap = Overlap::default();
        if self.on {
            self.emit(Event::Cut);
        }
        self.lines.clear();
        self.epoch += 1;
        if let Some(n) = self.early_turn {
            if self.turns.get(n).early && was_starting {
                self.keep_said(n, self.epoch - 1);
            }
        }
        (self.retry_after, self.owed_pause) = (0, None);
        self.sent = None;
        self.behind_start = false;
    }

    /// The task a sentence's first words asked for did not begin in time: it ends as it begins.
    fn give_up_start(&mut self, n: u32) {
        let turn = self.turns.at(n);
        (turn.early, turn.task_epoch) = (false, NO_EPOCH);
        self.hold_start = Some(HoldStart {
            words: self.sent_words.clone(),
            at: self.now,
            kind: StartHold::Withdrawn,
        });
        self.sent = None;
    }

    /// Tells the bar what voice does now, when that changed.
    fn show_activity(&mut self, w: &World<'_>) {
        if !self.on {
            return;
        }
        let turn = self.turn.map(|n| self.turns.get(n));
        let saying = turn.is_some_and(|t| !t.spoken);
        let (state, text) = match turn {
            Some(t) if saying && !t.withheld => ("hearing", tail(&t.partial, HEARING_SHOWN)),
            _ if self.now < self.overlap.until => ("speaking", String::new()),
            Some(_) if !saying => ("thinking", String::new()),
            _ => ("listening", String::new()),
        };
        let now = (state, text, self.resumes(w));
        if self.activity.as_ref() != Some(&now) {
            self.activity = Some(now.clone());
            let (state, text, resumes) = now;
            self.emit(Event::Activity { state, text, resumes });
        }
    }

    /// Whether a spoken "continue" would let the paused task go on: what the table refuses is not offered.
    fn resumes(&self, w: &World<'_>) -> bool {
        if !w.hands.paused() || self.retry_after != 0 {
            return false;
        }
        match self.turn {
            Some(n) if !self.turns.get(n).spoken => !self.turns.get(n).unfinished_before,
            last => !self.undecided(last),
        }
    }

    fn forget_old_turns(&mut self) {
        let oldest = self.last_n.saturating_sub(TURNS_KEPT);
        let waiting = self.waiting.as_ref().map(|w| w.n);
        let named = [self.turn, self.before, self.owed_pause, self.early_turn, waiting];
        let (pending, opening) = (&self.pending, &self.after_open);
        self.turns
            .keep(|n| n > oldest || named.contains(&Some(n)) || pending.contains(&n) || opening.contains(&n));
    }

    /// It runs the person's words.
    pub(crate) fn takes_text(name: &str) -> bool {
        name == START_TASK || name == STEER
    }
}

/// How much of an event is outside data.
fn bytes(event: &LiveEvent) -> usize {
    match event {
        LiveEvent::Audio(data) => data.len(),
        LiveEvent::Said(text) | LiveEvent::Heard { text, .. } => text.len(),
        _ => 0,
    }
}

/// The last characters of a text.
fn tail(text: &str, most: usize) -> String {
    let skip = text.chars().count().saturating_sub(most);
    text.chars().skip(skip).collect()
}
