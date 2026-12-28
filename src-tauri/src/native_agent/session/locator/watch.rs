//! The terminal watch owns a single driver, approval and verified model.
//! Nothing from the captured window returns to the planner or to the prompt.
use super::*;
use crate::native_agent::desktop::Watch;
use std::time::Duration;

pub(in crate::native_agent::session) enum Step {
    Process(Request),
    Capture(Request),
    Repeat(Request, Watch, Box<local::Search>),
}

impl<F: Fn(String)> Engine<F> {
    pub(super) fn watch_enabled(&self) -> bool {
        #[cfg(test)]
        if self.locator_fixture.is_some() {
            return true;
        }
        local::watch_enabled()
    }

    fn watching_allowed(&self) -> bool {
        (self.locator_watch || self.planner_locator)
            && !self.locator_click
            && self.locator_origin()
            && self.watch_enabled()
    }

    pub(super) fn begin_watch(&mut self, task: &mut Task, request: Request) -> bool {
        if !self.watching_allowed() || request.click() || request.watch.is_none() {
            self.end(task, RESTRICTED);
            return false;
        }
        let question = format!(
            "Allow GUI-Actor on this PC to search for “{}” in {} for possible repeated clicks? \
             No network. Capturing and repeating input require separate approval.",
            request.description, request.app
        );
        self.confirmation(
            task,
            Approval::Locator(Stage::Watch(Box::new(Step::Process(request)))),
            question,
        )
    }

    fn ready_to_watch(&self, cancel: &AtomicBool, until: Instant) -> bool {
        self.watching_allowed() && !interrupted(cancel) && input_monitor::armed() && Instant::now() < until
    }

    fn watch_focus(&self, cancel: &Arc<AtomicBool>, until: Instant) -> Result<(), &'static str> {
        #[cfg(test)]
        if self.locator_fixture.is_some() {
            return self.ready_to_watch(cancel, until).then_some(()).ok_or(INTERRUPTED);
        }
        Desktop::wait_for_bar(cancel)?;
        self.ready_to_watch(cancel, until).then_some(()).ok_or(INTERRUPTED)
    }

    fn acquire_watch(
        &self,
        request: &Request,
        limits: local::WatchLimits,
        search: &mut local::Search,
        cancel: &Arc<AtomicBool>,
        until: Instant,
    ) -> Result<Watch, &'static str> {
        self.watch_focus(cancel, until)?;
        #[cfg(test)]
        if self.locator_fixture.is_some() {
            return Ok(Watch::fixture(&request.app));
        }
        Desktop::with_door(&self.invocation.cwd, Door::Closed).watch_candidate(
            &request.app,
            limits.region,
            cancel,
            until,
            |image| search.position(request, image, cancel, until),
        )
    }

    pub(super) fn watch_command(
        &mut self,
        mut task: Task,
        step: Step,
        issued: Instant,
        deadline: Instant,
        cancel: &Arc<AtomicBool>,
    ) {
        if !self.ready_to_watch(cancel, deadline) {
            self.end(&mut task, INTERRUPTED);
            return;
        }
        let (next, question, until) = match step {
            Step::Process(request) => {
                let question = format!(
                    "Start one mouse-enabled driver and read the foreground window of {} \
                    once for local image and text matching? No clicks yet.",
                    request.app
                );
                (Step::Capture(request), question, deadline)
            }
            Step::Capture(request) => {
                let Some(limits) = request.watch else {
                    self.end(&mut task, RESTRICTED);
                    return;
                };
                let mut search = Box::<local::Search>::default();
                let candidate = match self.acquire_watch(&request, limits, &mut search, cancel, deadline) {
                    Ok(candidate) => candidate,
                    Err(reason) => {
                        self.end(&mut task, reason);
                        return;
                    }
                };
                let scope = match limits.region {
                    Some(area) => format!("changing matches inside image region {area:?}"),
                    None if candidate.text().is_some() => "this control with matching text and appearance".into(),
                    None => "this control with matching appearance".into(),
                };
                let question = format!(
                    "Allow repeated local image and text reads of the same foreground window, \
                    pointer movement and up to {} left clicks within {} seconds on “{}” in {}? Only {}. \
                    The match can be wrong. Stop or take control to cancel.",
                    limits.clicks,
                    limits.seconds,
                    request.description,
                    candidate.label(),
                    scope
                );
                (Step::Repeat(request, candidate, search), question, deadline)
            }
            Step::Repeat(request, mut candidate, mut search) => {
                let Some(limits) = request.watch else {
                    self.end(&mut task, RESTRICTED);
                    return;
                };
                let until = deadline.min(Instant::now() + Duration::from_secs(u64::from(limits.seconds)));
                if self
                    .watch_focus(cancel, until)
                    .and_then(|()| candidate.approve(limits.clicks, until))
                    .is_err()
                {
                    self.end(&mut task, INTERRUPTED);
                    return;
                }
                while task.steps < limits.clicks as usize {
                    if Instant::now() >= until {
                        break;
                    }
                    if !self.ready_to_watch(cancel, until) {
                        self.end(&mut task, INTERRUPTED);
                        return;
                    }
                    // Only while this click is under way does the bar let it pass.
                    let Ok(aside) = self.borrow(&task, &json!({"kind":"click"}), cancel) else {
                        self.end(&mut task, INTERRUPTED);
                        return;
                    };
                    let clicked =
                        candidate.click(cancel, until, |image| search.position(&request, image, cancel, until));
                    drop(aside);
                    if clicked.is_err() {
                        let reason = format!(
                            "Stopped after {} confirmed clicks. A match or dispatch could not be verified. \
                            Check the window before continuing. No retry.",
                            task.steps
                        );
                        self.end(&mut task, &reason);
                        return;
                    }
                    task.steps += 1;
                    if task.steps < limits.clicks as usize {
                        let next = until.min(Instant::now() + Duration::from_millis(200));
                        // The person may speak between two clicks. The time
                        // limit goes on, so the wait is bounded by it.
                        while Instant::now() < next || (!self.controls.free() && Instant::now() < until) {
                            if interrupted(cancel) || !input_monitor::armed() {
                                self.end(&mut task, INTERRUPTED);
                                return;
                            }
                            std::thread::sleep(
                                next.saturating_duration_since(Instant::now())
                                    .clamp(Duration::from_millis(1), Duration::from_millis(20)),
                            );
                        }
                    }
                }
                drop(candidate);
                if interrupted(cancel) || !input_monitor::armed() || task.steps == 0 {
                    self.end(&mut task, INTERRUPTED);
                } else {
                    let summary = format!(
                        "Dispatched {} left clicks. Check the window to verify the effect.",
                        task.steps
                    );
                    self.done(&mut task, &summary);
                }
                return;
            }
        };
        if !self.ready_to_watch(cancel, until) {
            self.end(&mut task, INTERRUPTED);
            return;
        }
        task.route = Route::Locator(Some(until));
        if self.confirmation(&mut task, Approval::Locator(Stage::Watch(Box::new(next))), question) {
            task.keep_deadline(issued);
            self.task = Some(task);
        }
    }
}
