//! A literal "read this window" is not an instruction to guess an app or
//! to send input. The pending second question alone owns the foreground
//! pin. Clearing it for any reason, including a pause, drops the pin.
use super::*;
use crate::native_agent::{desktop::FirstWindow, planner, run_log::RunLog, visual_model};

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) struct Fixture {
    identify: fn() -> Result<FirstWindow, &'static str>,
    answer: fn(FirstWindow, &str) -> Result<String, &'static str>,
}

impl<F: Fn(String)> Engine<F> {
    pub(super) fn current_request(&self, task: &Task) -> bool {
        matches!(&task.route, Route::PlannerConsent(goal, None) if planner::current_window(goal))
            && self.initial_visual_task(task)
    }

    fn identify(&self, cancelled: &AtomicBool) -> Result<FirstWindow, &'static str> {
        #[cfg(test)]
        if let Some(check) = &self.current_fixture {
            return (check.identify)();
        }
        Desktop::wait_for_bar(cancelled)?;
        Desktop::first_window(cancelled)
    }

    fn read_current(
        &self,
        pin: FirstWindow,
        goal: &str,
        cancelled: &Arc<AtomicBool>,
        issued: Instant,
        log: &RunLog,
    ) -> Result<String, &'static str> {
        log.step(READ, None, false);
        #[cfg(test)]
        if let Some(check) = &self.current_fixture {
            return (check.answer)(pin, goal);
        }
        Desktop::wait_for_bar(cancelled)?;
        if issued.elapsed() >= expiry::LIFETIME || interrupted(cancelled) {
            return Err(INTERRUPTED);
        }
        let app = pin.app().to_owned();
        let mut desktop = Desktop::with_door(&self.invocation.cwd, Door::Closed);
        let image = desktop.first_image(pin, cancelled)?;
        // No reusable observation, input capability or caption goes to the model.
        drop(desktop);
        if issued.elapsed() >= expiry::LIFETIME || interrupted(cancelled) {
            return Err(INTERRUPTED);
        }
        let sent = Instant::now();
        let answer = planner::read_current(&self.invocation, goal, &app, image, cancelled);
        log.model_call(sent, sent.elapsed());
        answer
    }

    pub(super) fn current_approved(
        &mut self,
        task: &mut Task,
        msg: &Value,
        pin: Option<Box<FirstWindow>>,
        issued: Instant,
        cancelled: &Arc<AtomicBool>,
    ) -> bool {
        // accept() already matched the prompt, task, type, allow and deadline.
        if msg["dir"] != "command"
            || msg.as_object().is_none_or(|fields| fields.len() != 5)
            || !self.current_request(task)
            || !input_monitor::armed()
            || interrupted(cancelled)
        {
            self.end(task, INTERRUPTED);
            return false;
        }
        self.invalidate(task);
        self.simple(task, "thinking");
        if let Some(pin) = pin {
            let Route::PlannerConsent(goal, None) = &task.route else {
                self.end(task, RESTRICTED);
                return false;
            };
            match self.read_current(*pin, goal, cancelled, issued, &task.log) {
                Ok(summary) if input_monitor::armed() && !interrupted(cancelled) => {
                    task.steps = 1;
                    self.done(task, &summary);
                }
                Ok(_) => self.end(task, INTERRUPTED),
                Err(reason) => self.end(task, reason),
            }
            return false;
        }
        let Some((provider, model)) = visual_model(&self.invocation) else {
            self.end(task, RESTRICTED);
            return false;
        };
        let window = match self.identify(cancelled) {
            Ok(window) => window,
            Err(reason) => {
                self.end(task, reason);
                return false;
            }
        };
        let app = window.app();
        if !private_drive::valid_name(app)
            || self.scrubber.text(app) != app
            || self.scrubber.text(model) != model
            || issued.elapsed() >= expiry::LIFETIME
            || interrupted(cancelled)
        {
            self.end(task, INTERRUPTED);
            return false;
        }
        let question = format!(
            "Send one image of the foreground window of “{app}” and your request to {provider}/{model} on this PC? The server may retain or forward them. Read only. No clicks or typing."
        );
        if !self.confirmation(task, Approval::Current(Some(Box::new(window))), question) {
            return false;
        }
        if let Some(prompt) = &mut task.waiting {
            prompt.issued = issued;
        }
        true
    }
}
