//! The one step of Background mode that needs the person's own mouse and
//! keyboard. What it asks and when the front goes back are the rules of
//! confirmation.py, gate.py and authorizer.py in bridge/openskydive_bridge.
//!
//! The step brings the window that the task reads anyway to the front. From
//! there on it is a window in front like in Act, with its own desktop, reads,
//! questions and checks, until another one is in front or the task ends. An
//! approved read or input of the one place is never run in the other.
use super::*;
use crate::native_agent::{
    desktop::Front,
    input_monitor::takeover::{take_over, TakeOver},
};

/// `TAKE_OVER` in confirmation.py.
const TITLE: &str = "Take over your mouse and keyboard";
/// `TAKE_OVER_ALLOW` there.
const ALLOW: &str = "Take over";
pub(super) const LEFT: &str = "Another window is in front now, so the window of this task is in the background again. No input was sent. Read it again.";

/// Added to the question about the model, which says what this worker does without it.
const EXCEPT: &str = " One exception, with a yes of its own: if a step cannot be done like this, the model may ask to take over your mouse and keyboard. The window then comes to the front, and each read and each input there is asked separately, also typing and shortcuts. Typed text is then among the recent actions.";

#[derive(Default)]
pub(in crate::native_agent) struct Takeover {
    /// This worker may ask. The route found "Send input directly to controls" off.
    pub(in crate::native_agent) allowed: bool,
    /// The task that runs now may: it was started in Background mode.
    offered: bool,
    /// The window in front and the name it was read by.
    front: Option<(String, Front)>,
    /// The desktop of the other place. Both keep to their own window and rules.
    other: Option<Desktop>,
    /// A step that takes over began and did not come to an orderly end.
    inside: bool,
}

impl Takeover {
    pub(super) fn has_driver(&self) -> bool {
        self.other.as_ref().is_some_and(Desktop::connected)
    }

    pub(super) fn other(&mut self) -> Option<&mut Desktop> {
        self.other.as_mut()
    }

    pub(super) fn retire_driver(&mut self) {
        if let Some(desktop) = &mut self.other {
            desktop.retire();
        }
    }
}

impl<F: Fn(String)> Engine<F> {
    /// The worker for one background window, wherever that window is now.
    pub(super) fn background_worker(&self) -> bool {
        background_drive::planner(&self.invocation)
    }

    /// The window of this Background task is in front, with the person's yes.
    pub(super) fn ahead(&self) -> bool {
        self.takeover.front.is_some()
    }

    /// For each new task, before anything else of it.
    pub(super) fn offer_takeover(&mut self, apart: bool) {
        self.swap_back();
        self.takeover.other = None;
        self.takeover.inside = false;
        self.takeover.offered = apart
            && self.takeover.allowed
            && !self.background_handoff
            && self.local_bar.is_some()
            && !self.door.closed()
            && background_drive::bar(&self.invocation);
    }

    pub(super) fn takeover_offered(&self) -> bool {
        self.takeover.offered
    }

    /// The step itself: the task's own window, and nothing clicked or typed.
    fn takes_front(&self, data: &Value) -> bool {
        self.takeover.offered
            && !self.ahead()
            && data["kind"] == reach::FRONT
            && data.as_object().is_some_and(|fields| fields.len() == 3)
            && data["app"].as_str().is_some_and(private_drive::valid_name)
    }

    /// Whether this step uses the person's mouse and keyboard, or their front.
    pub(super) fn takes_over(&self, data: &Value) -> bool {
        self.takes_front(data) || (self.ahead() && !matches!(data["kind"].as_str(), Some(READ | reach::WAIT)))
    }

    /// The scope of the step and of all that follows in front. None for every
    /// other step, which keeps the usual one.
    pub(super) fn takeover_scope(&self, data: &Value) -> Option<bool> {
        if !self.ahead() && !self.takes_front(data) {
            return None;
        }
        let shape = match data["kind"].as_str() {
            Some("open" | LIST) => false,
            _ if self.gives_lists() && self.ahead() => self.listed_scope(data),
            Some(READ) => data["view"] == "image" && data.get("full").is_none() && data.get("element").is_none(),
            _ => {
                ["view", "full", "element"].iter().all(|key| data.get(*key).is_none())
                    || (self.ahead() && self.numbered_input(data))
            }
        };
        let app = data["app"].as_str().unwrap_or_default();
        Some(
            shape
                && self.takeover.offered
                && self.background_origin()
                // The yes was for one window. Another app has to be asked for in a new task.
                && self.takeover.front.as_ref().is_none_or(|(name, _)| name == app)
                && private_drive::valid_name(app)
                && private_drive::allowed(self.one_app.as_deref().unwrap_or(app), data),
        )
    }

    pub(super) fn except_takeover(&self, question: String) -> String {
        if self.takeover.offered {
            question + EXCEPT
        } else {
            question
        }
    }

    /// The question for the step itself.
    pub(super) fn takeover_question(&self, task: &Task, data: &Value) -> Option<String> {
        if !self.takes_front(data) {
            return None;
        }
        let app = data["app"].as_str()?;
        let hands = if input_monitor::pausing() {
            " Your own input pauses the task while it does."
        } else {
            ""
        };
        let why = match &task.route {
            Route::Model(planner) => planner.takeover_reason(),
            _ => None,
        };
        let why = why
            .filter(|why| self.scrubber.text(why) == **why)
            .map(|why| format!(" The model gives this reason, in its own words: “{why}”"))
            .unwrap_or_default();
        Some(format!(
            "{TITLE} for a step in {app}? Its window comes to the front, over the one you use now, and Vayun clicks and \
             types there with your real mouse and keyboard.{hands} Each read and each input there is asked first. When the \
             task ends, or you press Pause, Vayun asks Windows to bring your own window back.{why}"
        ))
    }

    /// Instead of "Allow this one action on the observed window?"
    pub(super) fn input_question(&self) -> &'static str {
        if self.ahead() {
            "Take over your mouse and keyboard for this one action on the observed window?"
        } else {
            "Allow this one action on the observed window?"
        }
    }

    pub(super) fn takeover_title(&self, data: &Value) -> Option<String> {
        self.takes_front(data).then(|| TITLE.into())
    }

    pub(super) fn takeover_button(&self, data: &Value) -> Option<&'static str> {
        self.takes_over(data).then_some(ALLOW)
    }

    /// The person went to another window, so the task goes on behind it. Some
    /// if the step cannot run where the window is now.
    pub(super) fn left_front(&mut self, task: &mut Task, read: bool, cancelled: &Arc<AtomicBool>) -> Option<bool> {
        let (_, front) = self.takeover.front.as_ref()?;
        if self.desktop.as_ref().is_some_and(|desktop| desktop.keeps_front(front)) {
            return None;
        }
        self.go_behind(task);
        (!read).then(|| self.not_sent(task, None, LEFT, cancelled))
    }

    /// The same just before an approved step runs. A read is asked again, with
    /// the words for a background window.
    pub(super) fn moved_behind(
        &mut self,
        task: &mut Task,
        op: &Operation,
        read: bool,
        cancelled: &Arc<AtomicBool>,
    ) -> Option<bool> {
        if !self.ahead() {
            return None;
        }
        let stopped = self.left_front(task, read, cancelled);
        if self.ahead() || stopped.is_some() {
            return stopped;
        }
        Some(self.offer(task, None, None, op.data.clone(), cancelled))
    }

    /// Runs the approved step. Then the usual read of a window in front is asked.
    pub(super) fn step_forward(&mut self, task: &mut Task, data: &Value, cancelled: &Arc<AtomicBool>) -> bool {
        let app = data["app"].as_str().unwrap_or_default().to_owned();
        let _taken = match self.begin_takeover(cancelled) {
            Some(taken) => taken,
            // Someone uses the mouse or keyboard right now. They go first.
            None => return self.cut_short(task, None, cancelled, INTERRUPTED),
        };
        let ears = self.ears();
        let came = match self.desktop.as_mut() {
            Some(desktop) => desktop.step_forward(&app, cancelled),
            None => Err(EXPIRED),
        };
        drop(ears);
        match came {
            Ok(front) => {
                self.takeover.front = Some((app.clone(), front));
                self.swap_desktops();
                if let Route::Model(planner) = &mut task.route {
                    planner.go_ahead(&app);
                }
            }
            Err(_) if interrupted(cancelled) => {}
            Err(reason) => {
                self.takeover.inside = false;
                return self.not_sent(task, None, reason, cancelled);
            }
        }
        if interrupted(cancelled) {
            return self.interrupted_result(task, None);
        }
        self.takeover.inside = false;
        task.refusals = 0;
        self.did(task, TITLE, &app);
        self.simple(task, "thinking");
        let note = format!("The window of {app} is in front now. Read it before any input.");
        self.verify_input(task, &note, &app, cancelled)
    }

    /// For the time of one step the person's hands pause the task. None if
    /// they are in use, and then nothing of the step may run.
    pub(super) fn begin_takeover(&mut self, cancelled: &AtomicBool) -> Option<TakeOver> {
        let taken = take_over();
        if interrupted(cancelled) {
            return None;
        }
        self.takeover.inside = true;
        Some(taken)
    }

    /// The input came back. In doubt it may still be going.
    pub(super) fn end_takeover(&mut self, done: bool, cancelled: &AtomicBool) {
        if !interrupted(cancelled) && (done || !input_monitor::may_have_sent()) {
            self.takeover.inside = false;
        }
    }

    /// The picture or list is of the app that came forward, and of no other.
    pub(super) fn read_in_front(&self) -> bool {
        match (&self.takeover.front, &self.desktop) {
            (Some((_, front)), Some(desktop)) => desktop.read_of(front),
            (Some(_), None) => false,
            (None, _) => true,
        }
    }

    /// At a pause that the person did not make with their own hands. The step
    /// under way has ended by now.
    pub(super) fn return_at_pause(&mut self, task: &mut Task) {
        self.takeover.inside = false;
        self.log_return(task);
        self.return_front();
        self.go_behind(task);
    }

    /// The task is over, however it ended. After a stop in the middle of a
    /// step its input may still arrive, so the window stays where it is.
    pub(super) fn return_at_end(&mut self) {
        if !self.takeover.inside {
            self.return_front();
        }
        self.takeover.inside = false;
        self.swap_back();
    }

    /// The timing log has every time that this task changes the front. The end
    /// of a task closes it, so there this comes before the end is told.
    pub(super) fn log_return(&self, task: &Task) {
        if let (Some((_, front)), Some(desktop), false) =
            (&self.takeover.front, &self.desktop, self.takeover.inside)
        {
            if front.returns() && desktop.keeps_front(front) {
                task.log.step("give_back", None, false);
            }
        }
    }

    /// `give_back` in authorizer.py.
    fn return_front(&mut self) {
        if let (Some((_, front)), Some(desktop)) = (&self.takeover.front, &mut self.desktop) {
            desktop.give_back(front);
        }
    }

    fn go_behind(&mut self, task: &mut Task) {
        if !self.ahead() {
            return;
        }
        self.swap_back();
        task.observation = None;
        if let Route::Model(planner) = &mut task.route {
            planner.go_behind();
        }
    }

    fn swap_back(&mut self) {
        if self.takeover.front.take().is_some() {
            self.swap_desktops();
        }
    }

    /// Nothing seen in one place counts in the other.
    fn swap_desktops(&mut self) {
        let next = self
            .takeover
            .other
            .take()
            .unwrap_or_else(|| Desktop::with_door(self.door));
        self.takeover.other = self.desktop.replace(next);
        if let (Some(now), Some(other)) = (&mut self.desktop, &mut self.takeover.other) {
            now.invalidate();
            other.invalidate();
            // The tests' script follows the task.
            #[cfg(test)]
            std::mem::swap(&mut now.script, &mut other.script);
        }
    }
}

#[cfg(all(test, windows))]
mod tests;
