//! The label in the panel: which model this run asks. As in the Python bridge
//! it follows "thinking" at once, for every task that has a planner.
use super::*;

impl<F: Fn(String)> Engine<F> {
    /// The provider and the model, or a realtime model alone. No address and no key. Drive and the demo ask no model.
    fn asked_model(&self, task: &Task) -> Option<(String, bool)> {
        if task.drive() || self.fake {
            return None;
        }
        let env = |name: &str| {
            let last = self.invocation.env.iter().rev().find(|(key, _)| key == name)?;
            Some(last.1.trim()).filter(|value| !value.is_empty())
        };
        let (provider, model) = (env("VAYUN_PROVIDER")?, env("VAYUN_MODEL")?);
        let brain = self.hosted_worker().is_some_and(|worker| worker.origin.realtime());
        let label = if brain {
            model.to_owned()
        } else {
            format!("{provider}/{model}")
        };
        let plain = label.len() <= 512 && !label.chars().any(char::is_control) && self.scrubber.text(&label) == label;
        plain.then_some((label, brain))
    }

    pub(super) fn say_model(&self, task: &Task) {
        if let Some((model, brain)) = self.asked_model(task) {
            self.event(task, "task_model", json!({"model": model, "brain": brain}));
        }
    }
}
