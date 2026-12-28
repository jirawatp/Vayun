//! Whether the person's own mouse and keyboard leave the task alone. The rule of
//! `_hands_pause` in bridge/openskydive_bridge/session.py: they pause it in Act.
//! In Guide and Dry run the hands do the work, and in Background mode the person
//! goes on using the computer.
use std::cell::Cell;

thread_local! {
    /// The person's own switch.
    static PAUSING: Cell<bool> = const { Cell::new(true) };
    static FREE: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn hands() -> bool {
    !PAUSING.get() || FREE.get()
}

pub(super) fn switch(pausing: bool) {
    PAUSING.set(pausing);
}

/// Of the task that runs now. The next one says it again.
pub(super) fn task(free: bool) {
    FREE.set(free);
}
