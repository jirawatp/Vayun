//! Requests on their way: sent to start, waiting behind a task, and a task begun on a sentence's first words.

use vayun_realtime::port::{START_TASK, STOP};

use crate::event::Event;
use crate::hands::World;
use crate::model::Step;
use crate::output::{size, Field};
use crate::session::{Deferred, Flow, HoldStart, Sent, Session, StartHold, StartedBy, Wait, START_WAIT_S};
use crate::strings;
use crate::turn::NO_EPOCH;
use crate::words;

impl Session {
    /// A request was sent to start less than [`START_WAIT_S`] ago, and no task began since.
    pub(crate) fn sent_recently(&self) -> bool {
        self.sent.as_ref().is_some_and(|sent| self.now - sent.at < START_WAIT_S)
    }

    /// A request is on its way and its task has not begun: another one waits behind it.
    pub(crate) fn starting(&self, w: &World<'_>) -> bool {
        self.sent_recently() && !w.hands.running()
    }

    /// A new task in the person's words goes to the app, and counts as starting until it begins. `by`: the sentence it was
    /// said in, and the person's own words, for a rest said right after.
    pub(crate) fn request(
        &mut self,
        w: &World<'_>,
        words: String,
        heard: String,
        submit: bool,
        by: Option<(u32, String)>,
        early: bool,
    ) {
        if submit && !w.hands.may_start() {
            // It waited, and nothing may start by itself any more.
            self.alert(strings::TYPE_IT);
            return self.tell_intent(START_TASK, words, heard, false, strings::TYPE_IT);
        }
        self.emit(Event::Request {
            text: words.clone(),
            heard,
            submit,
            early,
        });
        if !submit {
            return;
        }
        self.started_by = by.map(|(n, said)| StartedBy {
            n,
            ended: self.turns.get(n).ended,
            words: said,
            epoch: self.epoch,
        });
        self.sent = Some(Sent { at: self.now });
        if self
            .hold_start
            .as_ref()
            .is_some_and(|hold| hold.words.trim() == words.trim())
        {
            self.hold_start = None; // asked for again after the stop: it is wanted now
        }
        self.sent_words = words;
    }

    pub(crate) fn say_queue(&mut self) {
        let event = Event::Queue {
            text: self.queued.first().cloned().unwrap_or_default(),
            count: self.queued.len(),
        };
        self.emit(event);
    }

    pub(crate) fn drop_queue(&mut self) {
        if !self.queued.is_empty() {
            self.queued.clear();
            self.say_queue();
        }
    }

    /// Everything that waits is given up, each with a word on why.
    fn refuse_queue(&mut self, note: &'static str) {
        for text in std::mem::take(&mut self.queued) {
            self.tell_intent(START_TASK, text.clone(), text, false, note);
        }
        self.say_queue();
    }

    fn start_next(&mut self, w: &World<'_>) {
        let text = self.queued.remove(0);
        self.mark("live_queue_started", vec![("left", size(self.queued.len()))]);
        self.request(w, text.clone(), text, true, None, false);
        self.say_queue();
    }

    /// What was said while the task ran starts now if it ended by itself with its answer. After a stop or a failure it
    /// goes, and the person is told.
    pub(crate) fn after_task(&mut self, w: &World<'_>, finished: bool) {
        if self.queued.is_empty() {
            return;
        }
        if finished && self.on {
            self.start_next(w);
        } else {
            self.refuse_queue(strings::NOT_STARTED);
        }
    }

    /// Nothing runs or starts, yet a request waits behind one that never began: it starts now, in the order said.
    pub(crate) fn start_queue_head(&mut self, w: &World<'_>) {
        let stuck = !self.queued.is_empty() && self.behind_start && self.deferred.is_empty();
        if stuck && self.on && !w.hands.running() && !self.starting(w) {
            self.start_next(w);
        }
    }

    /// A pause or stop said while no task runs: what waits goes, and a request already sent begins held, or ends as it
    /// begins.
    pub(crate) fn drop_waiting(&mut self, w: &World<'_>, kind: &str) {
        let stop = kind == STOP;
        if self.starting(w) {
            self.hold_start = Some(HoldStart {
                words: self.sent_words.clone(),
                at: self.now,
                kind: if stop { StartHold::Stop } else { StartHold::Pause },
            });
        } else if let Some(hold) = self.hold_start.as_mut().filter(|_| stop) {
            hold.kind = StartHold::Stop;
        }
        (self.sent, self.rest_on_start) = (None, None);
        if !self.queued.is_empty() {
            self.refuse_queue(strings::STOPPED_AFTER);
        }
    }

    /// Requests that waited for a later sentence, once one ended: decided in the order said.
    pub(crate) fn after_sentence(&mut self, w: &World<'_>, n: u32) {
        let (ready, kept): (Vec<Deferred>, _) = std::mem::take(&mut self.deferred).into_iter().partition(|d| d.n < n);
        self.deferred = kept;
        let mut ahead = 0; // said before anything queued behind it
        for waited in ready {
            if self.stop_said > waited.n || waited.epoch != self.epoch {
                let note = if self.stop_said > waited.n {
                    strings::STOPPED_AFTER
                } else {
                    strings::LOST_EN
                };
                self.tell_intent(START_TASK, waited.words, waited.heard, false, note);
            } else if w.hands.running() || self.starting(w) {
                self.queued.insert(ahead, waited.words);
                self.behind_start = true;
                ahead += 1;
                self.say_queue();
            } else {
                self.request(w, waited.words, waited.heard, true, None, false);
            }
        }
        self.start_queue_head(w);
    }

    // --- a task begun on a sentence's first words -----------------------------------------------------------------

    /// Only when nothing the person said before is open: an earlier sentence's request goes first.
    fn may_start_early(&self, w: &World<'_>, n: u32) -> bool {
        let given_up = self
            .hold_start
            .as_ref()
            .is_some_and(|hold| self.now - hold.at < START_WAIT_S);
        let unchecked = self.unchecked.as_ref().is_some_and(|asked| asked.epoch == self.epoch);
        let waits = !self.queued.is_empty() || !self.deferred.is_empty() || !self.after_open.is_empty() || unchecked;
        let said_before = self.pending.iter().any(|&t| t != n);
        let busy = w.hands.running() || self.starting(w) || given_up;
        let can = self.limits.early_start && w.hands.listens() && w.hands.may_start();
        can && !busy && !waits && !said_before
    }

    /// Starts the task on a sentence's first words, then hands it each word more. The model decides at the end whether it
    /// was a request at all.
    pub(crate) fn early(&mut self, w: &mut World<'_>, n: u32, said: &str) {
        let turn = self.turns.get(n);
        if turn.faint {
            return; // too quiet to be meant for the computer
        }
        if turn.early {
            if turn.task_epoch == self.epoch && w.hands.running() {
                w.hands.hear(said);
            }
        } else if self.may_start_early(w, n) && words::enough_to_start(said) && !self.echoes(n, said) {
            self.turns.at(n).early = true;
            self.early_turn = Some(n);
            let length = size(said.chars().count());
            self.mark(
                "live_early_start",
                vec![("turn", Field::Count(n.into())), ("words_len", length)],
            );
            self.request(w, said.to_owned(), said.to_owned(), true, None, true);
        }
    }

    /// It was no request after all, or its reply is lost, and nobody would tell the task that the sentence is over.
    pub(crate) fn drop_begun(&mut self, w: &mut World<'_>, n: u32, flow: &mut Flow) -> Option<Wait> {
        let epoch = self.turns.get(n).task_epoch;
        if epoch != self.epoch && epoch != NO_EPOCH {
            return None;
        }
        self.turns.at(n).early = false;
        self.mark("live_early_dropped", vec![("turn", Field::Count(n.into()))]);
        if w.hands.running() && epoch == self.epoch {
            w.hands.withdraw();
            flow.steps.push(Step::DropOver { n, epoch });
            return Some(Wait::Over(epoch));
        }
        self.dropped(n);
        None
    }

    pub(crate) fn dropped(&mut self, n: u32) {
        if self.on && self.turns.get(n).heard.is_empty() {
            self.alert(strings::SAY_AGAIN);
        }
    }

    /// A task began on the sentence's first words, or ended with it. The sentence and what was said after it count for the
    /// tasks from now on. An older one stays where it was: its reply is not about this task.
    pub(crate) fn keep_said(&mut self, n: u32, before: i64) {
        let epoch = self.epoch;
        let said: Vec<u32> = [Some(n), self.turn]
            .into_iter()
            .flatten()
            .chain(self.pending.iter().copied())
            .collect();
        for m in said {
            let turn = self.turns.at(m);
            if m >= n && turn.task_epoch == before {
                turn.task_epoch = epoch;
            }
        }
        if let Some(vague) = self.vague.as_mut().filter(|vague| vague.epoch == before) {
            vague.epoch = epoch; // the sentence may be the answer to "which one?"
        }
    }
}
