//! The hand comes to rest before a step sends input.
use super::{before_dispatch, ears::quiet, grace, interrupted, lenient, Phase, PHASE};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

/// So long after its last input the hand rests. `Guard::arm` wants the same.
const REST: u32 = 400;
const TURN: Duration = Duration::from_millis(15);

#[cfg(test)]
use super::tests::wait;
#[cfg(not(test))]
use std::thread::sleep as wait;

/// Waits until the hand that allowed the step rests, for no longer than the
/// grace, and takes that as the state to compare with. A hand that goes on is
/// the person at work, and the task pauses.
pub(in crate::native_agent) fn settle(cancelled: &AtomicBool) -> Result<(), &'static str> {
    before_dispatch()?;
    while !lenient() && grace::moving() && !cancelled.load(Ordering::Acquire) {
        let Phase::Armed(last) = PHASE.get() else { break };
        if grace::since(last) >= REST {
            break;
        }
        wait(TURN);
        before_dispatch()?;
    }
    grace::close();
    before_dispatch()?;
    quiet()
}

/// Whether the person's hands may move now without an end to a look at a
/// window. Such a look compares no counter.
pub(in crate::native_agent) fn hands_may_move() -> bool {
    // Follow them first, so that a move since the last look is known.
    let _ = interrupted();
    lenient() || grace::moving()
}
