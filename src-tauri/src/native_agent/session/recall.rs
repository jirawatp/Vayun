//! A new request goes on from the turns this conversation had. The worker
//! keeps them, so a page can only name the last one. A new worker, for another
//! model or mode, may take them over. Each time the person is asked first.
use super::{Earlier, Engine, Route, Task, Value};
use crate::native_agent::{self, conversation::Exchange};

pub(super) const FORGOTTEN: &str =
    "Vayun no longer has the request this one goes on from. Send it as a new request that says all it needs.";

impl<F: Fn(String)> Engine<F> {
    // The bar's planners that can take a previous turn. Private mode, a
    // background window, Classic, Drive and other programs keep none.
    pub(super) fn converses(&self) -> bool {
        self.local_bar.is_some()
            && !self.fake
            && !self.private
            && self.one_app.is_none()
            && !self.background_planner()
            && !self.classic
            && !self.dry_handoff
            && !self.policy_image()
            && (self.direct_hosted() || native_agent::follow_up_model(&self.invocation).is_some())
    }

    pub(super) fn did(&self, task: &mut Task, title: &str, app: &str) {
        if task.planning() {
            // The title of a step of the bar names the app already.
            let line = if title.contains(app) {
                title.to_owned()
            } else {
                format!("{title} · {app}")
            };
            task.did.push(self.scrubber.text(&line));
        }
    }

    /// Called with the summary as the overlay shows it.
    pub(super) fn remember(&self, task: &mut Task, summary: &str) {
        if !self.converses() {
            return;
        }
        let request = match &task.route {
            Route::Model(planner) => planner.completed_request(),
            Route::PlannerConsent(request, _) => request,
            _ => return,
        };
        let last = Exchange::new(&task.mode, request, summary, &task.did);
        let before = task.earlier.take().map(|earlier| earlier.turns).unwrap_or_default();
        self.seat.keep(&self.invocation, &task.id, before, last);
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
