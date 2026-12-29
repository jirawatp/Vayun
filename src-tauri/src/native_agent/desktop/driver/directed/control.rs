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
        self.observed.check()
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
        approved: Directed,
        profile: DirectedProfile,
        pin: Option<&Pin>,
        (mark, act): (&Mark, Act),
        cancel: &Arc<AtomicBool>,
    ) -> Result<(Frame, bool)> {
        approved.check_origin(profile, pin)?;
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
        let target = approved.target.binding.clone();
        let observed = Arc::new(approved);
        let guard = |operation: &str| {
            WriteGuard::Control(Submission {
                observed: observed.clone(),
                target: target.clone(),
                operation: operation.to_owned(),
            })
        };
        let acted = self.once(&target, mark, act, guard, cancel).map_err(|reason| {
            // Nobody saw what became of a covered window, so the person looks.
            if reason != UNANSWERED {
                return reason;
            }
            self.retired = true;
            UNKNOWN
        })?;
        // The app may have come forward by itself. Then this is no background
        // work any more, and the person has to look.
        let after = match acted.front {
            Some(false) => same(&observed, self),
            _ => Err(UNKNOWN),
        };
        if after.is_err() {
            self.retired = true;
        }
        after.map(|frame| (frame, acted.confirmed)).map_err(|_| UNKNOWN)
    }
}
