//! The controls that go with the picture of a window. The bridge gave its
//! models both, so a worker that shows windows does too. Each question that
//! lets a picture go names them, with the rules of the lists in lists.rs.
use super::*;

const BESIDE: &str = ", and the names, values and places of its controls,";
const KEPT: &str = " Password fields give no value, and known kinds of keys are taken out first.";
/// For the question about the model and for a follow-up or a change.
const EACH: &str = "Each picture brings the names, values and places of the controls that the window reports, and an \
                    action keeps the name of the one it used.";

impl<F: Fn(String)> Engine<F> {
    /// This worker's pictures bring numbered controls. Never with **Visible pixels only**.
    pub(super) fn numbered(&self) -> bool {
        self.numbers
            && !self.lists
            && !self.door.closed()
            && !self.fake
            && !self.private
            && !self.scoped_drive
            && !self.background_read
            && !self.dry_plan()
            && self.captures.is_none()
    }

    /// An input to one of those controls, in the words that the profile of the worker allows. A field in a covered
    /// window is still the focused one in the picture and has no number.
    pub(super) fn numbered_input(&self, action: &Value) -> bool {
        self.numbered()
            && !matches!(action["kind"].as_str(), Some(READ | LIST))
            && action["element"].as_u64().is_some_and(|number| number > 0)
            && ["view", "full"].iter().all(|key| action.get(*key).is_none())
            && (!self.background_planner()
                || (!matches!(action["kind"].as_str(), Some("type" | "key"))
                    && background_drive::listed_input(&self.invocation, action)))
    }

    /// What the question for one picture adds: behind the picture, and behind the question itself.
    pub(super) fn beside(&self) -> (&'static str, &'static str) {
        match self.numbered() {
            true => (BESIDE, KEPT),
            false => ("", ""),
        }
    }

    /// The question about the model, a follow-up or a change, with what else each picture brings.
    pub(super) fn with_controls(&self, task: &Task, question: String) -> String {
        if self.numbered() && self.shows(task) {
            format!("{question} {EACH}{KEPT}")
        } else {
            question
        }
    }

    pub(super) fn number_planner(&self, planner: &mut Planner) {
        #[cfg(all(windows, feature = "native-runtime"))]
        if self.numbered() {
            planner.enable_numbers();
        }
        #[cfg(not(all(windows, feature = "native-runtime")))]
        let _ = planner;
    }

    /// The controls of the picture that was just taken go to the planner, without any secret in them.
    pub(super) fn keep_numbers(&self, task: &mut Task) {
        #[cfg(all(windows, feature = "native-runtime"))]
        if let Route::Model(planner) = &mut task.route {
            let list = self.desktop.as_ref().filter(|_| self.numbered());
            let list = list.and_then(Desktop::numbered_controls);
            if let Some(list) = list.and_then(|list| planner.placed(list)) {
                planner.show_list(list.scrubbed(|text| self.scrubber.text(text)));
            }
        }
        #[cfg(not(all(windows, feature = "native-runtime")))]
        let _ = task;
    }
}
