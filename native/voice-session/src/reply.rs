//! The end of a sentence: its reply came, was spoken over, or never came. A sentence said while a task ran lets it go on
//! only when what it said was handled. Anything else keeps it paused, and the person is told.

use vayun_realtime::port::{PAUSE, RESUME, START_TASK, STEER};
use vayun_speech::policy::{Heard, State};

use crate::event::Event;
use crate::hands::World;
use crate::model::Step;
use crate::output::{ConnId, Field};
use crate::session::{Flow, Session};
use crate::speech::Source;
use crate::strings::{self, by_script};
use crate::turn::Turn;
use crate::words;

/// The most a reply may take, however long it goes on.
const REPLY_CAP_S: f64 = 30.0;
/// A sound shorter than this that never left this computer was no word.
const NOISE_UNDER_S: f64 = 1.0;
/// Sentences a later connection is told of.
const SUMMARY_LINES: usize = 8;

/// The wait for a sentence's reply. It counts from the model's word that it has the sentence, and while a reply is being
/// said from the last of that.
pub(crate) struct Waiting {
    pub n: u32,
    start: f64,
    until: f64,
}

impl Session {
    pub(crate) fn wait_for_reply(&mut self, n: u32) {
        self.waiting = Some(Waiting {
            n,
            start: self.now,
            until: self.now + self.limits.reply_timeout_s.max(REPLY_CAP_S),
        });
    }

    /// No reply came, or there is no connection for one: the sentence ends, and holds a running task. True when it did.
    pub(crate) fn reply_over(&mut self, w: &mut World<'_>) -> bool {
        let Some(waiting) = &self.waiting else {
            return false;
        };
        let (n, start, cap) = (waiting.n, waiting.start, waiting.until);
        if self.link.is_some() {
            let now = self.now;
            let turn = self.turns.at(n);
            let start = start.max(turn.speaking);
            let mut from = turn.committed;
            if from.is_none() {
                if self.backlog_s > 0.0 {
                    turn.progress = now; // still on its way
                }
                from = Some(turn.progress);
                if self.profile.reports_committed {
                    self.watch_send(n, self.backlog_s.max(now - start));
                }
            }
            let until = start.max(from.unwrap_or(start)) + self.limits.reply_timeout_s;
            if now < until.min(cap) {
                return false;
            }
        } else if self.parked_for_model() {
            return false; // what it asked for before the connection went may still be done
        }
        self.waiting = None;
        let waits = self.pending.contains(&n);
        if self.turn != Some(n) && !(self.turn.is_none() && waits) {
            return true;
        }
        let mut fields = vec![("turn", Field::Count(n.into()))];
        fields.extend(self.turns.get(n).lengths());
        self.mark("live_no_reply", fields);
        let turn = self.turns.at(n);
        turn.keep_hold = true; // a failure, not a decision: it never sets the hands going again
        turn.question = String::new(); // half a transcript cannot answer the open card
        if waits {
            // Every later reply would be taken as the one before it. The next sentence opens a new connection.
            self.close(w);
            self.say_state("");
        }
        let turn = self.turns.get(n);
        if turn.task_epoch == self.epoch && w.hands.running() && turn.done.is_empty() {
            // In a pause by the person's hands a short sentence is no loss.
            if !w.hands.paused_by_hands() || self.is_lost(w, n) {
                self.block_continue(n);
            }
        }
        if self.turn.is_none() && !w.hands.running() {
            // A command kept on this computer came after it, so no end of its own says that it is lost.
            self.tell_silence(n);
        }
        self.end_turn(w, strings::UNDELIVERED_EN, None);
        true
    }

    /// Never silence for words the person said: a request that got no reply is said to be lost, once.
    fn tell_silence(&mut self, n: u32) {
        let turn = self.turns.at(n);
        let words = !turn.heard.is_empty() || !words::blank(&turn.local_words);
        if words && turn.intents.is_empty() && !turn.loss_told {
            turn.loss_told = true;
            self.alert(strings::SAY_AGAIN);
        }
    }

    /// The sentence in progress ended. `from`: the connection whose reply ended it.
    pub(crate) fn end_turn(&mut self, w: &mut World<'_>, note: &'static str, from: Option<ConnId>) {
        let Some(n) = self.turn.filter(|&n| self.turns.get(n).spoken) else {
            return;
        };
        self.turn = None;
        let turn = self.turns.at(n);
        turn.forget_sound();
        match self.pending.back() {
            // This local sentence has no wait of its own. The reply before it still needs one.
            Some(&last) if turn.local => {
                if self.waiting.is_none() {
                    self.wait_for_reply(last);
                }
            }
            _ => self.waiting = None,
        }
        let steps = vec![Step::EndTurn { n, note }];
        match from {
            Some(id) => self.begin_model(w, id, steps),
            None => self.begin(w, steps),
        }
    }

    /// The words decide once the reply is over, and the rest of a request still on its way goes with it, whatever the
    /// model made of it alone.
    pub(crate) fn end_decided(&mut self, w: &mut World<'_>, n: u32, note: &'static str, flow: &mut Flow) {
        flow.steps.push(Step::EndRest { n, note });
        flow.steps.push(Step::DropEarly(n));
        flow.steps.push(Step::EndHeard { n });
        let heard = self.turns.get(n).heard();
        if self.for_now(n, &heard) {
            if self.confirms(n, &heard) {
                flow.steps.push(Step::Confirm { n, heard });
                return;
            }
            self.hold_by_words(w, n, &heard, Source::Transcript);
        }
        let turn = self.turns.get(n);
        let unplaced = match &turn.intent {
            Some(intent) => ["unclear", "chat"].contains(&intent.kind),
            None => turn.intents.is_empty(),
        };
        let may_join = turn.done.is_empty() && !heard.is_empty() && !turn.intents.contains(&PAUSE);
        if may_join && unplaced && !words::hold(&heard) {
            if let Some(target) = self.join_target(w, n) {
                flow.steps.push(Step::Join { n, target, heard });
            }
        }
    }

    pub(crate) fn end_heard(&mut self, w: &mut World<'_>, n: u32) {
        let turn = self.turns.get(n);
        let heard = turn.heard();
        let current = turn.task_epoch == self.epoch;
        let nothing_came = turn.intent.is_none()
            && turn.intents.is_empty()
            && !turn.called
            && turn.reply_bytes == 0
            && !turn.handled
            && !turn.joined;
        let more_here = more_heard_here(turn, &heard);
        if !heard.is_empty() && nothing_came && current && !w.hands.running() {
            // The model made no call and said nothing aloud: never silence for words the person said.
            let note = by_script(&heard, strings::SAY_AGAIN_ZH, strings::SAY_AGAIN);
            self.mark("live_no_call", vec![("turn", Field::Count(n.into()))]);
            self.tell_intent(START_TASK, String::new(), heard, false, note);
            self.alert(note);
        }
        if current && w.hands.running() && more_here {
            // The cloud lost words that this computer heard. They may be a change.
            self.block_continue(n);
        }
    }

    pub(crate) fn end_rest(&mut self, w: &mut World<'_>, n: u32, hold_note: &'static str) {
        let current = self.turns.get(n).task_epoch == self.epoch;
        if current && !self.turns.get(n).heard.is_empty() {
            let heard = self.turns.get(n).heard();
            self.lines.push_back(heard);
            if self.lines.len() > SUMMARY_LINES {
                self.lines.pop_front();
            }
        }
        self.drop_questions_before(n);
        // The hold of a newer sentence is that one's to let go: it may have begun while this one's change was on its way.
        let free = self.turn.is_none_or(|newer| !self.turns.get(newer).held);
        let turn = self.turns.get(n);
        if !current {
            // Said during a task that has ended: it holds nothing now.
            if free {
                w.hands.release_soft_hold();
            }
        } else if let Some(lost) = self.lost_while_paused(w, n) {
            // Speech in a pause has no hold of its own.
            self.remember_lost(lost);
        } else if turn.held && !turn.said_stop() {
            if turn.keep_hold && turn.done.is_empty() && w.hands.pause() {
                let asked = turn.asked;
                let heard = turn.heard();
                self.mark("live_kept_held", vec![("turn", Field::Count(n.into()))]);
                let note = if asked { strings::CLARIFY_HELD } else { hold_note };
                self.tell_intent(PAUSE, String::new(), heard, true, note);
            } else if (!self.handled(n) || self.owed_pause.is_some()) && w.hands.pause() {
                let owed = self.owed_pause.filter(|_| self.handled(n));
                self.undelivered(owed.unwrap_or(n), n);
            } else if free {
                w.hands.release_soft_hold();
            }
        }
        self.owed_pause = None; // paid above, or another pause or the task's end took its place
        if self.stopped(n) {
            self.stop_said = self.stop_said.max(n);
            if !w.hands.running() {
                self.drop_waiting(w, PAUSE); // it may have been "stop": nothing that waits starts after it
            }
        }
        self.after_sentence(w, n);
        let mut fields = vec![("turn", Field::Count(n.into()))];
        fields.extend(self.turns.get(n).lengths());
        self.mark("live_turn_done", fields);
    }

    /// A sentence spoken over never reaches its own end. What it did not deliver is remembered at once in a pause, and
    /// otherwise pauses the task when the one said over it ends, whatever that one says.
    pub(crate) fn keep_spoken_over(&mut self, w: &World<'_>, n: u32) {
        let turn = self.turns.get(n);
        if turn.task_epoch != self.epoch || self.handled(n) {
            return;
        }
        if !w.hands.paused_by_user() {
            if turn.held {
                self.owed_pause = Some(n);
            }
        } else if self.is_lost(w, n) {
            self.remember_lost(n);
        }
    }

    /// A noise taken back is where a sentence spoken over ends, so what it is owed is paid here. Whether the task is
    /// paused now.
    pub(crate) fn pay_owed(&mut self, w: &mut World<'_>, owed: u32, ended: u32) -> bool {
        if w.hands.paused_by_user() {
            self.keep_spoken_over(w, owed);
            return true;
        }
        let paused = self.turns.get(owed).task_epoch == self.epoch && w.hands.pause();
        if paused {
            self.undelivered(owed, ended);
        }
        paused
    }

    /// Whether a sentence of this task still waits to be decided: "continue" alone does not go on then.
    pub(crate) fn undecided(&self, last: Option<u32>) -> bool {
        self.pending
            .iter()
            .chain(&self.after_open)
            .copied()
            .chain(last)
            .any(|n| self.turns.get(n).task_epoch == self.epoch && !self.handled(n))
    }

    /// "Continue" alone does not go on until what this sentence said is said again and taken, or Resume is pressed. The
    /// app's own echo and speech too faint to count block nothing.
    pub(crate) fn block_continue(&mut self, n: u32) {
        if !(self.turns.get(n).faint || self.echo(n)) {
            self.retry_after = self.retry_after.max(n);
        }
    }

    /// The sentence that reached nobody, once this one ended in a pause that voice can undo: this one, or one it was
    /// said over.
    fn lost_while_paused(&self, w: &World<'_>, n: u32) -> Option<u32> {
        if !w.hands.paused_by_user() {
            return None;
        }
        // With a hold of its own this sentence may be what paused the task.
        let settled_here = self.turns.get(n).held && w.hands.paused();
        if !settled_here && self.is_lost(w, n) {
            return Some(n);
        }
        self.owed_pause
    }

    /// It asked for something that was not taken, or the model made no call for it. The app's own echo loses nothing, and
    /// a refused "continue" may be said again. In a pause by the person's hands faint speech or a few words with no call
    /// are no loss.
    fn is_lost(&self, w: &World<'_>, n: u32) -> bool {
        let turn = self.turns.get(n);
        if turn.asked || self.echo(n) {
            return false;
        }
        if !turn.intents.is_empty() {
            return turn.intents.iter().any(|i| Self::takes_text(i) && !turn.did(i));
        }
        let heard = turn.heard();
        let said = if heard.is_empty() { &turn.local_words } else { &heard };
        let slight = turn.faint || (1..=words::HOLD_MAX_SYLLABLES).contains(&words::syllables(said));
        !self.handled(n) && !(slight && w.hands.paused_by_hands())
    }

    /// The task is paused already: the bar says what was lost, once.
    fn remember_lost(&mut self, n: u32) {
        self.block_continue(n);
        if !self.turns.get(n).loss_told {
            self.tell_lost(n, n);
        }
    }

    /// The task was paused because this sentence delivered nothing: the panel and the bar say so, with its words. A task
    /// that began with this sentence ends with it.
    pub(crate) fn undelivered(&mut self, said: u32, ended: u32) {
        let turn = self.turns.get(said);
        if turn.early {
            return self.alert(strings::SAY_AGAIN);
        }
        let question = turn.intent.as_ref().is_some_and(|i| i.kind == "question");
        if turn.intents.contains(&STEER) || !question {
            self.block_continue(said);
        }
        let note = self.tell_lost(said, ended);
        let heard = self.turns.get(said).heard();
        self.tell_intent(PAUSE, String::new(), heard, true, note);
    }

    fn tell_lost(&mut self, said: u32, ended: u32) -> &'static str {
        let turn = self.turns.at(said);
        turn.loss_told = true;
        let heard = turn.heard();
        let words = if heard.is_empty() { &turn.local_words } else { &heard };
        let (zh, en) = if turn.faint {
            (strings::QUIET_PAUSED_ZH, strings::QUIET_PAUSED_EN)
        } else {
            (strings::UNDELIVERED_ZH, strings::UNDELIVERED_EN)
        };
        let note = if words.is_empty() { zh } else { by_script(words, zh, en) };
        let fields = vec![("turn", Field::Count(ended.into())), ("undelivered", Field::Flag(true))];
        self.mark("live_kept_held", fields);
        self.emit(Event::Alert(if heard.is_empty() {
            note.to_owned()
        } else {
            format!("{note}: \u{201c}{heard}\u{201d}")
        }));
        note
    }

    /// The one release rule: every intent of the sentence was done, or it was a backchannel, or a short noise with no
    /// words. With no words it lets go only on positive evidence that there was no speech: no transcript yet may be a
    /// lost command.
    pub(crate) fn handled(&self, n: u32) -> bool {
        let turn = self.turns.get(n);
        if turn.handled {
            return true;
        }
        if !turn.intents.is_empty() {
            return turn.intents.iter().all(|i| turn.did(i));
        }
        if !turn.heard.is_empty() {
            return false;
        }
        let heard = Heard {
            no_speech: turn.no_speech,
            unsent_noise: turn.local && turn.ended - turn.began < NOISE_UNDER_S,
            ..Heard::default()
        };
        let running = State {
            running: true,
            ..State::default()
        };
        words::decide(heard, running).0 == "release"
    }

    /// Whether a later sentence said, or may have said, pause or stop: one that ended, or one not yet answered.
    pub(crate) fn stop_after(&self, n: u32) -> bool {
        self.stop_said > n
            || self
                .pending
                .iter()
                .chain(&self.after_open)
                .copied()
                .chain(self.turn)
                .any(|later| later > n && self.stopped(later))
    }

    /// This sentence said, or may have said, pause or stop.
    fn stopped(&self, n: u32) -> bool {
        let turn = self.turns.get(n);
        turn.keep_hold || turn.withheld || turn.said_stop() || (!turn.heard.is_empty() && words::hold(&turn.heard()))
    }
}

/// This computer heard clearly more than the cloud did: its transcript or, with none, the quote that a resume rests on.
/// The quote may leave out a polite word or two.
fn more_heard_here(turn: &Turn, heard: &str) -> bool {
    let quote = turn
        .intent
        .as_ref()
        .filter(|i| i.kind == RESUME)
        .map_or("", |i| i.evidence.as_str());
    let remote = if heard.is_empty() { quote } else { heard };
    if remote.is_empty() {
        return false;
    }
    let (local, remote) = (words::syllables(&turn.local_words), words::syllables(remote));
    // Lengths that cannot be told do not show that all of it was heard.
    local.min(remote) < 0 || local >= remote + if heard.is_empty() { 3 } else { 2 }
}
