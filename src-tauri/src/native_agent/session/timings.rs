//! What the session writes to a task's timing log (`run_log.rs`). Only here do a task's words meet the log, and it
//! takes their length alone.
use super::super::run_log::RunLog;
use super::{Engine, Holder, Route, Task, Value};

/// Who holds a task, in the words of the Python arbiter.
fn source(holder: Holder) -> &'static str {
    match holder {
        Holder::VoiceSoft => "voice_soft",
        Holder::Voice => "voice",
        Holder::Button => "pause_button",
        Holder::Hands => "user_input",
    }
}

impl Task {
    pub(super) fn log_event(&self, kind: &str) {
        self.log.told(kind, self.held.map(source));
    }

    /// Called just before the desktop runs an approved step.
    pub(super) fn log_step(&self, action: &Value) {
        let kind = action["kind"].as_str().unwrap_or_default();
        // The keys of a shortcut are no text that was typed.
        let text = action["text"].as_str().filter(|_| kind == "type");
        self.log.step(kind, text, self.checking_plan());
    }

    /// The planner answers from a plan it has, too. Only a request that left is a call.
    pub(super) fn log_model_call(&mut self) {
        if let Route::Model(planner) = &mut self.route {
            if let Some((sent, took)) = planner.take_call() {
                self.log.model_call(sent, took);
            }
        }
    }
}

impl<F: Fn(String)> Engine<F> {
    /// The task may run. As in Python, Classic, Drive and the Demo have no log.
    pub(super) fn log_task(&self, task: &mut Task, request: &str) {
        if self.classic || self.fake {
            return;
        }
        let model = self.invocation.env.iter().find(|(name, _)| name == "VAYUN_MODEL");
        let model = model.map(|(_, model)| model.as_str());
        let model = model.filter(|model| self.scrubber.text(model) == **model);
        task.log = RunLog::start(self.run_logs.as_deref());
        task.log.received(request, model.unwrap_or("unknown"));
    }
}
