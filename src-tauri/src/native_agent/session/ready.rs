//! One driver for one task. It is on its way while the person still reads the
//! first question, does every list, look and input of the task, and ends with it.
use super::*;

impl<F: Fn(String)> Engine<F> {
    pub(super) fn side(&self) -> Side {
        let direct = || self.background_read && background_drive::directed(&self.invocation);
        if self.background_planner() || direct() {
            Side::Direct
        } else if self.background_read {
            Side::Covered
        } else {
            Side::Front
        }
    }

    pub(super) fn desktop(&mut self) -> &mut Desktop {
        self.desktop.get_or_insert_with(|| Desktop::with_door(self.door))
    }

    /// For a task that was just taken on. The driver gets no question but what it can do, so this needs no yes.
    pub(super) fn make_ready(&mut self, task: &Task) {
        let uses_one = match &task.route {
            Route::Drive => true,
            // One picture of the window in front has a driver of its own.
            #[cfg(windows)]
            Route::PlannerConsent(..) => !self.current_request(task),
            #[cfg(not(windows))]
            Route::PlannerConsent(..) => true,
            _ => false,
        };
        if uses_one {
            self.start_ahead();
        }
    }

    /// Also for a task that looks again after its driver went: one of the local tools took its place, or the person
    /// waited too long. It is on its way while they read the question about the next look.
    pub(super) fn start_ahead(&mut self) {
        if !self.fake {
            let side = self.side();
            (self.warm)(&mut self.desktop, self.door, side);
        }
    }

    /// The task is over, however it ended.
    pub(super) fn end_driver(&mut self) {
        for desktop in self.desktop.iter_mut().chain(self.takeover.other()) {
            desktop.rest();
        }
    }

    /// The person reads for long. The first step can start a driver itself.
    pub(in crate::native_agent) fn spare_timeout(&self, limit: Duration) -> Option<Duration> {
        let since = self.desktop.as_ref()?.spare_since()?;
        Some(limit.saturating_sub(since.elapsed()))
    }

    pub(in crate::native_agent) fn end_old_spare(&mut self, limit: Duration) {
        if self.spare_timeout(limit).is_some_and(|left| left.is_zero()) {
            self.desktop().end_spare();
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::native_agent::{input_monitor::Monitor, tally};

    fn engine(arg: &str) -> Engine<Box<dyn Fn(String)>> {
        let config = Invocation {
            program: Default::default(),
            cwd: Default::default(),
            args: vec!["--native-agent".into(), arg.into()],
            env: vec![
                ("VAYUN_PROVIDER".into(), "ollama".into()),
                ("VAYUN_MODEL".into(), "offline-check".into()),
            ],
        };
        let mut engine = Engine::new(config, |_| {});
        engine.scrubber = std::sync::LazyLock::new(Scrubber::fixture);
        engine
    }

    fn start() -> Value {
        json!({"dir":"command","type":"start","task":"t","text":"Check Notes","mode":"act","ui":["confirm_picture"]})
    }

    #[test]
    fn an_unused_driver_wakes_its_worker_once_and_counts_as_none() {
        let counted = tally::begin();
        let mut engine = engine("--local-visual");
        let monitor = Monitor::new(&engine.invocation);
        engine.accept(start(), &Arc::default());
        assert!(engine.task.is_some() && !engine.has_driver());
        let minute = Duration::from_secs(60);
        let wake = monitor.timeout(&engine).unwrap();
        assert!(wake <= minute && wake > minute / 2, "{wake:?}");
        // The person still reads. The question stays, and the driver goes.
        engine.end_old_spare(minute);
        assert!(engine.spare_timeout(minute).is_some());
        engine.end_old_spare(Duration::ZERO);
        assert!(engine.spare_timeout(minute).is_none() && engine.task.is_some());
        assert!(monitor.timeout(&engine).unwrap() > minute, "the end of the question");
        tally::join(None);
        assert!(tally::take(&counted).all_ended());
    }

    #[test]
    fn every_end_of_a_task_ends_its_driver() {
        for end in [
            json!({"dir":"command","type":"stop","task":"t"}),
            json!({"dir":"command","type":"private_mode","on":true}),
        ] {
            let counted = tally::begin();
            let mut engine = engine("--local-visual");
            engine.accept(start(), &Arc::default());
            let desktop = engine.desktop.as_mut().unwrap();
            // The first step takes it over.
            input_monitor::arm_for_test();
            assert!(desktop.names_at_start(Side::Front, false, &Arc::default()).is_ok());
            assert!(engine.has_driver());
            engine.accept(end.clone(), &Arc::default());
            assert!(engine.task.is_none() && !engine.has_driver(), "{end}");
            // It worked, so the next task has its driver at once.
            if end["type"] == "stop" {
                engine.accept(start(), &Arc::default());
                assert!(engine.spare_timeout(Duration::MAX).is_some());
            }
            drop(engine);
            tally::join(None);
            assert!(tally::take(&counted).all_ended(), "{end}");
        }
    }
}
