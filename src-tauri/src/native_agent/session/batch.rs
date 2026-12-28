//! Local OCR and pixel checks for a visual plan. Each read requires an
//! independent approval and never submits its text or image to a model.
use super::*;

impl Task {
    pub(super) fn checking_plan(&self) -> bool {
        matches!(&self.route, Route::Model(planner) if planner.checking_plan())
    }

    pub(super) fn plan_delay(&self) -> Option<(Instant, &Arc<AtomicBool>)> {
        match &self.route {
            Route::Model(planner) => planner.plan_delay(),
            _ => None,
        }
    }
}

pub(super) fn question(task: &Task, data: &Value, code: &str, location: &str, sensitive: bool) -> Option<String> {
    let Route::Model(planner) = &task.route else {
        return None;
    };
    let app = data["app"].as_str()?;
    match planner.pending_risk() {
        None if planner.plan_delay().is_none()
            && data["kind"] == READ
            && data["view"] == "tree"
            && data["full"] == true =>
        {
            let reason = if planner.needs_origin() {
                "check the proposed plan targets and starting state"
            } else if planner.after_wait() {
                "check for the expected change after waiting"
            } else {
                "verify the last input"
            };
            let pixels = if planner.reads_region() {
                " Use up to 25 × 25 pixels around each action point for a local before-and-after comparison."
            } else {
                ""
            };
            Some(format!("Capture the foreground window of {app} once and read visible text on this PC to {reason}?{pixels} This check sends no image or recognized text to the model."))
        }
        Some(risky) if data.get("element").is_some() && !location.is_empty() && data["kind"] != READ => {
            let (keys, notes) = super::reach::details(data);
            let warning = caution(None, code, sensitive || risky || keys);
            let reason = planner.pending_reason();
            let plan = if planner.elsewhere() { "checked" } else { "local" };
            Some(format!(
                "{warning}{reason}Allow this one action in the {plan} plan on the observed window? {code}{location}{notes}"
            ))
        }
        _ => None,
    }
}

impl<F: Fn(String)> Engine<F> {
    // The existing mailbox and input monitor drive the clock. No separate
    // thread, capture, or timer message can outlive the owning task.
    pub(in crate::native_agent) fn plan_timeout(&self) -> Option<Duration> {
        let (until, owner) = self.task.as_ref()?.plan_delay()?;
        // A queued control owns a latched token. Do not spin on a past deadline.
        // While someone holds the task, letting go wakes the worker.
        (!owner.load(Ordering::Acquire) && self.controls.free())
            .then(|| until.saturating_duration_since(Instant::now()))
    }

    pub(in crate::native_agent) fn advance_plan(&mut self, now: Instant) {
        let Some((until, owner)) = self.task.as_ref().and_then(Task::plan_delay) else {
            return;
        };
        if now < until || owner.load(Ordering::Acquire) || !self.controls.free() {
            return;
        }
        let owner = owner.clone();
        if input_monitor::interrupted() {
            self.pause_for_input();
            return;
        }
        let mut task = self.task.take().unwrap();
        if !self.bar_plans(&task) || !input_monitor::armed() || task.waiting.is_some() {
            self.end(&mut task, INTERRUPTED);
            return;
        }
        let Route::Model(planner) = &mut task.route else {
            unreachable!()
        };
        // Once the timer is consumed there must be either an outstanding
        // question or a terminal outcome. An interrupt between the last
        // tick and offer must not leave a task with neither.
        let keep = match planner.finish_wait(now) {
            Ok(Turn::Action(read)) => self.offer(&mut task, None, None, read, &owner),
            Ok(_) => self.refuse(&mut task, None, INVALID),
            Err(reason) => self.refuse(&mut task, None, reason),
        };
        if keep {
            self.task = Some(task);
        }
    }

    pub(super) fn bar_plans(&self, task: &Task) -> bool {
        let authorized = if self.visual_handoff {
            #[cfg(all(windows, feature = "native-runtime"))]
            if self.voice.active() {
                return false;
            }
            self.local_bar.is_none()
                && self.captures.is_none()
                && !self.dry_handoff
                && task.notes.is_none()
                && super::super::visual_handoff_profile(&self.invocation)
                && match &task.route {
                    Route::PlannerConsent(_, None) => true,
                    Route::Model(planner) => !planner.has_recap(),
                    _ => false,
                }
        } else if self.one_app.is_some() || self.background_planner() {
            // A plan is checked on the front window, and no plan is offered for one picked app.
            false
        } else if self.cloud.is_some() && self.local_bar.is_none() {
            // An MCP task with a hosted model. Its question allows no notes and no earlier request.
            #[cfg(all(windows, feature = "native-runtime"))]
            if self.voice.active() {
                return false;
            }
            !self.dry_handoff && task.notes.is_none()
        } else {
            self.local_bar.is_some()
        };
        cfg!(windows)
            && authorized
            && self.shows(task)
            && !self.background_planner()
            && !self.private_bar()
            && !self.classic
            && !self.private
            && !self.fake
            && !self.scoped_drive
            && task.mode == "act"
            && !task.paused
    }

    // Only called from execute after a fresh approval, budget and input
    // checks. Consume exactly one observed frame. No polling or retries.
    pub(super) fn local_check(&mut self, task: &mut Task, data: &Value, cancelled: &Arc<AtomicBool>) -> bool {
        let Route::Model(planner) = &mut task.route else {
            return self.refuse(task, None, RESTRICTED);
        };
        let Some(desktop) = self.desktop.as_mut() else {
            return self.refuse(task, None, EXPIRED);
        };
        let result = (|| {
            if data["kind"] != READ
                || data["view"] != "tree"
                || data["full"] != true
                || planner.pending_risk().is_some()
            {
                return Err(INVALID);
            }
            let app = data["app"].as_str().ok_or(INVALID)?;
            let initial = planner.needs_origin().then(|| desktop.batch_origin(app)).transpose()?;
            let (text, png) = desktop.batch_read(data, cancelled)?;
            if interrupted(cancelled) || !input_monitor::armed() {
                return Err(INTERRUPTED);
            }
            let turn =
                planner.check_observation(&text, initial, cancelled, &png, |action| desktop.batch_point(action))?;
            task.observation = Some((app.to_owned(), Instant::now()));
            Ok(turn)
        })();
        if interrupted(cancelled) {
            return self.interrupted_result(task, None);
        }
        self.planned(task, result, cancelled)
    }
}
