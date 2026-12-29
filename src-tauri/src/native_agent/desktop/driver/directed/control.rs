//! One approved action on a control of a covered window. Windows hands it to
//! the app, so there is no pointer message and no focus change. The window is
//! proved again on both sides, like for a click, but its pixels may differ:
//! the driver compares the control itself.
use super::super::super::{
    elements::{Act, Mark},
    UNANSWERED,
};
use super::super::{
    background,
    elements::{begins, command},
};
use super::*;

pub(in crate::native_agent::desktop::driver) struct Submission {
    observed: Arc<Directed>,
    target: Value,
    operation: String,
}

impl Submission {
    pub(in crate::native_agent::desktop::driver) fn check(&self) -> Result<()> {
        self.observed.check()?;
        self.observed.untouched()
    }
}

pub(super) fn permits(session: &str, method: &str, params: &Value, guard: Option<&WriteGuard>) -> bool {
    match (method, guard) {
        ("begin", None) => begins(session, params),
        ("execute", Some(WriteGuard::Control(sent))) => *params == command(&sent.target, &sent.operation),
        _ => false,
    }
}

impl Directed {
    pub(in crate::native_agent::desktop) fn binding(&self) -> &Value {
        &self.target.binding
    }
}

impl Driver {
    pub(in crate::native_agent::desktop) fn act_directed(
        &mut self,
        mut approved: Directed,
        profile: DirectedProfile,
        pin: Option<&Pin>,
        (mark, act): (&Mark, Act),
        cancel: &Arc<AtomicBool>,
    ) -> Result<(Frame, bool)> {
        approved.check_origin(profile, pin)?;
        approved.beside = input_monitor::lenient();
        if self.access != Access::Directed
            || approved.target.binding["session"] != self.session
            || !input_monitor::armed()
        {
            return Err(DENIED);
        }
        check_cancel(cancel)?;
        approved.check()?;
        let same = |approved: &Directed, driver: &mut Self| {
            let prior: Option<(&background::Target, &BackgroundWindow)> = Some((&approved.target, &approved.window));
            let frame = driver.capture_exact(&approved.app, prior, cancel)?.0;
            frame.image.successor_of(&approved.image).then_some(frame).ok_or(DENIED)
        };
        same(&approved, self)?;
        approved.check()?;
        approved.untouched()?;
        let target = approved.target.binding.clone();
        let observed = Arc::new(approved);
        let guard = |operation: &str| {
            WriteGuard::Control(Submission {
                observed: observed.clone(),
                target: target.clone(),
                operation: operation.to_owned(),
            })
        };
        let before = input_monitor::observed_tick();
        let acted = self.once(&target, mark, act, guard, cancel).map_err(|reason| {
            // Nobody saw what became of a covered window, so the person looks.
            if reason != UNANSWERED {
                return reason;
            }
            self.retired = true;
            UNKNOWN
        })?;
        let person = observed.beside && input_monitor::observed_tick() != before;
        // The app may have come forward by itself. Then this is no background
        // work any more, and the person has to look. If the person changed the
        // window in front, the next capture still has to find this one behind.
        let after = if stayed(acted.front, person) {
            same(&observed, self)
        } else {
            Err(UNKNOWN)
        };
        if after.is_err() {
            self.retired = true;
        }
        after.map(|frame| (frame, acted.confirmed)).map_err(|_| UNKNOWN)
    }
}

/// The driver tells only that the window in front changed, not who did it.
fn stayed(changed: Option<bool>, person: bool) -> bool {
    changed == Some(false) || person
}

#[test]
fn another_window_in_front_is_the_persons_only_if_they_did_something() {
    for changed in [Some(false), Some(true), None] {
        assert!(stayed(changed, true));
        assert_eq!(stayed(changed, false), changed == Some(false));
    }
}
