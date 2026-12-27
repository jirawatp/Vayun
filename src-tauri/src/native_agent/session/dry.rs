//! The local Dry worker can display a proposal, never perform a step.
//! Its model response is reduced to fixed titles before reaching the UI.
use super::*;

impl<F: Fn(String)> Engine<F> {
    pub(super) fn dry_plan(&self) -> bool {
        self.invocation.args.iter().any(|flag| flag == "--local-dry")
    }

    pub(super) fn dry_model(&self) -> Option<String> {
        self.local_bar.as_ref()?;
        let (provider, model) = super::super::planner::overlay_model(&self.invocation, "--local-dry")?;
        let label = format!("{provider}/{model}");
        (self.scrubber.text(&label) == label).then_some(label)
    }

    pub(super) fn dry_question(&self, task: &Task) -> Option<String> {
        let model = self.dry_model()?;
        let recap = match &task.route {
            Route::PlannerConsent(_, recap) => recap.is_some(),
            Route::Model(planner) => planner.has_recap(),
            _ => return None,
        };
        let request = if task.changes.needs_consent() {
            "updated request"
        } else {
            "request"
        };
        let previous = if recap {
            " and the previous request and summary"
        } else {
            ""
        };
        Some(format!(
            "Send this {request}{previous} to {model} on this PC for one dry run? The local service may retain or forward the text. No desktop access or input. Only the proposed steps or a text answer will be shown."
        ))
    }

    pub(super) fn display_plan(&mut self, task: &mut Task, steps: Vec<String>, cancelled: &AtomicBool) -> bool {
        if !self.dry_plan()
            || task.mode != "dry"
            || task.drive()
            || self.local_bar.is_none()
            || task.steps != 0
            || !(1..=16).contains(&steps.len())
        {
            self.end(task, RESTRICTED);
            return false;
        }
        for title in steps {
            if interrupted(cancelled) {
                return true;
            }
            self.preview(task, None, &title);
        }
        if interrupted(cancelled) {
            return true;
        }
        let count = task.steps;
        let noun = if count == 1 { "step" } else { "steps" };
        self.done(task, &format!("Previewed {count} {noun}. No input was sent."));
        false
    }
}
