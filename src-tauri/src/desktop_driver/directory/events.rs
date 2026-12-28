// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/System/Native.cs, Sources/System/NativeWindowEvents.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! Which windows were destroyed while somebody still held on to them. Windows
//! reuses a handle value, so this is the only sign that the same number now
//! means another window of the same process.
use super::system::Hwnd;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard, PoisonError, Weak,
    },
};

type Flags = HashMap<Hwnd, Vec<Weak<AtomicBool>>>;

/// Fed by the observer thread. Holds only windows that are being watched.
#[derive(Default)]
pub(crate) struct Registry {
    active: AtomicBool,
    watched: Mutex<Flags>,
}

impl Registry {
    fn watched(&self) -> MutexGuard<'_, Flags> {
        self.watched.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Without the observer no identity can be confirmed.
    pub(crate) fn set_active(&self, active: bool) {
        self.active.store(active, Ordering::Release);
    }

    pub(crate) fn active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    /// Any window, also a child. Start the watch before reading what the
    /// window is: a window that ends in between is then noticed.
    pub(crate) fn watch(self: &Arc<Self>, window: Hwnd) -> Watch {
        let ended = Arc::new(AtomicBool::new(false));
        self.watched().entry(window).or_default().push(Arc::downgrade(&ended));
        Watch {
            window,
            ended,
            registry: self.clone(),
        }
    }

    /// Called by the event hook. The next window with this number starts fresh.
    pub(crate) fn destroyed(&self, window: Hwnd) {
        let flags = self.watched().remove(&window);
        for ended in flags.iter().flatten().filter_map(Weak::upgrade) {
            ended.store(true, Ordering::Release);
        }
    }
}

/// Remembers one window until it is dropped.
pub(crate) struct Watch {
    window: Hwnd,
    ended: Arc<AtomicBool>,
    registry: Arc<Registry>,
}

impl Watch {
    pub(crate) fn ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }

    /// `false`: a missing event proves nothing.
    pub(crate) fn reliable(&self) -> bool {
        self.registry.active()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let mut watched = self.registry.watched();
        if let Some(flags) = watched.get_mut(&self.window) {
            flags.retain(|flag| flag.upgrade().is_some_and(|flag| !Arc::ptr_eq(&flag, &self.ended)));
            if flags.is_empty() {
                watched.remove(&self.window);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reused_handle_ends_the_old_watch_and_not_the_new_one() {
        let registry = Arc::new(Registry::default());
        let (old, twin) = (registry.watch(Hwnd(7)), registry.watch(Hwnd(7)));
        let other = registry.watch(Hwnd(8));
        registry.destroyed(Hwnd(7));
        assert!(old.ended() && twin.ended() && !other.ended());
        let new = registry.watch(Hwnd(7));
        assert!(!new.ended());
        drop(old);
        registry.destroyed(Hwnd(7));
        assert!(new.ended(), "dropping the old watch must not silence the new one");
    }

    #[test]
    fn nothing_is_kept_for_windows_nobody_watches() {
        let registry = Arc::new(Registry::default());
        registry.destroyed(Hwnd(1));
        assert!(registry.watched().is_empty());
        let (first, second) = (registry.watch(Hwnd(1)), registry.watch(Hwnd(1)));
        drop(first);
        assert_eq!(registry.watched()[&Hwnd(1)].len(), 1);
        drop(second);
        assert!(registry.watched().is_empty());
    }

    #[test]
    fn a_lost_observer_makes_every_watch_unreliable() {
        let registry = Arc::new(Registry::default());
        let watch = registry.watch(Hwnd(1));
        assert!(!watch.reliable());
        registry.set_active(true);
        assert!(watch.reliable());
        registry.set_active(false);
        assert!(!watch.reliable() && !watch.ended());
    }
}
