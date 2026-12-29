//! Which questions of a task from an MCP client may also go to that client's form, when its model sees windows.
//! Python's core asked everything there that had no picture. What a model has read must not reach the client this
//! way, so a question that can hold words of a window stays here, and so does one in doubt.
use super::*;

const SOME: &str = " Client forms can show only the questions that hold no words of a window.";
const TYPED: &str = " Client forms can show proposed text before approval.";

impl<F: Fn(String)> Engine<F> {
    /// The model gets pictures or the text of a window, so a step that it proposes can repeat them. It still can after
    /// it refused a picture, because it may have read the ones before.
    pub(super) fn model_sees(&self, task: &Task) -> bool {
        self.visual_handoff
            || self.hosted_pictures(task)
            || matches!(&task.route, Route::Model(planner) if planner.began_with_pictures())
            || self.gives_lists()
            || self.background_worker()
    }

    /// What the first question says of the client's form. Nothing where every question stays here.
    pub(super) fn forms_note(&self, task: &Task) -> &'static str {
        if !self.for_client() || self.one_app.is_some() || self.background_worker() || !task.changes.original() {
            ""
        } else if self.model_sees(task) {
            SOME
        } else if task.mode == "act" {
            TYPED
        } else {
            ""
        }
    }

    /// Asked only for a task whose model sees windows. Any other task of a client keeps its rule.
    pub(super) fn form_may_ask(&self, task: &Task, kind: &Approval) -> bool {
        self.for_client()
            // A window behind others: its questions say what is in there.
            && !self.background_worker()
            // Each check of a plan names the text that was found.
            && !task.checking_plan()
            && match kind {
                Approval::Model => true,
                // One yes to a guide covers many looks.
                Approval::Operation(op) => {
                    wordless(&op.data) && names_no_new_app(task, &op.data) && !self.local_guide(task)
                }
                #[cfg(all(windows, feature = "native-runtime"))]
                Approval::Locator(_) | Approval::Current(_) | Approval::Policy { .. } => false,
            }
    }

    /// The sentence with the model's words for a step, when the client's form may show the question. The words can be
    /// copied from a window, so they go beside the question and only the panel here shows them.
    pub(super) fn words_apart(&self, task: &Task, kind: &Approval) -> Option<String> {
        let Approval::Operation(op) = kind else { return None };
        if !self.model_sees(task) || !self.form_may_ask(task, kind) {
            return None;
        }
        let words = self.called(words::of(task, &op.data).as_ref(), op.data["kind"] == READ)?;
        Some(words::sentence(task, &words))
    }
}

/// The name of an app is a word of the model too. After its first look it can be copied from a window, unless the
/// client wrote it, or the person allowed a look at an app of this name.
fn names_no_new_app(task: &Task, data: &Value) -> bool {
    let Some(app) = data["app"].as_str() else { return true };
    task.looked_at.is_empty()
        || task.looked_at.iter().any(|known| known == app)
        || task
            .asked()
            .is_some_and(|request| request.to_lowercase().contains(&app.to_lowercase()))
}

/// A place, a key or the name of an app. Text to type can be copied from a window, and a control by number is named by
/// what the window says.
fn wordless(data: &Value) -> bool {
    data.get("element").is_none()
        && matches!(
            data["kind"].as_str(),
            Some(
                READ | LIST
                    | reach::OPEN
                    | reach::FRONT
                    | "click"
                    | "double_click"
                    | "right_click"
                    | "drag"
                    | "scroll"
                    | "key"
            )
        )
}

#[cfg(all(test, windows, feature = "native-runtime"))]
mod tests;
