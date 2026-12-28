//! A separate, explicitly shareable search. Each approval owns the
//! suspended planner. Dropping any prompt also discards the result.
use super::*;

pub(in crate::native_agent::session) struct Step {
    planner: Box<Planner>,
    request: Request,
    stage: Consent,
}

enum Consent {
    Process,
    Capture,
    Share([i32; 2]),
}

impl Step {
    pub(in crate::native_agent::session) fn untouched(&self) -> bool {
        !matches!(self.stage, Consent::Share(_))
    }
}

impl<F: Fn(String)> Engine<F> {
    pub(super) fn begin_continuation(&mut self, task: &mut Task, planner: Box<Planner>, request: Request) -> bool {
        let question = format!(
            "Find “{}” in “{}” with GUI-Actor on this PC for a longer task? Vayun will ask separately to capture the window and to share an estimate with the local planner. No input.",
            request.description, request.app
        );
        let step = Step {
            planner,
            request,
            stage: Consent::Process,
        };
        self.confirmation(task, Approval::Locator(Stage::Continue(Box::new(step))), question)
    }

    fn estimate(
        &self,
        request: &Request,
        cancelled: &Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<[i32; 2], &'static str> {
        #[cfg(test)]
        if let Some(estimate) = self.position_fixture {
            return estimate(request, cancelled);
        }
        Desktop::wait_for_bar(cancelled)?;
        if !input_monitor::armed() || interrupted(cancelled) || Instant::now() >= deadline || !local::enabled() {
            return Err(INTERRUPTED);
        }
        let image = Desktop::with_door(&self.invocation.cwd, Door::Closed).locator_image(&request.app, cancelled)?;
        if !input_monitor::armed() || interrupted(cancelled) || Instant::now() >= deadline {
            return Err(INTERRUPTED);
        }
        local::position(request, image, cancelled, deadline)
    }

    pub(super) fn continue_search(
        &mut self,
        mut task: Task,
        mut step: Step,
        issued: Instant,
        deadline: Instant,
        cancelled: &Arc<AtomicBool>,
    ) {
        let current = || input_monitor::armed() && !interrupted(cancelled) && Instant::now() < deadline;
        if !self.can_offer_lookup(&task)
            || !matches!(task.route, Route::Locator(Some(until)) if until == step.planner.deadline())
            || self.desktop.is_some()
            || !current()
        {
            self.end(&mut task, INTERRUPTED);
            return;
        }
        let request = &step.request;
        let question = match step.stage {
            Consent::Process => {
                step.stage = Consent::Capture;
                format!("Capture the foreground window of {} for this local search? The planner will not receive the image. No input.", request.app)
            }
            Consent::Capture => {
                let Some((provider, model)) = crate::native_agent::visual_model(&self.invocation) else {
                    self.end(&mut task, RESTRICTED);
                    return;
                };
                let [x, y] = match self.estimate(request, cancelled, deadline) {
                    Ok(p) if current() && p.iter().all(|&v| v >= 0) => p,
                    Ok(_) => {
                        self.end(&mut task, INTERRUPTED);
                        return;
                    }
                    Err(note) => {
                        self.end(&mut task, note);
                        return;
                    }
                };
                step.stage = Consent::Share([x, y]);
                format!("Share the estimate for “{}” in {} at ({x}, {y}) pixels and your request with {provider}/{model} on this PC? No image or OCR. The planner may answer or ask for a fresh read. This grants no input.", request.description, request.app)
            }
            Consent::Share(position) => {
                let next = step.planner.after_lookup(
                    request,
                    position,
                    cancelled,
                    #[cfg(test)]
                    self.dry_response,
                );
                if !current() {
                    self.end(&mut task, INTERRUPTED);
                    return;
                }
                task.route = Route::Model(step.planner);
                // An estimate is neither an observation nor a dispatch receipt.
                // The next read needs its own ordinary visual consent.
                task.steps = 1;
                if self.planned(&mut task, next, cancelled) {
                    self.task = Some(task);
                }
                return;
            }
        };
        if self.confirmation(&mut task, Approval::Locator(Stage::Continue(Box::new(step))), question) {
            task.keep_deadline(issued);
            self.task = Some(task);
        }
    }
}
