//! An app that got an action and did not say that it is done. Its button may
//! have opened a dialog, or closed the one it was in. Nothing is held down, so
//! the task goes on. The action is never repeated, and only a new approved
//! read shows what came of it.
use super::*;
use crate::native_agent::desktop::UNANSWERED;

impl<F: Fn(String)> Engine<F> {
    pub(super) fn unanswered(
        &mut self,
        task: &mut Task,
        id: Option<&str>,
        target: &str,
        cancelled: &Arc<AtomicBool>,
    ) -> bool {
        // For a client this step failed. It has to observe before it acts again.
        self.reply(id, "failed", UNANSWERED, vec![]);
        task.observation = None;
        if task.drive() {
            self.simple(task, "thinking");
            return true;
        }
        if matches!(task.route, Route::Model(_)) && (self.shows(task) || self.gives_lists()) {
            return self.verify_input(task, UNANSWERED, target, cancelled);
        }
        self.end(task, UNANSWERED);
        false
    }
}
