//! Local OCR reads for a visual plan. They each require an independent
//! operation approval and never submit their text or image to a model.
use super::*;

impl Task {
    pub(super) fn checking_plan(&self) -> bool {
        matches!(&self.route, Route::Model(planner) if planner.checking_plan())
    }
}

pub(super) fn question(task: &Task, data: &Value, code: &str, location: &str, sensitive: bool) -> Option<String> {
    let Route::Model(planner) = &task.route else {
        return None;
    };
    let app = data["app"].as_str()?;
    match planner.pending_risk() {
        None if data["kind"] == READ && data["view"] == "tree" && data["full"] == true => {
            let reason = if planner.needs_origin() {
                "check the proposed plan targets"
            } else {
                "verify the last input"
            };
            Some(format!("Capture the foreground window of {app} once and read visible text on this PC to {reason}? This check sends no image or recognized text to the model."))
        }
        Some(risky) if data.get("element").is_some() && !location.is_empty() && data["kind"] != READ => {
            let warning = caution(None, code, sensitive || risky);
            Some(format!(
                "{warning}Allow this one action in the local plan on the observed window? {code}{location}"
            ))
        }
        _ => None,
    }
}

impl<F: Fn(String)> Engine<F> {
    pub(super) fn bar_plans(&self, task: &Task) -> bool {
        cfg!(windows)
            && self.local_bar.is_some()
            && self.visual()
            && !self.private
            && !self.fake
            && !self.scoped_drive
            && self.cloud.is_none()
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
            let blocks = desktop.perform(data, None, cancelled)?;
            if interrupted(cancelled) || !input_monitor::armed() {
                return Err(INTERRUPTED);
            }
            let [block] = blocks.as_slice() else {
                return Err(EXPIRED);
            };
            if block["type"] != "text" {
                return Err(EXPIRED);
            }
            let turn = planner.local_check(block["text"].as_str().ok_or(EXPIRED)?, initial, cancelled)?;
            task.observation = Some((app.to_owned(), Instant::now()));
            Ok(turn)
        })();
        if interrupted(cancelled) {
            return self.interrupted_result(task, None);
        }
        self.planned(task, result, cancelled)
    }
}
