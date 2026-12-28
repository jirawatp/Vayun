//! The connection to the voice model: opened, kept, renewed and closed, and what it may cost.

use vayun_realtime::rules::TaskView;

use crate::event::Event;
use crate::hands::World;
use crate::model::Step;
use crate::output::{size, ConnId, Field, Opening, Output, Send};
use crate::session::{Session, Unreached};
use crate::strings;
use crate::turn::Turn;

/// The longest wait before a connection that keeps failing is tried again.
const RECONNECT_MAX_S: f64 = 30.0;
/// A connection that lived this long is reopened at once.
const STEADY_S: f64 = 10.0;
/// Characters of a result or a question that are read out.
const SAID_MOST: usize = 600;
/// Characters of the question on screen, or of the progress line, that the model is told.
const TOLD_MOST: usize = 4000;
/// Bytes of earlier words that a new connection is told. The newest go first.
const SUMMARY_BYTES: usize = 16 * 1024;
/// A connection that neither opened nor failed by now is given up. The transport's own waits end well before.
const OPEN_WAIT_S: f64 = 40.0;
/// Microphone and playback stay small enough to stop at once: 0.2 s of 24 kHz PCM16.
const PLAYED_BYTES: usize = 9600;

/// A connection being opened.
pub(crate) struct Connecting {
    pub id: ConnId,
    since: f64,
    /// Its settings carry the person's language, so a refusal may be about that.
    hinted: bool,
    /// The one try without it, after a refusal.
    unhinted: bool,
    task: Option<TaskView>,
}

/// Keeps a connection open while voice is on.
#[derive(Default)]
pub(crate) struct Keeper {
    opened: f64,
    pinged: f64,
    delay: f64,
    retry_at: f64,
}

impl Keeper {
    fn back_off(&mut self, now: f64) {
        self.delay = (2.0 * self.delay).clamp(1.0, RECONNECT_MAX_S);
        self.retry_at = now + self.delay;
    }

    fn at_once(&mut self, now: f64) {
        (self.delay, self.retry_at) = (0.0, now);
    }
}

impl Session {
    // --- what the host tells of it --------------------------------------------------------------------------------

    /// The connection [`Output::Connect`] asked for is open, or could not be opened.
    pub fn connected(&mut self, w: &mut World<'_>, id: ConnId, result: Result<(), Unreached>) {
        self.at(w);
        match self.connecting.take_if(|c| c.id == id) {
            Some(opening) => self.opened(w, opening, result),
            // Voice went off meanwhile, or another one took its place: nothing is said to it.
            None if result.is_ok() && self.link != Some(id) => self.push(Output::Close(id)),
            None => {}
        }
        self.settle(w);
    }

    /// Something could not be sent, or the connection broke. Never sent again on another one.
    pub fn link_lost(&mut self, w: &mut World<'_>, id: ConnId) {
        self.at(w);
        if self.link == Some(id) {
            self.mark("live_send_failed", Vec::new());
            self.close(w);
            self.say_state("");
        } else if let Some(opening) = self.connecting.take_if(|c| c.id == id) {
            self.opened(w, opening, Err(Unreached::Failed));
        }
        self.settle(w);
    }

    /// Seconds of speech written to the connection and not yet with the network, when the host can tell.
    pub fn sent_behind(&mut self, w: &mut World<'_>, seconds: f64) {
        self.at(w);
        self.backlog_s = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
        self.settle(w);
    }

    // --- opening and closing --------------------------------------------------------------------------------------

    pub(crate) fn connect(&mut self, w: &mut World<'_>) {
        if self.on && self.link.is_none() && self.connecting.is_none() {
            self.open(w, false);
        }
    }

    fn open(&mut self, w: &mut World<'_>, unhinted: bool) {
        self.last_id += 1;
        let id = ConnId(self.last_id);
        let language = self.language.clone().filter(|_| !unhinted);
        let task = self.profile.task.then(|| self.task_view(w));
        self.connecting = Some(Connecting {
            id,
            since: self.now,
            hinted: language.is_some() && self.profile.language_at_setup,
            unhinted,
            task: task.clone(),
        });
        self.push(Output::Connect(Opening {
            id,
            // Only a provider that is told of the question may answer it.
            answers: self.answers && self.profile.task,
            language,
            task,
        }));
    }

    /// Nobody said what became of the connection being opened: a sentence that waits for it holds the task, and that must
    /// end. True when it was given up.
    pub(crate) fn opening_over(&mut self, w: &mut World<'_>) -> bool {
        let now = self.now;
        let Some(opening) = self.connecting.take_if(|c| now - c.since >= OPEN_WAIT_S) else {
            return false;
        };
        self.push(Output::Close(opening.id));
        self.opened(w, opening, Err(Unreached::Failed));
        true
    }

    fn opened(&mut self, w: &mut World<'_>, opening: Connecting, result: Result<(), Unreached>) {
        if let Err(why) = result {
            let refused = why == Unreached::Refused;
            let fields = vec![
                ("refused", Field::Flag(refused)),
                ("language_hint", Field::Flag(opening.hinted)),
            ];
            self.mark("live_connect_failed", fields);
            if refused && opening.hinted {
                // One more try without the hint. A lost network is not about the language, which stays.
                return self.open(w, true);
            }
            self.keeper.back_off(self.now);
            self.say_state(strings::UNREACHABLE);
        } else {
            if opening.unhinted {
                self.language = None; // it connects without the hint, so the hint was why
                self.alert(strings::LANGUAGE_REFUSED);
            }
            self.link = Some(opening.id);
            (self.told_task, self.last_frame, self.backlog_s) = (opening.task, None, 0.0);
            (self.keeper.opened, self.keeper.pinged) = (self.now, self.now);
            self.mark("live_connected", vec![("summary_lines", size(self.lines.len()))]);
            self.say_state("");
            if self.profile.context {
                let summary = self.summary(w);
                self.send(Send::Context(summary));
            }
        }
        // Said while it was opening, in the order said.
        for n in std::mem::take(&mut self.after_open) {
            if self.turns.get(n).task_epoch != self.epoch || (self.link.is_none() && self.turn != Some(n)) {
                self.lost_before_link(w, n);
                if self.turn == Some(n) {
                    self.end_turn(w, strings::HELD_NOT_CAUGHT, None);
                }
            } else {
                self.finish_speech(w, n);
            }
        }
    }

    /// What a new connection is told: the task's state and the person's own earlier words.
    fn summary(&self, w: &World<'_>) -> String {
        let status = if !w.hands.running() {
            strings::STATUS_NONE
        } else if w.hands.paused() || w.hands.paused_by_hands() || w.hands.paused_by_other() {
            strings::STATUS_PAUSED
        } else {
            strings::STATUS_RUNNING
        };
        let mut summary = format!("Task: {status}");
        if !self.lines.is_empty() {
            summary.push_str("\nThe user said earlier:");
        }
        let mut room = SUMMARY_BYTES;
        let fits = |line: &&String| {
            let fits = line.len() <= room;
            room -= line.len().min(room);
            fits
        };
        let newest: Vec<&String> = self.lines.iter().rev().take_while(fits).collect();
        for line in newest.into_iter().rev() {
            summary.push('\n');
            summary.push_str(line);
        }
        summary
    }

    /// Replies still owed by the connection never come. The sentence still open has its own end.
    pub(crate) fn close(&mut self, w: &mut World<'_>) {
        self.overlap = Default::default();
        let link = self.link.take();
        let lost: Vec<u32> = std::mem::take(&mut self.pending)
            .into_iter()
            .filter(|&n| self.turn != Some(n))
            .collect();
        if let Some(id) = link {
            self.emit(Event::Cut);
            self.push(Output::Close(id));
            self.mark("live_closed", Vec::new());
            if self.now - self.keeper.opened >= STEADY_S {
                self.keeper.at_once(self.now);
            } else {
                self.keeper.back_off(self.now);
            }
        }
        (self.told_task, self.last_frame, self.backlog_s) = (None, None, 0.0);
        for n in lost {
            self.begin(w, vec![Step::DropEarly(n)]);
        }
    }

    /// The connection is opened, renewed or told that it is still wanted, all between sentences only. True when it did
    /// something.
    pub(crate) fn keep_connected(&mut self, w: &mut World<'_>) -> bool {
        if !self.on {
            return false;
        }
        let idle = self.turn.is_none() && self.pending.is_empty() && !self.model_busy();
        if self.link.is_none() {
            let wanted = self.limits.keep_open && self.turn.is_none() && self.connecting.is_none();
            if !wanted || self.now < self.keeper.retry_at {
                return false;
            }
            self.mark("live_reconnect", vec![("after_s", Field::Number(self.keeper.delay))]);
            self.connect(w);
            return true;
        }
        if !self.limits.keep_open {
            if !idle || self.now - self.last_speech < self.limits.idle_close_s {
                return false;
            }
            self.mark("live_idle_close", Vec::new());
            self.close(w);
            self.say_state("");
            return true;
        }
        if !idle {
            self.keeper.pinged = self.now; // a sentence and its reply keep it alive themselves
            return false;
        }
        let age = self.now - self.keeper.opened;
        if age >= self.profile.renew_after_s {
            self.mark("live_renew", vec![("after_s", Field::Number(age.round()))]);
            self.close(w);
            self.keeper.at_once(self.now);
            return true;
        }
        if self.now - self.keeper.pinged >= self.profile.keep_alive_s {
            self.keeper.pinged = self.now;
            self.tell_task(w);
            self.send(Send::KeepAlive);
        }
        false
    }

    // --- what it is told ------------------------------------------------------------------------------------------

    fn task_view(&self, w: &World<'_>) -> TaskView {
        let words = |text: String| {
            let text: String = w.text.scrub(&text).chars().take(TOLD_MOST).collect();
            (!text.trim().is_empty()).then_some(text)
        };
        let question = if self.answers { w.hands.question() } else { None };
        TaskView {
            running: w.hands.running(),
            // Told of a pause by the person's hands too, or it takes "continue" for something unclear.
            paused: w.hands.paused_by_user(),
            asked: self.vague.as_ref().is_some_and(|v| v.epoch == self.epoch),
            // Without its words the model still has to know that a question is open, or it takes a yes for something else.
            question: question.map(|q| words(q.words).unwrap_or_else(|| strings::QUESTION_UNSHOWN.to_owned())),
            card: w.hands.asking(),
            progress: words(w.hands.progress()),
        }
    }

    /// The task as it is now, when the provider is told of it and it changed.
    pub(crate) fn tell_task(&mut self, w: &World<'_>) {
        if !self.profile.task || self.link.is_none() {
            return;
        }
        let view = self.task_view(w);
        if self.told_task.as_ref() != Some(&view) {
            self.told_task = Some(view.clone());
            self.send(Send::Task(view));
        }
    }

    /// Has the voice say something nobody asked it, when the sound is on and nobody speaks or waits for a reply.
    pub(crate) fn say(&mut self, w: &mut World<'_>, template: &str, text: &str, language: Option<&str>) {
        let words: Vec<&str> = text.split_whitespace().collect();
        let text: String = words.join(" ").chars().take(SAID_MOST).collect();
        let free = self.turn.is_none() && self.pending.is_empty();
        let can = self.on && self.sound && self.profile.say && self.link.is_some();
        if !can || !free || text.is_empty() || self.would_pass_cap(w) {
            return;
        }
        self.last_n += 1;
        let n = self.last_n;
        // Nobody's sentence: it is owed one reply, which is played, and it can ask for nothing.
        let mut turn = Turn::new(n, self.epoch, self.now);
        (turn.spoken, turn.called, turn.handled) = (true, true, true);
        turn.link = self.link;
        self.turns.add(turn);
        self.turn = Some(n);
        self.pending.push_back(n);
        let language = language.unwrap_or(strings::THEIR_LANGUAGE);
        let said = strings::fill(template, &[("text", &text), ("language", language)]);
        self.send(Send::Say(said));
        self.wait_for_reply(n);
    }

    // --- its audio ------------------------------------------------------------------------------------------------

    pub(crate) fn cut_reply(&mut self) {
        self.overlap = Default::default();
        self.emit(Event::Cut);
        self.send(Send::Interrupt);
    }

    pub(crate) fn play(&mut self, data: &[u8]) {
        if !self.sound {
            return;
        }
        let data = &data[..data.len() & !1];
        let mut quieter = vec![0; data.len()];
        let Some(ducked) = self.overlap.playback(data, self.now, &mut quieter) else {
            return;
        };
        let played = if ducked { &quieter } else { data };
        for piece in played.chunks(PLAYED_BYTES) {
            self.emit(Event::Audio(piece.to_vec()));
        }
    }

    // --- what it costs --------------------------------------------------------------------------------------------

    /// Turns voice off when the next reply, taken as twice the last one, would pass the cap, or when what was spent
    /// cannot be read.
    pub(crate) fn would_pass_cap(&mut self, w: &mut World<'_>) -> bool {
        let cap = self.limits.cap_usd_per_hour;
        if w.ledger.snapshot().is_some_and(|(hour, last)| hour + 2.0 * last < cap) {
            return false;
        }
        self.go_off(w, &strings::capped(cap), "capped");
        true
    }

    pub(crate) fn bill(&mut self, w: &mut World<'_>, usd: f64) {
        // A cost that is no number counts as the whole cap: it never makes voice free.
        let cap = self.limits.cap_usd_per_hour;
        let usd = if usd.is_finite() && usd >= 0.0 { usd } else { cap };
        self.spent_usd += usd;
        w.ledger.add(usd);
        let hour = w.ledger.snapshot().map(|(hour, _)| hour);
        self.mark(
            "live_usage",
            vec![
                ("usd", Field::Number(usd)),
                ("hour_usd", Field::Number(hour.unwrap_or(-1.0))),
            ],
        );
        if self.on && hour.is_none_or(|hour| hour >= cap) {
            self.go_off(w, &strings::capped(cap), "capped");
        }
    }
}
