//! The terminal watch owns a single driver, approval and verified model.
//! Nothing from the captured window returns to the planner or to the prompt.
//! With a region the question is the one of `area`, with its picture.
use super::*;
use crate::native_agent::desktop::{Refused, Watch};
use std::time::Duration;

pub(in crate::native_agent::session) enum Step {
    Process(Request),
    Capture(Request),
    Repeat(Request, Watch, Box<local::Search>),
    Area(Request, Box<area::Agreement>),
}

/// Why repeated clicks on one control ended.
pub(super) enum Halt {
    Clicks,
    Time,
    /// A stop, a pause or the person's own hands.
    Cut,
    Changed,
}

pub(super) struct Run<'a> {
    pub(super) request: &'a Request,
    pub(super) limits: local::WatchLimits,
    pub(super) until: Instant,
}

/// Characters of the text on the control, in the question.
const LABEL: usize = 80;

/// `text` is what the picture shows on the found control. The local model
/// gives a candidate for everything, so the person has to see which one it is.
fn repeat_question(request: &Request, limits: local::WatchLimits, label: &str, text: Option<&str>) -> String {
    use crate::native_agent::commitment::commits;
    let words = text.map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "));
    let (there, scope) = match &words {
        Some(words) => {
            let mut shown: String = words.chars().take(LABEL).collect();
            if shown.len() < words.len() {
                shown.push('…');
            }
            (
                format!("The picture shows the text “{shown}” there."),
                "this control with matching text and appearance",
            )
        }
        None => (
            "The picture shows no text there.".into(),
            "this control with matching appearance",
        ),
    };
    let warning = if commits(&request.description) || words.is_some_and(|words| commits(&words)) {
        CAUTION
    } else {
        ""
    };
    format!(
        "{warning}Allow repeated local image and text reads of the same foreground window, \
        pointer movement and up to {} left clicks within {} seconds on “{}” in {label}? {there} Only {scope}. \
        The match can be wrong. Stop or take control to cancel.",
        limits.clicks, limits.seconds, request.description,
    )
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

    pub(super) fn ask_repeat(&self, request: &Request, limits: local::WatchLimits, candidate: &Watch) -> String {
        let text = candidate.text().map(|text| self.scrubber.text(text));
        repeat_question(request, limits, &candidate.label(), text.as_deref())
    }

    fn ready_to_watch(&self, cancel: &AtomicBool, until: Instant) -> bool {
        (self.watching_allowed() || self.tools_here())
            && !interrupted(cancel)
            && input_monitor::armed()
            && Instant::now() < until
    }

    pub(super) fn watch_focus(&self, cancel: &Arc<AtomicBool>, until: Instant) -> Result<(), &'static str> {
        self.bar_gone(cancel)?;
        self.ready_to_watch(cancel, until).then_some(()).ok_or(INTERRUPTED)
    }

    pub(super) fn acquire_watch(
        &self,
        request: &Request,
        search: &mut local::Search,
        cancel: &Arc<AtomicBool>,
        until: Instant,
    ) -> Result<Watch, &'static str> {
        self.watch_focus(cancel, until)?;
        #[cfg(test)]
        if self.locator_fixture.is_some() || self.tool_fixture.is_some() {
            return Ok(Watch::fixture(&request.app));
        }
        Desktop::with_door(&self.invocation.cwd, Door::Closed).watch_candidate(&request.app, cancel, until, |image| {
            search.position(request, image, cancel, until)
        })
    }

    /// The person may speak in the middle of a run, and be saying "stop". The
    /// time limit goes on, so this wait ends with it.
    pub(super) fn quiet(&self, cancel: &AtomicBool, until: Instant) -> Result<(), &'static str> {
        while !self.controls.free() {
            if interrupted(cancel) || !input_monitor::armed() || Instant::now() >= until {
                return Err(INTERRUPTED);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }

    /// One yes covers the clicks up to its limits, and nothing after an end.
    pub(super) fn repeat(
        &self,
        task: &Task,
        run: Run,
        mut candidate: Watch,
        mut search: Box<local::Search>,
        cancel: &Arc<AtomicBool>,
    ) -> (u32, Halt) {
        let Run { request, limits, until } = run;
        let until = until.min(Instant::now() + Duration::from_secs(u64::from(limits.seconds)));
        let mut clicks = 0;
        let ready = self.watch_focus(cancel, until);
        if ready.and_then(|()| candidate.approve(limits.clicks, until)).is_err() {
            return (clicks, Halt::Cut);
        }
        while clicks < limits.clicks {
            if Instant::now() >= until {
                return (clicks, Halt::Time);
            }
            if !self.ready_to_watch(cancel, until) {
                return (clicks, Halt::Cut);
            }
            // Only while this click is under way does the bar let it pass.
            let Ok(aside) = self.borrow(task, &json!({"kind":"click"}), cancel) else {
                return (clicks, Halt::Cut);
            };
            let mut spoken = false;
            let clicked = candidate.click(cancel, until, |image| {
                let at = search.position(request, image, cancel, until)?;
                // The search can take seconds. The window is compared again after this wait.
                self.quiet(cancel, until).inspect_err(|_| spoken = true)?;
                Ok(at)
            });
            drop(aside);
            if clicked.is_err() {
                let halt = match spoken {
                    true if Instant::now() >= until => Halt::Time,
                    true => Halt::Cut,
                    false => Halt::Changed,
                };
                return (clicks, halt);
            }
            clicks += 1;
            if clicks < limits.clicks {
                let next = until.min(Instant::now() + Duration::from_millis(200));
                while Instant::now() < next {
                    if interrupted(cancel) || !input_monitor::armed() {
                        return (clicks, Halt::Cut);
                    }
                    std::thread::sleep(
                        next.saturating_duration_since(Instant::now())
                            .clamp(Duration::from_millis(1), Duration::from_millis(20)),
                    );
                }
                if self.quiet(cancel, until).is_err() && Instant::now() < until {
                    return (clicks, Halt::Cut);
                }
            }
        }
        (clicks, Halt::Clicks)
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
                if let Some(region) = limits.region {
                    let offer = self
                        .watch_focus(cancel, deadline)
                        .map_err(Refused::Task)
                        .and_then(|()| self.area_agreement(&request, limits, region, search, cancel, deadline));
                    match offer {
                        Ok(mut agreement) => {
                            let question = std::mem::take(&mut agreement.question);
                            (Step::Area(request, Box::new(agreement)), question, deadline)
                        }
                        Err(refused) => {
                            let reason = match refused {
                                Refused::Task(reason) => reason.to_owned(),
                                Refused::Answer(answer) => answer,
                            };
                            self.end(&mut task, &reason);
                            return;
                        }
                    }
                } else {
                    let candidate = match self.acquire_watch(&request, &mut search, cancel, deadline) {
                        Ok(candidate) => candidate,
                        Err(reason) => {
                            self.end(&mut task, reason);
                            return;
                        }
                    };
                    let question = self.ask_repeat(&request, limits, &candidate);
                    (Step::Repeat(request, candidate, search), question, deadline)
                }
            }
            Step::Repeat(request, candidate, search) => {
                let Some(limits) = request.watch else {
                    self.end(&mut task, RESTRICTED);
                    return;
                };
                let run = Run {
                    request: &request,
                    limits,
                    until: deadline,
                };
                let (clicks, halt) = self.repeat(&task, run, candidate, search, cancel);
                task.steps = clicks as usize;
                match halt {
                    Halt::Changed => {
                        let reason = format!(
                            "Stopped after {clicks} confirmed clicks. A match or dispatch could not be verified. \
                            Check the window before continuing. No retry."
                        );
                        self.end(&mut task, &reason);
                    }
                    Halt::Clicks | Halt::Time if clicks > 0 && input_monitor::armed() && !interrupted(cancel) => {
                        let summary =
                            format!("Dispatched {clicks} left clicks. Check the window to verify the effect.");
                        self.done(&mut task, &summary);
                    }
                    _ => self.end(&mut task, INTERRUPTED),
                }
                return;
            }
            Step::Area(request, agreement) => {
                let Some(limits) = request.watch else {
                    self.end(&mut task, RESTRICTED);
                    return;
                };
                let ran = self.run_area(&task, &request.description, limits, *agreement, cancel);
                task.steps = ran.clicks as usize;
                if ran.complete && !interrupted(cancel) {
                    self.done(&mut task, &ran.answer);
                } else {
                    self.end(&mut task, &ran.answer);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_clicks_say_what_is_on_the_control_and_warn_about_it() {
        let asked = |target: &str, text: Option<&str>| {
            let wish = json!({"app":"Notes","target":target,"max_clicks":2,"max_seconds":10});
            let request = local::parse_watch(&format!("/watch_and_click {wish}")).unwrap();
            let limits = request.watch.unwrap();
            repeat_question(&request, limits, "Notes at image (7, 8), screen (107, 208)", text)
        };
        let plain = asked("the plus button", Some("Add  one"));
        assert!(plain.starts_with("Allow repeated"), "{plain}");
        assert!(plain.contains("up to 2 left clicks within 10 seconds on “the plus button” in Notes at image (7, 8)"));
        assert!(plain.contains("shows the text “Add one” there. Only this control with matching text"));
        assert!(asked("the plus button", None).contains("shows no text there. Only this control with matching app"));
        // The local model found something else, or the wish itself commits.
        for (target, text) in [
            ("the plus button", Some("Delete account")),
            ("the plus button", Some("ชำระเงิน")),
            ("the plus button", Some("Tea $5")),
            ("the Delete button", None),
        ] {
            assert!(asked(target, text).starts_with(CAUTION), "{target} {text:?}");
        }
        let long = asked("the plus button", Some(&"wide ".repeat(100)));
        assert!(long.contains(&format!("“{}…”", "wide ".repeat(16))), "{long}");
    }
}
