//! What the host gives the core: the task ([`Hands`]), the spending ([`Ledger`]), the text checks ([`Text`]) and the
//! time, together in one [`World`] for each call.

use std::fmt;

/// What holds the running task now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Held {
    No,
    /// Only while the person speaks. It delays the next step and cancels none.
    Speaking,
    /// A pause that voice made and may end.
    Voice,
    /// The person's mouse or keyboard, since this time on the clock of [`World::now`].
    Hands {
        since: f64,
    },
    /// The pause button, or anything else that voice never undoes.
    Other,
}

/// The question on screen for the running task. `words` is empty when they may not go to the model.
#[derive(Clone, PartialEq, Eq)]
pub struct Question {
    pub id: String,
    pub words: String,
}

impl fmt::Debug for Question {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Question({} bytes)", self.words.len())
    }
}

/// What voice may do to the task (`VoiceHands`). Every method returns at once. Each that acts returns whether it did
/// anything, and none of them may answer a card, type or click.
pub trait Hands {
    /// A task runs: from the moment it begins to the moment it ends, paused or not.
    fn running(&self) -> bool;
    /// The running task's id as the bar knows it.
    fn task(&self) -> String;
    /// What holds it. [`Held::No`] while none runs.
    fn held(&self) -> Held;
    /// Holds the next step while the person speaks, without cancelling the one under way. True when the hold is there,
    /// also when it was already. False with no task, in any pause, and while [`Hands::question`] is open: a hold then
    /// would void its answer.
    fn soft_hold(&mut self) -> bool;
    /// Lets only the speaking hold go. When the person's hands are on the desk, the hold becomes theirs instead.
    fn release_soft_hold(&mut self) -> bool;
    /// Pauses the task for voice, taking over the speaking hold, and cuts the call under way.
    fn pause(&mut self) -> bool;
    /// Ends a pause that voice or the person's hands made, never another. It forgives the touch that paused it, and
    /// gives no grace for a new one.
    fn resume(&mut self) -> bool;
    /// Ends the task as the stop button does. [`crate::Session::task_ended`] follows once it has let go.
    fn stop(&mut self);
    /// Ends a task that voice began on words that asked for none. [`crate::Session::task_ended`] follows.
    fn withdraw(&mut self);
    /// Whether the running task can take this instruction now. The bar is then told `voice_steer`, sends it back as a
    /// follow-up, and [`crate::Session::steered`] says whether the task took it.
    fn steer(&mut self, text: &str) -> bool;
    /// Whether this question is still open and may be answered. The bar is then told `voice_answer`, answers as its
    /// button would, and [`crate::Session::answered`] says with what.
    fn answer(&mut self, id: &str, allow: bool) -> bool;
    /// The question on screen for the running task: only with "Approve confirmations by voice" on, never in Private mode.
    fn question(&self) -> Option<Question>;
    /// The running task waits at a question on screen, whatever the switch.
    fn asking(&self) -> bool;
    /// One line on the task's steps. Empty unless the person shares the task's picture with voice.
    fn progress(&self) -> String;
    /// The words of the task that ended last, only when it ended by itself with its answer.
    fn last_request(&self) -> String;
    /// The task's window may go to the model now: its switch is on, every app is shared, and the task runs unpaused.
    fn may_show(&self) -> bool;
    /// The screen may go with a sentence while no task runs: its own switch is on, and every app is shared.
    fn may_show_idle(&self) -> bool;
    /// The task model takes the words of a sentence while it is still said.
    fn listens(&self) -> bool {
        false
    }
    /// The words so far of the sentence that started the running task.
    fn hear(&mut self, _words: &str) {}
    /// A new request may start a task by itself. When not, it is only offered as a draft.
    fn may_start(&self) -> bool {
        true
    }
}

impl dyn Hands + '_ {
    /// Paused by voice: a pause it may end.
    pub(crate) fn paused(&self) -> bool {
        self.held() == Held::Voice
    }

    pub(crate) fn paused_by_hands(&self) -> bool {
        matches!(self.held(), Held::Hands { .. })
    }

    pub(crate) fn paused_by_other(&self) -> bool {
        self.held() == Held::Other
    }

    pub(crate) fn soft_held(&self) -> bool {
        self.held() == Held::Speaking
    }

    /// A pause the person may end by voice.
    pub(crate) fn paused_by_user(&self) -> bool {
        self.paused() || self.paused_by_hands()
    }
}

/// What cloud voice spent, whichever voice spent it.
pub trait Ledger {
    /// Dollars in the last hour, and the last reply's. None when they cannot be read, which counts as the cap reached.
    fn snapshot(&mut self) -> Option<(f64, f64)>;
    fn add(&mut self, usd: f64);
}

/// Checks on text that the host already has.
pub trait Text {
    /// The text without keys, addresses and paths.
    fn scrub(&self, text: &str) -> String;
    /// One line of ordinary words, with no hidden text, app command, link, address, path or secret.
    fn plain(&self, text: &str) -> bool;
}

/// What one call may use. `now` is seconds on a clock that never goes back.
pub struct World<'a> {
    pub now: f64,
    pub hands: &'a mut dyn Hands,
    pub ledger: &'a mut dyn Ledger,
    pub text: &'a dyn Text,
}
