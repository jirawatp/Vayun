//! What the model sends, and the steps that follow from it one after another.

use vayun_realtime::port::{Call, LiveEvent, Progress, INTENT};

use crate::call::{Acting, Asked};
use crate::hands::World;
use crate::join::Target;
use crate::output::{size, ConnId, Field};
use crate::session::{Flow, Session, Wait};
use crate::speech::Source;
use crate::strings;
use crate::turn::Intent;

/// A reply whose cost never came counts as this much.
const UNREPORTED_REPLY_USD: f64 = 0.05;
/// Replies whose words are kept, to tell the app's own echo.
const APP_SAID_KEPT: usize = 2;
/// Bytes of one reply's words kept. More than 30 s of speech holds.
const MAX_SAID: usize = 16 * 1024;

/// What an instruction or a request came to.
pub(crate) struct Done {
    pub done: bool,
    pub note: String,
    pub submit: bool,
}

/// What follows once a wait is over, or at once. A step may put others before the ones that wait.
pub(crate) enum Step {
    /// A call for the oldest sentence that waits for its reply.
    Call(Asked),
    CallGo(Asked),
    CallChecked(Box<Acting>),
    CallJoined(Box<Acting>),
    /// The result, or None when it is the one just waited for.
    CallDone(Box<Acting>, Option<Done>),
    EarGo(Box<Acting>),
    Exited(Box<Acting>),
    Answered {
        act: Box<Acting>,
        allow: bool,
    },
    /// The person's yes to a number that was read back.
    Confirm {
        n: u32,
        heard: String,
    },
    Confirmed {
        n: u32,
        heard: String,
        name: &'static str,
        words: String,
        done: Option<Done>,
    },
    /// The whole of a request goes to the task that its first half began.
    SteerRest {
        words: String,
        then: Option<Target>,
    },
    RestTold {
        words: String,
        then: Option<Target>,
        done: Option<Done>,
    },
    /// The rest of a request goes with it.
    Join {
        n: u32,
        target: Target,
        heard: String,
    },
    /// The end of a sentence's reply.
    EndTurn {
        n: u32,
        note: &'static str,
    },
    EndHeard {
        n: u32,
    },
    EndRest {
        n: u32,
        note: &'static str,
    },
    /// Ends the task that a sentence's first words began, unless it has the whole sentence.
    DropEarly(u32),
    DropBegun(u32),
    DropOver {
        n: u32,
        epoch: i64,
    },
    /// The sentence was spoken over, and its reply is over.
    SpokenOver(u32),
}

impl Session {
    pub(crate) fn step(&mut self, w: &mut World<'_>, step: Step, flow: &mut Flow) -> Option<Wait> {
        match step {
            Step::Call(asked) => {
                let front = self.pending.front().copied().filter(|_| self.on);
                flow.steps.push(Step::CallGo(asked));
                front.and_then(|n| self.until_begun(w, n))
            }
            Step::CallGo(asked) => self.call_go(w, asked, flow),
            Step::CallChecked(act) => self.call_checked(w, act, flow),
            Step::CallJoined(act) => {
                self.call_joined(&act);
                None
            }
            Step::CallDone(act, done) => {
                let done = done.unwrap_or_else(|| Done::steered(flow.taken));
                self.call_done(w, *act, done);
                None
            }
            Step::EarGo(act) => self.ear_go(w, act, flow),
            Step::Exited(act) => {
                self.exited(&act);
                None
            }
            Step::Answered { act, allow } => {
                self.answered_question(&act, allow, flow.taken);
                None
            }
            Step::Confirm { n, heard } => self.confirm(w, n, heard, flow),
            Step::Confirmed {
                n,
                heard,
                name,
                words,
                done,
            } => {
                let done = done.unwrap_or_else(|| Done::steered(flow.taken));
                self.confirmed(w, n, heard, name, words, done);
                None
            }
            Step::SteerRest { words, then } => {
                let (done, wait) = self.apply(w, vayun_realtime::port::STEER, &words, &words);
                flow.steps.push(Step::RestTold { words, then, done });
                wait
            }
            Step::RestTold { words, then, done } => {
                let done = done.unwrap_or_else(|| Done::steered(flow.taken));
                self.rest_told(w, words, then, done);
                None
            }
            Step::Join { n, target, heard } => self.join(w, n, target, &heard, flow),
            Step::EndTurn { n, note } => {
                self.end_decided(w, n, note, flow);
                None
            }
            Step::EndHeard { n } => {
                self.end_heard(w, n);
                None
            }
            Step::EndRest { n, note } => {
                self.end_rest(w, n, note);
                None
            }
            Step::DropEarly(n) => {
                let turn = self.turns.get(n);
                if !turn.early || turn.settled() {
                    return None;
                }
                flow.steps.push(Step::DropBegun(n));
                self.until_begun(w, n)
            }
            Step::DropBegun(n) => self.drop_begun(w, n, flow),
            Step::DropOver { n, epoch } => {
                self.keep_said(n, epoch);
                self.dropped(n);
                None
            }
            Step::SpokenOver(n) => {
                self.keep_spoken_over(w, n);
                None
            }
        }
    }

    pub(crate) fn model_event(&mut self, w: &mut World<'_>, id: ConnId, event: LiveEvent) {
        if self.link != Some(id) {
            // A connection that is closed or replaced: nothing it says counts, and what it costs does.
            match event {
                LiveEvent::Usage(usage) => self.bill(w, usage.usd),
                LiveEvent::Call(call) => self.drop_call(Asked::name_of(&call), "from_a_closed_connection"),
                _ => {}
            }
            return;
        }
        match event {
            LiveEvent::Audio(data) => self.reply_audio(&data),
            LiveEvent::Said(text) => self.reply_said(&text),
            LiveEvent::Heard { text, one_hearing } => self.heard(w, id, &text, one_hearing),
            LiveEvent::Progress(progress) => self.progress(progress),
            LiveEvent::Call(call) => {
                let asked = self.asked(id, &call);
                self.begin_model(w, id, vec![Step::Call(asked)]);
            }
            LiveEvent::TurnDone => self.reply_ended(w, id),
            LiveEvent::Usage(usage) => {
                // Late words' cost alone: the reply's is still owed.
                self.reported |= !usage.transcription;
                self.bill(w, usage.usd);
            }
            LiveEvent::GoingAway => self.gone(w, "live_going_away"),
            LiveEvent::Closed(_) => self.gone(w, "live_closed_there"),
        }
    }

    fn gone(&mut self, w: &mut World<'_>, why: &'static str) {
        self.mark(why, Vec::new());
        self.close(w);
        self.say_state("");
    }

    /// The call, with what it says of the sentence kept on the sentence.
    fn asked(&mut self, id: ConnId, call: &Call) -> Asked {
        let front = self.pending.front().copied().filter(|_| self.on);
        let turn = front.map(|n| self.turns.at(n));
        let draft = turn.and_then(|turn| {
            if call.name == INTENT && turn.intent.is_none() {
                turn.intent = Some(Intent::read(&call.args));
            }
            turn.draft.take(call)
        });
        if let Some(n) = front {
            let cut_off = call.name == INTENT && self.turns.get(n).intent.as_ref().is_some_and(|i| !i.complete);
            if cut_off {
                self.incomplete.retain(|&old| old + 2 >= n);
                self.incomplete.insert(n);
            }
        }
        Asked::read(id, call, draft)
    }

    fn reply_audio(&mut self, data: &[u8]) {
        let Some(&n) = self.pending.front() else {
            return;
        };
        let now = self.now;
        let turn = self.turns.at(n);
        turn.reply_bytes += data.len();
        turn.speaking = now;
        let current = turn.task_epoch == self.epoch;
        if self.on && current && (self.turn == Some(n) || i64::from(n) == self.overlap.reply) {
            self.play(data);
        }
    }

    fn reply_said(&mut self, text: &str) {
        let key = self.pending.front().copied();
        if let Some(n) = key {
            self.turns.at(n).said_chars += text.chars().count();
        }
        let at = self.app_said.iter().position(|(n, _)| *n == key);
        let mut said = at.map_or_else(String::new, |i| self.app_said.remove(i).1);
        if said.len() + text.len() <= MAX_SAID {
            said.push_str(text);
        }
        self.app_said.push((key, said));
        if self.app_said.len() > APP_SAID_KEPT {
            self.app_said.remove(0);
        }
    }

    /// The model transcribes sentences that were committed only, so this is the oldest unanswered one's, also when the
    /// person has begun another.
    fn heard(&mut self, w: &mut World<'_>, id: ConnId, text: &str, one_hearing: bool) {
        let Some(&n) = self.pending.front() else {
            return;
        };
        let turn = self.turns.at(n);
        if !w.hands.may_start() {
            turn.draft.hear(text, one_hearing, w.text);
        }
        if text.trim().is_empty() {
            return;
        }
        turn.hear(text.trim(), one_hearing);
        let heard = turn.heard();
        if self.turn != Some(n) || !turn.spoken || !self.for_now(n, &heard) {
            return;
        }
        if self.confirms(n, &heard) {
            self.begin_model(w, id, vec![Step::Confirm { n, heard }]);
        } else {
            self.hold_by_words(w, n, &heard, Source::Transcript);
        }
    }

    fn progress(&mut self, progress: Progress) {
        let now = self.now;
        match progress {
            Progress::Committed => {
                let waits = |n: &&u32| self.turns.get(**n).committed.is_none();
                if let Some(&n) = self.pending.iter().find(waits) {
                    let turn = self.turns.at(n);
                    turn.committed = Some(now);
                    let fields = vec![("turn", Field::Count(n.into())), ("slow", Field::Flag(turn.slow))];
                    self.mark("live_committed", fields);
                }
            }
            // The positive word that there was no speech in it: with no words it lets a task go on.
            Progress::NoSpeech => {
                if let Some(&n) = self.pending.front() {
                    self.turns.at(n).no_speech = true;
                }
            }
            Progress::Hearing => {
                if let Some(n) = self.turn {
                    self.turns.at(n).progress = now;
                }
            }
        }
    }

    fn reply_ended(&mut self, w: &mut World<'_>, id: ConnId) {
        if !std::mem::take(&mut self.reported) {
            self.mark("live_usage_unreported", Vec::new());
            self.bill(w, UNREPORTED_REPLY_USD);
        }
        if !self.on {
            return;
        }
        let Some(n) = self.pending.pop_front() else {
            return; // no sentence is owed a reply: this ends nothing
        };
        if self.turn != Some(n) {
            let mut fields = vec![("turn", Field::Count(n.into()))];
            fields.extend(self.turns.get(n).lengths());
            self.mark("live_reply_spoken_over", fields);
            return self.begin_model(w, id, vec![Step::SpokenOver(n), Step::DropEarly(n)]);
        }
        if self.profile.respond && std::mem::take(&mut self.turns.at(n).asking) {
            // The question is said in the next reply: the sentence is owed that one too.
            self.pending.push_front(n);
            return self.wait_for_reply(n);
        }
        self.end_turn(w, strings::HELD_NOT_CAUGHT, Some(id));
    }

    /// Waits a moment for the task that the sentence's first words asked for.
    fn until_begun(&self, w: &World<'_>, n: u32) -> Option<Wait> {
        (self.turns.get(n).early && self.starting(w)).then_some(Wait::Begun(n))
    }

    pub(crate) fn drop_call(&mut self, name: &'static str, why: &'static str) {
        let fields = vec![("intent", Field::Code(name)), ("why", Field::Code(why))];
        self.mark("live_intent_dropped", fields);
    }

    pub(crate) fn mark_intent(
        &mut self,
        n: u32,
        intent: &'static str,
        done: bool,
        heard: &str,
        more: Vec<(&'static str, Field)>,
    ) {
        let mut fields = vec![
            ("turn", Field::Count(n.into())),
            ("intent", Field::Code(intent)),
            ("done", Field::Flag(done)),
            ("heard_len", size(heard.chars().count())),
        ];
        fields.extend(more);
        self.mark("live_intent", fields);
    }
}

impl Done {
    pub fn new(done: bool, note: impl Into<String>, submit: bool) -> Self {
        Self {
            done,
            note: note.into(),
            submit,
        }
    }

    pub fn steered(taken: bool) -> Self {
        let note = if taken { "" } else { strings::STEER_NOT_TAKEN };
        Self::new(taken, note, taken)
    }
}
