//! One deadline for the current prompt, driven by the worker mailbox. An
//! unanswered question cannot keep a task busy forever.
use super::*;

pub(super) const LIFETIME: Duration = Duration::from_secs(600);
const EXPIRED_PROMPT: &str = "Approval expired. Check the window before starting a new task.";

impl Task {
    /// A person's time is not the task's time. The planner's clock stands still until it works again.
    pub(super) fn hold(&mut self) {
        if let Route::Model(planner) = &mut self.route {
            planner.hold();
        }
    }

    fn approval_deadline(&self) -> Option<Instant> {
        let issued = self.waiting.as_ref()?.issued;
        let until = issued.checked_add(LIFETIME).unwrap_or(issued);
        Some(match &self.route {
            #[cfg(all(windows, feature = "native-runtime"))]
            Route::Locator(Some(limit)) => until.min(*limit),
            _ => until,
        })
    }
}

impl<F: Fn(String)> Engine<F> {
    pub(in crate::native_agent) fn approval_timeout(&self) -> Option<Duration> {
        let until = self.task.as_ref()?.approval_deadline()?;
        Some(until.saturating_duration_since(Instant::now()))
    }

    pub(in crate::native_agent) fn expire_approval(&mut self, now: Instant) {
        let Some(until) = self.task.as_ref().and_then(Task::approval_deadline) else {
            return;
        };
        if now < until {
            return;
        }
        self.controls.drop_question();
        let mut task = self.task.take().unwrap();
        if task.drive() {
            // A Drive approval belongs to one pending step. Discard its
            // observation and reply once without terminating the MCP session.
            self.simple(&task, "thinking");
            self.clear(&mut task, "not_run", "Approval was skipped or expired.");
            self.task = Some(task);
            return;
        }
        if task.walk.is_some() {
            // The guide itself is done. Without an answer nothing looks.
            task.waiting = None;
            self.end_walk(&mut task);
            return;
        }
        #[cfg(all(windows, feature = "native-runtime"))]
        if self.policy_image() {
            self.close_policy();
        }
        self.end(&mut task, EXPIRED_PROMPT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn local() -> Invocation {
        Invocation {
            program: Default::default(),
            cwd: Default::default(),
            args: vec!["--native-agent".into(), "--local-visual".into()],
            env: vec![
                ("VAYUN_PROVIDER".into(), "ollama".into()),
                ("VAYUN_MODEL".into(), "offline-check".into()),
            ],
        }
    }

    fn waiting(config: Invocation, events: &RefCell<Vec<Value>>) -> Engine<impl Fn(String) + '_> {
        let _monitor = input_monitor::Monitor::new(&config);
        let mut engine = Engine::new(config, move |line| {
            events.borrow_mut().push(serde_json::from_str(&line).unwrap());
        });
        engine.scrubber = std::sync::LazyLock::new(Scrubber::fixture);
        engine
    }

    fn start() -> Value {
        json!({"dir":"command","type":"start","task":"timer","text":"Check Notes",
            "mode":"act","ui":["confirm_picture"]})
    }

    #[test]
    fn an_unanswered_model_prompt_expires_once_even_if_a_late_allow_arrives() {
        let events = RefCell::default();
        let mut engine = waiting(local(), &events);
        let token = Arc::new(AtomicBool::new(false));
        engine.begin(start(), &token);
        let ask = events.take().pop().unwrap();
        assert_eq!(ask["type"], "confirm");
        let until = engine.task.as_ref().unwrap().waiting.as_ref().unwrap().issued + LIFETIME;
        engine.expire_approval(until - Duration::from_nanos(1));
        assert!(events.take().is_empty() && engine.approval_timeout().is_some());
        engine.expire_approval(until);
        let expired = events.take();
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0]["type"], "failed");
        assert_eq!(expired[0]["reason"], EXPIRED_PROMPT);
        assert!(engine.task.is_none() && engine.approval_timeout().is_none());
        engine.expire_approval(until + Duration::from_secs(1));
        engine.accept(
            json!({"dir":"command","type":"answer","task":"timer","id":ask["id"],"allow":true}),
            &token,
        );
        assert!(engine.desktop.is_none() && events.take().is_empty());
    }

    #[test]
    fn drive_expiry_replies_once_and_waits_for_a_new_step() {
        let events = RefCell::default();
        let mut config = local();
        config.args.truncate(1);
        config.env.clear();
        let mut engine = waiting(config, &events);
        let token = Arc::new(AtomicBool::new(false));
        engine.begin(json!({"type":"drive","task":"d","mode":"act"}), &token);
        engine.accept(
            json!({"type":"step","task":"d","id":"r","code":"computer.read()"}),
            &token,
        );
        let ask = events.take().pop().unwrap();
        assert_eq!(ask["type"], "confirm");
        let until = engine.task.as_ref().unwrap().approval_deadline().unwrap();
        engine.expire_approval(until);
        let trace = events.take();
        assert_eq!(trace.len(), 2);
        assert_eq!(trace[0]["type"], "thinking");
        assert_eq!(trace[1]["id"], "r");
        assert_eq!(trace[1]["outcome"], "not_run");
        assert_eq!(trace[1]["content"], json!([]));
        assert!(engine.task.as_ref().unwrap().waiting.is_none());
        assert!(engine.approval_timeout().is_none());
        engine.expire_approval(until);
        engine.accept(json!({"type":"answer","task":"d","id":ask["id"],"allow":true}), &token);
        assert!(engine.desktop.is_none() && events.take().is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn a_pending_local_check_expires_by_its_own_lifetime_and_leaves_the_planner_its_time() {
        let events = RefCell::default();
        let mut engine = waiting(local(), &events);
        engine.local_bar = Some(Arc::new(|_| false));
        let token = Arc::new(AtomicBool::new(false));
        engine.begin(start(), &token);
        let mut task = engine.task.take().unwrap();
        task.waiting.take().unwrap();
        let (planner, read) = Planner::fixture_bar_plan(&engine.invocation, "Notes");
        let ends = planner.deadline();
        task.route = Route::Model(Box::new(planner));
        assert!(engine.planned(&mut task, Ok(read), &token));
        assert!(task.checking_plan());
        let until = task.waiting.as_ref().unwrap().issued + LIFETIME;
        assert_eq!(task.approval_deadline(), Some(until));
        // Waiting for the person neither ends the task early nor adds time to it.
        assert!(until < ends);
        engine.task = Some(task);
        assert_eq!(events.take().last().unwrap()["type"], "confirm");
        engine.expire_approval(until);
        assert_eq!(events.take().last().unwrap()["type"], "failed");
        assert!(engine.desktop.is_none() && engine.task.is_none() && engine.plan_timeout().is_none());
    }
}
