//! A new request goes on from the turns this conversation had. The worker
//! keeps them, so a page can only name the last one. A new worker, for another
//! model or mode, may take them over. Each time the person is asked first.
use super::{Earlier, Engine, Route, Task, Value};
use crate::mcp_native::scrub;
use crate::native_agent::{
    self,
    conversation::{Exchange, STOPPED},
};

pub(super) const FORGOTTEN: &str =
    "Vayun no longer has the request this one goes on from. Send it as a new request that says all it needs.";

impl Task {
    /// The request with the changes that the model was asked with, as the page tells the next one of it.
    pub(super) fn asked(&self) -> Option<&str> {
        let whole = match &self.route {
            Route::Model(planner) => planner.completed_request(),
            Route::PlannerConsent(request, _) => request,
            _ => return None,
        };
        let asked = self.asked.as_deref().unwrap_or(whole);
        (!asked.is_empty()).then_some(asked)
    }
}

impl<F: Fn(String)> Engine<F> {
    // The bar's planners that can take a previous turn. Private mode, a
    // background window, Classic, Drive and other programs keep none.
    pub(super) fn converses(&self) -> bool {
        self.local_bar.is_some()
            && !self.fake
            && !self.private
            && self.one_app.is_none()
            && !self.background_worker()
            && !self.classic
            && !self.dry_handoff
            && !self.by_policy()
            && (self.direct_hosted() || native_agent::follow_up_model(&self.invocation).is_some())
    }

    pub(super) fn did(&self, task: &mut Task, title: &str, app: &str) {
        if task.planning() {
            // The title of a step of the bar names the app already, and the whole screen is no app.
            let line = if title.contains(app) || app.starts_with('*') {
                title.to_owned()
            } else {
                format!("{title} · {app}")
            };
            task.did.push(self.scrubber.text(&line));
        }
    }

    /// Called with the summary as the overlay shows it, however the task ended.
    pub(super) fn remember(&mut self, task: &mut Task, summary: &str) {
        let summary = scrub::credentials(summary);
        #[cfg(all(windows, feature = "native-runtime"))]
        if self.cloud_bar() {
            self.completed = self.completed_turn(task, &summary);
        }
        let Some(request) = task.asked().filter(|_| self.converses()) else {
            return;
        };
        let last = Exchange::new(&task.mode, request, &summary, &task.did);
        let earlier = task.earlier.take();
        // Before the first yes no model has had anything of this turn.
        let recipient = match (&task.route, &earlier) {
            (Route::Model(_), _) => self.invocation.env.clone(),
            (_, Some(earlier)) => earlier.recipient.clone(),
            _ => Vec::new(),
        };
        let before = earlier.map(|earlier| earlier.turns).unwrap_or_default();
        self.seat.keep(&recipient, &task.id, before, last);
    }

    /// A stop, or a no. The page tells the next request of it in this word.
    pub(super) fn stopped(&mut self, task: &mut Task) {
        self.remember(task, STOPPED);
        self.simple(task, "stopped");
    }

    /// The task begins. Its words stay known if this worker is lost before it can say how the task ended.
    pub(super) fn hold_place(&self, task: &Task) {
        let Some(request) = task.asked().filter(|_| self.converses()) else {
            return;
        };
        let (recipient, before) = task
            .earlier
            .as_ref()
            .map(|earlier| (earlier.recipient.clone(), earlier.turns.clone()))
            .unwrap_or_default();
        let last = Exchange::new(&task.mode, request, STOPPED, &[]);
        self.seat.hold(&recipient, &task.id, before, last);
    }

    /// A hosted worker takes over what another worker held on the same terms
    /// as its own last turn: this mode, then this request, and nothing between.
    pub(super) fn moved_here(&self, command: &Value, earlier: Option<&Earlier>) -> bool {
        #[cfg(all(windows, feature = "native-runtime"))]
        {
            earlier.is_some_and(|earlier| earlier.moved)
                && self.follow_mode
                && self.direct_hosted()
                && self.awaiting_hosted_follow_up(command)
        }
        #[cfg(not(all(windows, feature = "native-runtime")))]
        {
            let _ = (command, earlier);
            false
        }
    }

    /// A hosted worker reads the whole command, not only the mode in it.
    pub(super) fn exact_mode(&self, command: &Value) -> bool {
        #[cfg(all(windows, feature = "native-runtime"))]
        {
            !self.cloud_bar() || self.awaiting_hosted_follow_up(command)
        }
        #[cfg(not(all(windows, feature = "native-runtime")))]
        {
            let _ = command;
            true
        }
    }
}

#[cfg(all(test, windows, feature = "native-runtime"))]
mod tests;
