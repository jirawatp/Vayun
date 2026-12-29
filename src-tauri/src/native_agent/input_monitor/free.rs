//! Whether the person's own mouse and keyboard leave the task alone. The rule of
//! `_hands_pause` in bridge/openskydive_bridge/session.py: they pause it in Act.
//! In Guide and Dry run the hands do the work, and in Background mode the person
//! goes on using the computer, up to a step that takes it over.
use super::takeover::active as taken;
use std::cell::Cell;

thread_local! {
    /// The person's own switch.
    static PAUSING: Cell<bool> = const { Cell::new(true) };
    static FREE: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn hands() -> bool {
    !PAUSING.get() || (FREE.get() && !taken())
}

pub(super) fn switch(pausing: bool) {
    PAUSING.set(pausing);
}

/// The person's switch alone, for the words of a question.
pub(in crate::native_agent) fn pausing() -> bool {
    PAUSING.get()
}

/// Of the task that runs now. The next one says it again.
pub(super) fn task(free: bool) {
    if !free {
        super::takeover::forget();
    }
    FREE.set(free);
}

/// For a look that sends nothing. The task is as before when it is over.
pub(super) fn during<T>(look: impl FnOnce() -> T) -> T {
    let before = FREE.replace(true);
    let done = look();
    FREE.set(before);
    done
}
