//! Sentences that belong together: a request a breath split in two, a change that follows an ended task, and the answer
//! to "which one?".

use vayun_realtime::port::STEER;
use vayun_speech::policy::has_cjk;

use crate::call::Acting;
use crate::hands::World;
use crate::model::{Done, Step};
use crate::output::Field;
use crate::session::{Flow, Session, Wait};
use crate::speech::JOIN_GAP_S;
use crate::strings::{self, FOLLOWS_EN, FOLLOWS_ZH};
use crate::turn::Turn;
use crate::words;

/// Characters of the ended task's words that go with a change to it.
const BEFORE_MOST: usize = 200;

fn end_mark(c: char) -> bool {
    "。.!！?？，,;；".contains(c)
}

/// Two of the person's sentences as one instruction, in their words.
pub fn joined(first: &str, then: &str) -> String {
    let first = first.trim().trim_end_matches(end_mark);
    let between = if has_cjk(first) || has_cjk(then) { "，" } else { ", " };
    format!("{first}{between}{}", then.trim())
}

/// One sentence that a breath split in two, as if said in one go.
pub fn whole(first: &str, rest: &str) -> String {
    let (first, rest) = (first.trim(), rest.trim());
    let between = if has_cjk(first) || has_cjk(rest) { "" } else { " " };
    format!("{first}{between}{rest}")
}

/// A sentence said while a task ran, once it has ended, as a new task: only the last task's words go with it.
pub fn follows(before: &str, now: &str) -> String {
    let mut before = before;
    for [start, end] in [FOLLOWS_ZH, FOLLOWS_EN] {
        if before.starts_with(start) {
            before = before.split_once(end).map_or(before, |(_, after)| after);
        }
    }
    let before = before.trim().trim_end_matches(end_mark);
    if before.is_empty() {
        return now.to_owned();
    }
    let [start, end] = if has_cjk(now) { FOLLOWS_ZH } else { FOLLOWS_EN };
    let before: String = before.chars().take(BEFORE_MOST).collect();
    format!("{start}{before}{end}{}", now.trim())
}

/// What a request the sentence is the rest of is doing now.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Doing {
    /// It waits for this sentence.
    Deferred,
    /// Sent to the app, not begun.
    Starting,
    /// It is the task now.
    Running,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Target {
    n: u32,
    to: u32,
    doing: Doing,
}

impl Session {
    /// The request before it just began, and this is the rest of that sentence.
    pub(crate) fn rest_of_started(&self, w: &World<'_>, turn: &Turn) -> bool {
        self.started_by.as_ref().is_some_and(|by| {
            by.n + 1 == turn.n && turn.began - by.ended <= JOIN_GAP_S && self.started_runs(w, by.epoch)
        })
    }

    fn started_runs(&self, w: &World<'_>, epoch: i64) -> bool {
        w.hands.running() && self.epoch == epoch + 1 && self.began_words == self.sent_words.trim()
    }

    /// The request that the sentence is the rest of: it began right after one that the model heard cut off, whose request
    /// is still on its way. A whole request said right after another is a request of its own.
    pub(crate) fn join_target(&self, w: &World<'_>, n: u32) -> Option<Target> {
        let turn = self.turns.get(n);
        let (to, _) = turn.after?;
        if !self.incomplete.contains(&to)
            || turn.joined
            || self.echo(n)
            || (turn.task_epoch != self.epoch && !w.hands.running())
        {
            return None;
        }
        let doing = if self.deferred.iter().any(|d| d.n == to && d.epoch == self.epoch) {
            Doing::Deferred
        } else {
            let by = self.started_by.as_ref().filter(|by| by.n == to)?;
            if self.starting(w) {
                Doing::Starting
            } else if self.started_runs(w, by.epoch) {
                Doing::Running
            } else {
                return None;
            }
        };
        Some(Target { n, to, doing })
    }

    /// The sentence goes with that request, as one, in the person's words.
    pub(crate) fn join(
        &mut self,
        w: &mut World<'_>,
        n: u32,
        target: Target,
        heard: &str,
        flow: &mut Flow,
    ) -> Option<Wait> {
        let started = self.started_by.as_ref().map(|by| whole(&by.words, heard));
        match (target.doing, started) {
            (Doing::Deferred, _) => {
                let epoch = self.epoch;
                if let Some(d) = self.deferred.iter_mut().find(|d| d.n == target.to && d.epoch == epoch) {
                    d.words = whole(&d.words, heard);
                    d.heard = whole(&d.heard, heard);
                }
                self.joined_to(target, true);
            }
            (Doing::Starting, Some(words)) => {
                self.rest_on_start = Some((self.sent_words.clone(), words, self.now));
                self.joined_to(target, true);
            }
            (Doing::Running, Some(words)) => {
                self.turns.at(n).joined = true;
                let then = Some(target);
                let (done, wait) = self.apply(w, STEER, &words, &words);
                flow.steps.push(Step::RestTold { words, then, done });
                return wait;
            }
            (_, None) => {}
        }
        None
    }

    /// Whether the task took all of a request that its first half began. If not, it is paused: never on with half of it.
    pub(crate) fn rest_told(&mut self, w: &mut World<'_>, words: String, then: Option<Target>, done: Done) {
        self.tell_intent(STEER, words.clone(), words, done.done, &done.note);
        if !done.done && w.hands.running() && !w.hands.paused() {
            w.hands.pause();
            self.say_state(strings::REST_NOT_TAKEN);
        }
        if let Some(target) = then {
            self.joined_to(target, done.done);
        }
    }

    fn joined_to(&mut self, target: Target, taken: bool) {
        let turn = self.turns.at(target.n);
        turn.joined = true;
        turn.handled |= taken;
        let doing = match target.doing {
            Doing::Deferred => "deferred",
            Doing::Starting => "starting",
            Doing::Running => "running",
        };
        let fields = vec![
            ("turn", Field::Count(target.n.into())),
            ("to", Field::Count(target.to.into())),
            ("target", Field::Code(doing)),
            ("taken", Field::Flag(taken)),
        ];
        self.mark("live_joined", fields);
    }

    pub(crate) fn call_joined(&mut self, act: &Acting) {
        self.turns.at(act.n).note(act.name, true);
        self.result(&act.asked, strings::JOINED);
    }

    /// Begun over the app's own audio or just after it, and saying a part of what the app just said: its echo. Anything
    /// else is the person's own speech, also over the app's voice.
    pub(crate) fn echo(&self, n: u32) -> bool {
        self.echoes(n, &self.turns.get(n).heard())
    }

    pub(crate) fn echoes(&self, n: u32, said: &str) -> bool {
        let turn = self.turns.get(n);
        if !turn.near_playback {
            return false;
        }
        let app_said: Vec<&str> = self.app_said.iter().map(|(_, text)| text.as_str()).collect();
        words::echoes(said, &turn.local_words, &app_said)
    }
}
