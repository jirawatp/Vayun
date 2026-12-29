//! Wakes a wait for a model at the moment its work is cut. The flag alone says so only to the one who looks at it.
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::task::Waker;

// One for each worker that waits for an answer now, so there are few.
static WAITING: Mutex<Vec<(u64, Waker)>> = Mutex::new(Vec::new());

fn waiting() -> MutexGuard<'static, Vec<(u64, Waker)>> {
    WAITING.lock().unwrap_or_else(|e| e.into_inner())
}

/// One wait. It is woken by every cut, also one for another worker, and looks at its own flag then.
pub(in crate::native_agent) struct Alarm(u64);

impl Alarm {
    pub(in crate::native_agent) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    /// Set it before the last look at the flag. Then a cut is seen there, or it wakes the wait.
    pub(in crate::native_agent) fn set(&self, waker: &Waker) {
        let mut waiting = waiting();
        match waiting.iter_mut().find(|(id, _)| *id == self.0) {
            Some((_, kept)) => kept.clone_from(waker),
            None => waiting.push((self.0, waker.clone())),
        }
    }
}

impl Drop for Alarm {
    fn drop(&mut self) {
        waiting().retain(|(id, _)| *id != self.0);
    }
}

/// After the flag is set.
pub(super) fn ring() {
    // Not under the lock: what a waker does is not ours to know.
    let all: Vec<_> = waiting().iter().map(|(_, waker)| waker.clone()).collect();
    all.into_iter().for_each(Waker::wake);
}
