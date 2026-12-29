//! The driver of a task that has begun, on its way before its first step asks
//! for it. It learns nothing: it is asked only what it can do. A list, a title
//! or a picture still waits for the yes that it needs.
use super::{check_cancel, Access, Driver, Result, UNAVAILABLE};
use crate::{accessibility::Door, native_agent::input_monitor};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

pub(in crate::native_agent::desktop) struct Spare {
    access: Access,
    began: Instant,
    unwanted: Arc<AtomicBool>,
    ready: Receiver<Result<Driver>>,
}

impl Spare {
    /// None if there is no thread for it. The first step then starts a driver as it always could.
    pub(in crate::native_agent::desktop) fn begin(exe: PathBuf, access: Access, door: Door) -> Option<Self> {
        let unwanted = Arc::new(AtomicBool::new(false));
        let (tx, ready) = mpsc::sync_channel(1);
        let cancel = unwanted.clone();
        #[cfg(test)]
        let counted = super::tally::here();
        thread::Builder::new()
            .name("desktop-driver-start".into())
            .spawn(move || {
                #[cfg(test)]
                super::tally::join(counted);
                // Nobody may want it any more. It ends here then, with its process.
                let _ = tx.send(access.start(&exe, &cancel, door));
            })
            .ok()?;
        Some(Self {
            access,
            began: Instant::now(),
            unwanted,
            ready,
        })
    }

    pub(in crate::native_agent::desktop) fn began(&self) -> Instant {
        self.began
    }

    pub(in crate::native_agent::desktop) fn is_for(&self, access: Access) -> bool {
        self.access == access
    }

    /// Waits until it is up. A stop or a touch ends the wait and the driver, as it ends one that starts now.
    pub(in crate::native_agent::desktop) fn take(self, cancelled: &AtomicBool) -> Result<Driver> {
        loop {
            check_cancel(cancelled)?;
            input_monitor::before_dispatch()?;
            match self.ready.recv_timeout(Duration::from_millis(15)) {
                Ok(driver) => return driver,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(UNAVAILABLE),
            }
        }
    }
}

impl Drop for Spare {
    fn drop(&mut self) {
        self.unwanted.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{joined, tally};
    use super::*;
    use crate::native_agent::desktop::{Desktop, Side, RESTARTING};
    use crate::native_agent::input_monitor::arm_for_test;

    struct Counted(tally::Shared);

    impl Counted {
        fn begin() -> Self {
            arm_for_test();
            Self(tally::begin())
        }

        /// The driver that was started ahead, once it is up.
        fn up(&self) -> u32 {
            let end = Instant::now() + Duration::from_secs(20);
            while self.0.lock().unwrap().got == 0 {
                assert!(Instant::now() < end, "no driver came up");
                thread::sleep(Duration::from_millis(5));
            }
            self.0.lock().unwrap().last()
        }

        fn starts(&self) -> usize {
            self.0.lock().unwrap().starts()
        }
    }

    impl Drop for Counted {
        fn drop(&mut self) {
            tally::join(None);
        }
    }

    fn warm(side: Side) -> Desktop {
        let mut desktop = None;
        Desktop::warm(&mut desktop, Door::Open, side);
        desktop.expect("a driver on its way")
    }

    #[test]
    fn one_that_nobody_used_is_no_start_and_leaves_nothing() {
        let counted = Counted::begin();
        let mut desktop = warm(Side::Front);
        let first = counted.up();
        assert!(!desktop.connected() && desktop.spare_since().is_some());
        desktop.end_spare();
        assert!(joined::ended(first) && desktop.spare_since().is_none());
        // The next one may come at once, and it is the driver of the first step.
        let mut desktop = Some(desktop);
        Desktop::warm(&mut desktop, Door::Open, Side::Front);
        Desktop::warm(&mut desktop, Door::Open, Side::Front);
        let mut desktop = desktop.unwrap();
        assert!(desktop.connect(&Arc::default()).is_ok());
        assert!(desktop.connected() && desktop.spare_since().is_none());
        assert_eq!(counted.starts(), 2);
        assert_eq!(counted.0.lock().unwrap().lines[2..], ["start foreground", "hello"]);
    }

    #[test]
    fn the_names_come_over_the_driver_that_the_task_keeps() {
        for side in [Side::Front, Side::Covered, Side::Direct] {
            let counted = Counted::begin();
            let mut desktop = warm(side);
            let names = desktop.names_at_start(side, false, &Arc::default());
            assert!(names.is_ok(), "{side:?}: {names:?}");
            assert!(desktop.connected() && counted.starts() == 1);
            // Only a task that starts does without a name that takes long.
            let asked = || ["names", "list"].map(|line| counted.0.lock().unwrap().count(line));
            assert_eq!(asked(), [1, 0]);
            assert!(desktop.app_names(side, &Arc::default()).is_ok());
            assert_eq!((asked(), counted.starts()), ([1, 1], 1));
            // Its worker has one place for as long as it lives. A driver for another one is no use to it.
            let other = if side == Side::Front { Side::Direct } else { Side::Front };
            let mut desktop = warm(side);
            assert!(desktop.names_at_start(other, false, &Arc::default()).is_ok());
            assert!(desktop.driver.unwrap().access == other.access());
        }
    }

    #[test]
    fn one_that_crashed_counts_like_any_other() {
        let counted = Counted::begin();
        let mut desktop = Some(warm(Side::Front));
        joined::end(counted.up());
        let kept = desktop.as_mut().unwrap();
        assert!(kept.names_at_start(Side::Front, false, &Arc::default()).is_err());
        assert_eq!(kept.connect(&Arc::default()).err(), Some(RESTARTING));
        // Nobody starts one ahead either while the next step would be refused.
        Desktop::warm(&mut desktop, Door::Open, Side::Front);
        assert_eq!(counted.starts(), 1);
        assert_eq!(desktop.unwrap().connect(&Arc::default()).err(), Some(RESTARTING));
    }

    /// Nobody asks it for anything while the model thinks, so nobody hears that it is gone.
    #[test]
    fn one_that_crashed_between_two_steps_did_not_end_well() {
        let ends: [fn(&mut Desktop); 3] = [Desktop::rest, Desktop::step_aside, Desktop::linger];
        for end in ends {
            let counted = Counted::begin();
            let mut desktop = warm(Side::Front);
            assert!(desktop.connect(&Arc::default()).is_ok());
            let driver = counted.up();
            joined::end(driver);
            assert!(joined::ended(driver));
            end(&mut desktop);
            assert_eq!(desktop.connect(&Arc::default()).err(), Some(RESTARTING));
            assert_eq!(counted.starts(), 1);
        }
    }

    /// The wait after a failure counts from the first start, as if one driver had done all the tasks.
    #[test]
    fn the_end_of_a_task_neither_adds_a_wait_nor_takes_one_away() {
        let counted = Counted::begin();
        let mut desktop = Some(warm(Side::Front));
        assert!(desktop.as_mut().unwrap().connect(&Arc::default()).is_ok());
        for crash in [false, true] {
            desktop.as_mut().unwrap().rest();
            assert!(counted.0.lock().unwrap().all_ended());
            // The next task has its driver at once.
            Desktop::warm(&mut desktop, Door::Open, Side::Front);
            let desktop = desktop.as_mut().unwrap();
            assert!(desktop.connect(&Arc::default()).is_ok());
            if crash {
                let last = counted.0.lock().unwrap().last();
                joined::end(last);
                assert!(desktop.names_at_start(Side::Front, false, &Arc::default()).is_err());
                assert_eq!(desktop.connect(&Arc::default()).err(), Some(RESTARTING));
            }
        }
        assert_eq!(counted.starts(), 3);
    }

    #[test]
    fn names_that_somebody_stopped_cost_no_wait() {
        let _counted = Counted::begin();
        let mut desktop = warm(Side::Front);
        assert!(desktop.connect(&Arc::default()).is_ok());
        let stop = Arc::new(AtomicBool::new(true));
        assert!(desktop.names_at_start(Side::Front, false, &stop).is_err() && !desktop.connected());
        assert!(desktop.connect(&Arc::default()).is_ok());
    }

    #[test]
    fn a_stop_while_it_starts_waits_for_nothing() {
        let counted = Counted::begin();
        let mut desktop = warm(Side::Front);
        let stop = Arc::new(AtomicBool::new(false));
        let pressed = stop.clone();
        let person = thread::spawn(move || {
            thread::sleep(Duration::from_millis(1));
            pressed.store(true, Ordering::Release);
            Instant::now()
        });
        assert!(desktop.connect(&stop).is_err());
        let waited = person.join().unwrap().elapsed();
        assert!(waited < Duration::from_millis(100), "{waited:?}");
        // It was asked for nothing, so no driver failed and the next task has one at once.
        assert!(desktop.connect(&Arc::default()).is_ok());
        drop(desktop);
        assert!(counted.0.lock().unwrap().all_ended());
    }
}
