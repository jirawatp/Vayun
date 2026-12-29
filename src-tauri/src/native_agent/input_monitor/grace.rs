//! What still belongs to a press that starts, allows or resumes a task: the
//! release of the button, then the pointer on its way off it. The rule and the
//! times of `HandsOff.started` in bridge/openskydive_bridge/hands_off.py. Only
//! input that follows on from the press counts as part of it, each within
//! `CHAIN` of the last one. A press after a gap is the person's own.
//!
//! It is for the pause alone. No input goes out before the hand rests, see
//! `settle`, and from there on every check is exact again.
use std::cell::Cell;

pub(super) const GRACE: i32 = 2000;
pub(super) const CHAIN: i32 = 500;
/// The counter wraps after 49 days. A press from long ago forgives nothing.
const OLD: u32 = 60 * 60 * 1000;

/// In the milliseconds of the desktop's input counter.
#[derive(Clone, Copy)]
struct Press {
    begun: u32,
    /// The latest input taken for it.
    end: u32,
}

thread_local! {
    static PRESS: Cell<Option<Press>> = const { Cell::new(None) };
}

#[cfg(all(windows, not(test)))]
fn clock() -> u32 {
    // SAFETY: a query without arguments. Windows stamps input with this clock.
    unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount() }
}

// Nothing to follow: there is no counter either.
#[cfg(all(not(windows), not(test)))]
fn clock() -> u32 {
    0
}

#[cfg(test)]
use super::tests::clock;

fn after(later: u32, earlier: u32) -> i32 {
    later.wrapping_sub(earlier) as i32
}

pub(super) fn begin() {
    let now = clock();
    PRESS.set(Some(Press { begun: now, end: now }));
}

/// From here on nothing is forgiven.
pub(super) fn close() {
    PRESS.set(None);
}

/// Whether input at this time still is part of the press. Then the next one
/// may follow it.
pub(super) fn follows(last: u32) -> bool {
    let Some(press) = PRESS.get() else { return false };
    if clock().wrapping_sub(press.begun) > OLD || after(last, press.begun) > GRACE || after(last, press.end) > CHAIN {
        return false;
    }
    if after(last, press.end) > 0 {
        PRESS.set(Some(Press { end: last, ..press }));
    }
    true
}

/// The time of the desktop's input counter.
#[cfg(any(windows, test))]
pub(super) fn now() -> u32 {
    clock()
}

/// How long ago this input was, in milliseconds.
#[cfg(any(windows, test))]
pub(super) fn since(last: u32) -> u32 {
    clock().wrapping_sub(last)
}

/// The hand may still move off the button, and that is no touch.
#[cfg(any(windows, test))]
pub(super) fn moving() -> bool {
    PRESS
        .get()
        .is_some_and(|press| since(press.begun) <= GRACE as u32 && since(press.end) <= CHAIN as u32)
}
