//! One step of a Background task that takes over the person's mouse and
//! keyboard. For its time, and for a tail after it, their hands pause the task
//! as in Act: `taking_over_now` in bridge/openskydive_bridge/authorizer.py.
use super::{arm, grace, interrupted, lenient, Phase, PHASE};
use std::cell::Cell;

/// `ACTIVE_WITHIN` in hands_off.py: input this recent means someone is there.
const ACTIVE: u32 = 3000;
/// `TAKEOVER_TAIL_S`: input that goes on past the step is seen only then.
const TAIL: u32 = 1500;

#[derive(Clone, Copy)]
enum Taken {
    No,
    Now,
    /// The step ended at this time of the desktop's input counter.
    Until(u32),
}

thread_local! {
    static TAKEN: Cell<Taken> = const { Cell::new(Taken::No) };
}

pub(super) fn active() -> bool {
    match TAKEN.get() {
        Taken::No => false,
        Taken::Now => true,
        Taken::Until(end) if grace::since(end) < TAIL => true,
        Taken::Until(_) => {
            TAKEN.set(Taken::No);
            false
        }
    }
}

/// The task is over, or another one runs.
pub(super) fn forget() {
    TAKEN.set(Taken::No);
}

/// While it lives, the person's hands pause the task.
pub(in crate::native_agent) struct TakeOver(());

/// Called after the yes for the step and before anything of it runs. Someone
/// who is using the mouse or keyboard now goes first: then `interrupted` says
/// so at once, and nothing of the step may run. The press that allowed the
/// step is no use of them. Without effect if the person switched the pause off.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "for the step of Background mode that takes over")
)]
pub(in crate::native_agent) fn take_over() -> TakeOver {
    let free = lenient();
    // Follow the hand up to now, while that still pauses nothing.
    let _ = interrupted();
    TAKEN.set(Taken::Now);
    if free && !lenient() {
        match PHASE.get() {
            Phase::Armed(last) if grace::since(last) < ACTIVE && !grace::follows(last) => {
                PHASE.set(Phase::Interrupted);
            }
            // There was no counter. Now one is needed.
            Phase::Off => arm(true),
            _ => {}
        }
    }
    TakeOver(())
}

impl Drop for TakeOver {
    fn drop(&mut self) {
        TAKEN.set(Taken::Until(grace::now()));
    }
}
