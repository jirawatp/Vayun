//! No model turn, Drive request or client-supplied position is accepted here.
//! A prompt owns the only handle to the next step. Dropping it closes the driver.
use super::*;
use crate::native_agent::desktop::{Candidate, Verified};

pub(in crate::native_agent::session) enum Step {
    Process(Request),
    Capture(Request),
    Verify(Request, Box<Candidate>),
    Click(Box<Verified>),
}

impl<F: Fn(String)> Engine<F> {
    pub(super) fn click_enabled(&self) -> bool {
        #[cfg(test)]
        if self.locator_fixture.is_some() {
            return true;
        }
        local::click_enabled()
    }

    fn prepare_click(&self, cancelled: &AtomicBool, deadline: Instant) -> Result<(), &'static str> {
        #[cfg(test)]
        let fixture = self.locator_fixture.is_some();
        #[cfg(not(test))]
        let fixture = false;
        if !fixture {
            Desktop::wait_for_bar(cancelled)?;
        }
        if !self.locator_click
            || !self.locator_origin()
            || !input_monitor::armed()
            || interrupted(cancelled)
            || Instant::now() >= deadline
        {
            return Err(INTERRUPTED);
        }
        Ok(())
    }

    fn click_target(
        &self,
        request: &Request,
        cancelled: &Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<Candidate, &'static str> {
        if !request.click() {
            return Err(RESTRICTED);
        }
        #[cfg(test)]
        if self.locator_fixture.is_some() {
            return Ok(Candidate::fixture(&request.app));
        }
        Desktop::with_door(&self.invocation.cwd, Door::Closed).locator_candidate(
            &request.app,
            cancelled,
            deadline,
            |image| local::position(request, image, cancelled, deadline),
        )
    }

    fn click_step(
        &self,
        step: Step,
        cancelled: &Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<Option<(Step, String, Instant)>, &'static str> {
        if !matches!(step, Step::Process(_)) {
            self.prepare_click(cancelled, deadline)?;
        }
        Ok(Some(match step {
            Step::Process(request) => {
                let question = format!(
                    "Start a mouse-enabled driver and capture one foreground window of {} for the local search \
                     and the text at the match? No input now. The driver will close when this task ends.",
                    request.app
                );
                (Step::Capture(request), question, deadline)
            }
            Step::Capture(request) => {
                let candidate = self.click_target(&request, cancelled, deadline)?;
                let (_, there) = place(&request.description, self.unkeyed(candidate.text()).as_deref());
                let question = format!(
                    "Possible match in {}. {there} Capture the same window again locally to verify the image and \
                     position? No input yet.",
                    candidate.label()
                );
                let limit = deadline.min(Instant::now() + std::time::Duration::from_secs(60));
                (Step::Verify(request, Box::new(candidate)), question, limit)
            }
            Step::Verify(request, candidate) => {
                let verified = candidate.verify(cancelled, deadline)?;
                let (warning, there) = place(&request.description, self.unkeyed(verified.text()).as_deref());
                let question = format!(
                    "{warning}Send one left click for “{}” in {}? {there} The match may be wrong. Vayun will capture \
                     once more locally and move the pointer and click only if unchanged. No typing or retry.",
                    request.description,
                    verified.label()
                );
                let limit = deadline.min(verified.expires());
                (Step::Click(Box::new(verified)), question, limit)
            }
            Step::Click(verified) => {
                verified.send(cancelled, deadline)?;
                return Ok(None);
            }
        }))
    }

    pub(super) fn click_command(
        &mut self,
        mut task: Task,
        step: Step,
        issued: Instant,
        deadline: Instant,
        cancelled: &Arc<AtomicBool>,
    ) {
        // The bar can lie over the matched control. Let this one click pass.
        let pointer = json!({"kind":"click"});
        let aside = match matches!(step, Step::Click(_)).then(|| self.borrow(&task, &pointer, cancelled)) {
            Some(Err(reason)) => {
                self.end(&mut task, reason);
                return;
            }
            Some(Ok(aside)) => aside,
            None => None,
        };
        // The last picture is compared once more before the click, and the person may speak meanwhile.
        input_monitor::begin_step();
        let ears = self.ears();
        let next = self.click_step(step, cancelled, deadline);
        drop((ears, aside));
        let current = self.locator_origin() && input_monitor::armed() && !interrupted(cancelled);
        match next {
            Ok(Some((step, question, limit))) if current && Instant::now() < limit => {
                task.route = Route::Locator(Some(limit));
                if self.confirmation(&mut task, Approval::Locator(Stage::Single(step)), question) {
                    // Preserve the initial consent deadline across all four stages.
                    task.keep_deadline(issued);
                    self.task = Some(task);
                }
            }
            Ok(Some(_)) => self.end(&mut task, INTERRUPTED),
            Ok(None) if current && Instant::now() < deadline => {
                task.steps = 1;
                self.done(
                    &mut task,
                    "One left click dispatched. Check the window to verify its effect.",
                );
            }
            Ok(None) => self.end(
                &mut task,
                "A click may have been sent. Inspect the window before continuing.",
            ),
            Err(reason) => self.end(&mut task, reason),
        }
    }
}
