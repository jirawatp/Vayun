//! `locate` and `watch_and_click` as a planner proposes them in the middle of
//! a task (jiuwen_local_tools.py). The task keeps its planner, so a pause, a
//! change and a stop work as for any other step. The search, the picture, the
//! answer and the clicks are asked one after the other. A new picture of the
//! same app follows, with a question of its own.
use super::{
    area::Agreement,
    watch::{Halt, Run},
    *,
};
use crate::native_agent::{
    desktop::{Refused, Watch},
    locator::Found,
    planner::tools::{Offer, Proposal},
};

const SECRET: &str = "Not run: its words hold something that must stay on this PC.";
const MOVED: &str = " If the target shows somewhere new each time (a game's moving cell), propose watch_and_click \
                     again with a region around where it shows, rather than clicking it yourself.";

pub(in crate::native_agent::session) struct Step {
    request: Request,
    /// Every question of one proposal ends with the first one.
    until: Option<Instant>,
    stage: Consent,
}

enum Consent {
    Process,
    Capture,
    /// All that goes to the planner.
    Share(String),
    Repeat(Watch, Box<local::Search>),
    Area(Box<Agreement>),
}

impl Step {
    pub(super) fn about(&self) -> QuestionKind {
        match self.stage {
            Consent::Process | Consent::Share(_) => QuestionKind::Share,
            Consent::Capture => QuestionKind::Read,
            Consent::Repeat(..) | Consent::Area(_) => QuestionKind::Input,
        }
    }

    pub(super) fn show(&self, fields: &mut Value) {
        if let Consent::Area(agreement) = &self.stage {
            agreement.show(fields);
        }
    }
}

/// What a test has in place of the model, the driver and the overlay.
#[cfg(test)]
#[derive(Clone, Copy)]
pub(in crate::native_agent::session) struct Fixture {
    pub(in crate::native_agent::session) offer: Offer,
    pub(in crate::native_agent::session) found: fn(&Request, &AtomicBool) -> Result<Found, &'static str>,
    pub(in crate::native_agent::session) area: fn(&Request, &Arc<AtomicBool>) -> Result<Agreement, Refused>,
}

impl<F: Fn(String)> Engine<F> {
    /// The worker the person's own request started, typed or spoken, for a
    /// planner that gets pictures of the window in front. Another agent's task
    /// and a background window have no tools. In Private mode they stay with
    /// the picked app.
    pub(super) fn tools_here(&self) -> bool {
        let hosted = || {
            self.direct_hosted()
                && !self.scoped_drive
                && !self.background_read
                && self.policy.is_none()
                && self.hosted_worker().is_some_and(|worker| {
                    worker.mode == crate::native_agent::hosted::Mode::Act
                        && !worker.origin.remote()
                        && worker.pictures
                        && worker.background.is_none()
                })
        };
        self.planner_locator
            && !self.locator_click
            && !self.locator_watch
            && (self.local_visual_bar() || self.private_visual_bar() || hosted())
    }

    /// A local model that sees only the app picked in Private mode.
    fn private_visual_bar(&self) -> bool {
        self.private_bar()
            && self.private_scope().is_some()
            && self.local_bar.is_some()
            && self.captures.is_none()
            && self.cloud.is_none()
            && self.policy.is_none()
            && !self.fake
            && !self.classic
            && !self.scoped_drive
            && !self.background_read
    }

    /// The planner can only name the app of its picture. This is the session's own check of the picked one.
    fn may_search(&self, request: &Request) -> bool {
        self.tools_here() && self.private_scope().is_none_or(|only| only == request.app) && self.tool_on(request)
    }

    /// Asked once, after the person agreed to the model: the switches and the
    /// files of the local model decide what it hears about.
    pub(in crate::native_agent::session) fn offered_tools(&self, task: &Task) -> Offer {
        if !self.tools_here() || task.mode != "act" || !self.shows(task) {
            return Offer::default();
        }
        #[cfg(test)]
        if let Some(fixture) = self.tool_fixture {
            return fixture.offer;
        }
        if !self.has_files() {
            return Offer::default();
        }
        Offer {
            locate: true,
            watch: local::watch_enabled(),
        }
    }

    fn tool_on(&self, request: &Request) -> bool {
        #[cfg(test)]
        if let Some(fixture) = self.tool_fixture {
            return if request.watch.is_some() {
                fixture.offer.watch
            } else {
                fixture.offer.locate
            };
        }
        if request.watch.is_some() {
            local::watch_enabled()
        } else {
            local::enabled()
        }
    }

    /// The planner's own name, as in the question for each picture.
    fn planner_name(&self) -> Option<String> {
        if self.cloud.is_some() {
            return self.recipient().map(|to| format!("{}{}", to.name, to.link()));
        }
        let (provider, model) = crate::native_agent::visual_model(&self.invocation)?;
        Some(format!("{provider}/{model} on this PC"))
    }

    pub(in crate::native_agent::session) fn begin_tool(
        &mut self,
        task: &mut Task,
        tool: Proposal,
        cancelled: &Arc<AtomicBool>,
    ) -> bool {
        let request = match tool.ask {
            Ok(request) => request,
            Err(why) => return self.tool_answer(task, why, cancelled),
        };
        let kept = |text: &str| self.scrubber.text(text) != text;
        if kept(&request.app) || kept(&request.description) {
            return self.tool_answer(task, SECRET, cancelled);
        }
        let ready = self.may_search(&request) && input_monitor::armed();
        let Some(planner) = self.planner_name().filter(|_| ready) else {
            return self.refuse(task, None, RESTRICTED);
        };
        let (app, target) = (&request.app, &request.description);
        let region = request.region.or(request.watch.and_then(|limits| limits.region));
        let part = region.map_or(String::new(), |[l, t, r, b]| {
            format!(" Only x {l} to {r}, y {t} to {b} of its picture is searched.")
        });
        let question = match request.watch {
            None => format!(
                "{planner} proposes to look for “{target}” in {app}. Allow GUI-Actor on this PC to search for it? No \
                 network. The picture and the answer need separate approval. No input will be sent.{part} It is told \
                 when nothing is found."
            ),
            Some(_) => format!(
                "{planner} proposes to click “{target}” in {app} again and again. Allow GUI-Actor on this PC to search \
                 for it? No network. The picture and the clicks need separate approval.{part} It is told when nothing \
                 can be clicked."
            ),
        };
        let step = Step {
            request,
            until: None,
            stage: Consent::Process,
        };
        self.ask_tool(task, step, question)
    }

    fn ask_tool(&mut self, task: &mut Task, step: Step, question: String) -> bool {
        self.confirmation(task, Approval::Locator(Stage::Tool(Box::new(step))), question)
    }

    /// The person allowed exactly this part.
    pub(in crate::native_agent::session) fn tool_step(
        &mut self,
        task: &mut Task,
        step: Step,
        issued: Instant,
        cancelled: &Arc<AtomicBool>,
    ) -> bool {
        let Step { request, until, stage } = step;
        let until = until.unwrap_or(issued.checked_add(expiry::LIFETIME).unwrap_or(issued));
        let ready = self.may_search(&request) && self.shows(task) && input_monitor::armed();
        if !ready || task.mode != "act" || interrupted(cancelled) {
            return self.cut_short(task, None, cancelled, RESTRICTED);
        }
        let Route::Model(planner) = &mut task.route else {
            return self.refuse(task, None, RESTRICTED);
        };
        if let Err(reason) = planner.check_budget() {
            return self.refuse(task, None, reason);
        }
        // The local model can take minutes, and none of them is the planner's.
        planner.hold();
        if Instant::now() >= until {
            return self.tool_answer(
                task,
                "Not run: the questions about it were open for too long.",
                cancelled,
            );
        }
        self.simple(task, "thinking");
        let app = request.app.clone();
        let next = match (stage, request.watch) {
            (Consent::Process, limits) => {
                let question = if limits.is_some() {
                    format!(
                        "Start one mouse-enabled driver and read the foreground window of {app} once for local image \
                         and text matching? The picture stays on this PC. No clicks yet."
                    )
                } else {
                    format!(
                        "Capture the foreground window of {app} once for this local search? The picture stays on \
                         this PC. No input."
                    )
                };
                Ok((Consent::Capture, question))
            }
            (Consent::Capture, None) => {
                self.tool_shown(task, &format!("Look for “{}”", request.description), &app);
                self.tool_search(task, &request, until, cancelled)
            }
            (Consent::Capture, Some(limits)) => {
                self.tool_shown(task, &format!("Look for “{}”", request.description), &app);
                self.tool_clicks(&request, limits, until, cancelled)
            }
            (Consent::Share(answer), _) => Err(answer),
            (Consent::Repeat(candidate, search), Some(limits)) => {
                self.tool_shown(task, &format!("Click “{}” repeatedly", request.description), &app);
                self.tool_may_click(task);
                let began = Instant::now();
                let run = Run {
                    request: &request,
                    limits,
                    until,
                };
                let (clicks, halt) = self.repeat(task, run, candidate, search, cancelled);
                let why = match halt {
                    Halt::Clicks => "the click limit.",
                    Halt::Time => "the time limit.",
                    Halt::Cut => "the run was paused, or you used the mouse or keyboard.",
                    Halt::Changed => {
                        "the control or its surroundings are not the agreed ones any more, or a click could not be \
                         confirmed."
                    }
                };
                let moved = if matches!(halt, Halt::Changed) { MOVED } else { "" };
                Err(format!(
                    "Clicked “{}” {clicks} times in {:.1} s; stopped: {why}{moved}",
                    request.description,
                    began.elapsed().as_secs_f64()
                ))
            }
            (Consent::Area(agreement), Some(limits)) => {
                self.tool_shown(task, &format!("Click “{}” in an area", request.description), &app);
                self.tool_may_click(task);
                Err(self
                    .run_area(task, &request.description, limits, *agreement, cancelled)
                    .answer)
            }
            (Consent::Repeat(..) | Consent::Area(_), None) => return self.refuse(task, None, RESTRICTED),
        };
        match next {
            Ok(_) if interrupted(cancelled) => self.interrupted_result(task, None),
            Ok((stage, question)) => {
                let step = Step {
                    request,
                    until: Some(until),
                    stage,
                };
                self.ask_tool(task, step, question)
            }
            Err(answer) => self.tool_answer(task, &answer, cancelled),
        }
    }

    fn tool_shown(&mut self, task: &mut Task, title: &str, app: &str) {
        self.invalidate(task);
        // Two drivers at once would be two owners of the same window.
        if let Some(desktop) = &mut self.desktop {
            desktop.step_aside();
        }
        task.steps += 1;
        self.event(task, "step", json!({"title":title,"n":task.steps,"dry":false}));
        task.log.step("locate", None, false);
        self.did(task, title, app);
        input_monitor::begin_step();
    }

    fn tool_may_click(&self, task: &mut Task) {
        task.log.step_is("watch_and_click");
        if let Route::Model(planner) = &mut task.route {
            planner.tool_begins();
        }
    }

    fn tool_search(
        &self,
        task: &Task,
        request: &Request,
        until: Instant,
        cancelled: &Arc<AtomicBool>,
    ) -> Result<(Consent, String), String> {
        let found = self.tool_candidate(request, until, cancelled)?;
        let place = |at, size| match &task.route {
            Route::Model(planner) => planner.place(at, size),
            _ => String::new(),
        };
        let answer = self.scrubber.text(&found.answer(request, place));
        match (found, self.planner_name()) {
            // The text beside the point was read from the window.
            (Found::At { .. }, Some(planner)) => {
                let question = format!("Send this answer to {planner}? {answer} No picture goes with it.");
                Ok((Consent::Share(answer), question))
            }
            _ => Err(answer),
        }
    }

    fn tool_candidate(&self, request: &Request, until: Instant, cancelled: &Arc<AtomicBool>) -> Result<Found, String> {
        #[cfg(test)]
        if let Some(fixture) = self.tool_fixture {
            return (fixture.found)(request, cancelled).map_err(unavailable);
        }
        let mut desktop = Desktop::with_door(&self.invocation.cwd, Door::Closed);
        Desktop::wait_for_bar(cancelled)
            .and_then(|()| desktop.locator_image(&request.app, cancelled))
            .and_then(|image| local::Search::default().candidate(request, image, cancelled, until))
            .map_err(unavailable)
    }

    fn tool_clicks(
        &self,
        request: &Request,
        limits: local::WatchLimits,
        until: Instant,
        cancelled: &Arc<AtomicBool>,
    ) -> Result<(Consent, String), String> {
        let told = |name: String| format!(" {name} is told how many clicks were sent and why they ended.");
        let told = self.planner_name().map(told).unwrap_or_default();
        let mut search = Box::<local::Search>::default();
        if let Some(region) = limits.region {
            let mut agreement = self
                .watch_focus(cancelled, until)
                .map_err(Refused::Task)
                .and_then(|()| self.area_agreement(request, limits, region, search, cancelled, until))
                .map_err(|refused| match refused {
                    Refused::Task(reason) => unavailable(reason),
                    Refused::Answer(answer) => answer,
                })?;
            let question = std::mem::take(&mut agreement.question) + &told;
            return Ok((Consent::Area(Box::new(agreement)), question));
        }
        let candidate = self
            .acquire_watch(request, &mut search, cancelled, until)
            .map_err(unavailable)?;
        let question = self.ask_repeat(request, limits, &candidate) + &told;
        Ok((Consent::Repeat(candidate, search), question))
    }

    /// The planner goes on from this answer and from a new picture of the app.
    fn tool_answer(&mut self, task: &mut Task, answer: &str, cancelled: &Arc<AtomicBool>) -> bool {
        self.invalidate(task);
        let answer = self.scrubber.text(answer);
        let Route::Model(planner) = &mut task.route else {
            return self.refuse(task, None, RESTRICTED);
        };
        if let Err(reason) = planner.tool_ended(&answer) {
            return self.refuse(task, None, reason);
        }
        if interrupted(cancelled) {
            // The pause or the hands that cut it decide what follows.
            return self.interrupted_result(task, None);
        }
        match planner.resume() {
            Ok(next) => self.look_again(task, next, cancelled),
            Err(reason) => self.refuse(task, None, reason),
        }
    }
}

/// A reason of ours, never the text of a window.
fn unavailable(reason: &'static str) -> String {
    if reason.starts_with("Not ") {
        reason.into()
    } else {
        format!("Not available: {reason}")
    }
}
