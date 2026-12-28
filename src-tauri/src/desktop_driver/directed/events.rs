// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Runtime/NativeDesktopImpact.cs, Sources/Control/VirtualInput/ForegroundHistory.cs, Sources/Control/VirtualInput/DragCaptureTransfer.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! What Windows reports while we send: who comes to the front, where the
//! focus goes, and which window takes or loses the mouse. From this follows
//! whether a capture is still the one our own press started, and whether the
//! person has begun to use the target.
use super::system::{pressed_on, under_cursor, Point, Win32};
use crate::desktop_driver::directory::{
    events::{Registry, Watch},
    system::Hwnd,
};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

pub(super) const FOREGROUND: u32 = 0x3;
pub(super) const CAPTURE_START: u32 = 0x8;
pub(super) const CAPTURE_END: u32 = 0x9;
pub(super) const FOCUS: u32 = 0x8005;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One stretch of time in which a window held the mouse. The same window can
/// let go and take it again for the person: that is another token.
pub(super) struct Token {
    root: Hwnd,
    /// Only for a token that waits for the first capture of this thread.
    thread: Option<u32>,
    life: Mutex<Life>,
}

struct Life {
    window: Option<(Hwnd, Watch)>,
    ended: bool,
    activated: bool,
}

impl Token {
    pub(super) fn root(&self) -> Hwnd {
        self.root
    }

    pub(super) fn window(&self) -> Option<Hwnd> {
        lock(&self.life).window.as_ref().map(|(window, _)| *window)
    }

    pub(super) fn ended(&self) -> bool {
        lock(&self.life).ended
    }

    /// The target came to the front during this stretch.
    pub(super) fn activated(&self) -> bool {
        lock(&self.life).activated
    }

    /// `current` holds the mouse, but not as part of this stretch.
    pub(super) fn replaced_by(&self, current: Hwnd) -> bool {
        let life = lock(&self.life);
        life.ended
            || !life
                .window
                .as_ref()
                .is_some_and(|(window, watch)| *window == current && !watch.ended())
    }
}

/// A MOVE that starts a drag loop of its own: the control gives the mouse to
/// a hidden window of the same thread and does not return.
struct Transfer {
    source: Hwnd,
    thread: u32,
    released: bool,
    /// Something else happened. Then nothing is certain any more.
    spoiled: bool,
    nested: Option<(Hwnd, Watch)>,
}

impl Transfer {
    fn changed(&mut self, event: u32, window: Hwnd, thread: u32, registry: &Arc<Registry>) {
        if thread != self.thread || self.spoiled {
            return;
        }
        match event {
            CAPTURE_END if !self.released && window == self.source => self.released = true,
            CAPTURE_START if self.released && self.nested.is_none() && window != self.source => {
                self.nested = Some((window, registry.watch(window)));
            }
            _ => self.spoiled = true,
        }
    }
}

/// Which of the three hooks are in place.
#[derive(Clone, Copy, Default)]
pub(super) struct Hooks {
    pub(super) foreground: bool,
    pub(super) focus: bool,
    pub(super) capture: bool,
}

#[derive(Default)]
struct Seen {
    hooks: Hooks,
    front: Option<Hwnd>,
    changes: u64,
    focuses: u64,
    token: Option<Arc<Token>>,
    transfer: Option<Transfer>,
    owner: Weak<Owner>,
    /// Called when the app in front lets go of the mouse.
    released: Option<Box<dyn Fn() + Send>>,
}

pub(super) struct Events {
    registry: Arc<Registry>,
    seen: Mutex<Seen>,
}

impl Events {
    pub(super) fn new(registry: Arc<Registry>) -> Self {
        Self {
            registry,
            seen: Mutex::default(),
        }
    }

    pub(super) fn registry(&self) -> &Arc<Registry> {
        &self.registry
    }

    pub(super) fn set_hooks(&self, hooks: Hooks) {
        lock(&self.seen).hooks = hooks;
    }

    pub(super) fn hooks(&self) -> Hooks {
        lock(&self.seen).hooks
    }

    /// The window in front, and how often a new one came there. An event can
    /// name a window that is only active in its own thread, so the desktop
    /// is asked instead. `None` for the count without the hook.
    pub(super) fn foreground(&self, win: &dyn Win32) -> (Option<Hwnd>, Option<u64>) {
        let current = win.foreground();
        let mut seen = lock(&self.seen);
        if current.is_some() && current != seen.front {
            seen.front = current;
            seen.changes += 1;
        }
        (current, seen.hooks.foreground.then_some(seen.changes))
    }

    /// How often the focus moved within the window in front.
    pub(super) fn focuses(&self) -> Option<u64> {
        let seen = lock(&self.seen);
        seen.hooks.focus.then_some(seen.focuses)
    }

    /// Follows the capture of `window` from now on.
    pub(super) fn follow(&self, win: &dyn Win32, window: Hwnd, root: Hwnd) -> Arc<Token> {
        self.watch(win, Some(window), root, None)
    }

    /// Follows the first capture that a window of `root` on this thread takes.
    pub(super) fn await_capture(&self, win: &dyn Win32, root: Hwnd, thread: u32) -> Arc<Token> {
        self.watch(win, None, root, Some(thread))
    }

    fn watch(&self, win: &dyn Win32, window: Option<Hwnd>, root: Hwnd, thread: Option<u32>) -> Arc<Token> {
        let front = win.foreground() == Some(root);
        let mut seen = lock(&self.seen);
        let token = Arc::new(Token {
            root,
            thread,
            life: Mutex::new(Life {
                window: window.map(|window| (window, self.registry.watch(window))),
                ended: false,
                activated: front || !seen.hooks.foreground,
            }),
        });
        seen.token = Some(token.clone());
        token
    }

    pub(super) fn expect_transfer(&self, source: Hwnd, thread: u32) {
        lock(&self.seen).transfer = Some(Transfer {
            source,
            thread,
            released: false,
            spoiled: false,
            nested: None,
        });
    }

    pub(super) fn forget_transfer(&self) {
        lock(&self.seen).transfer = None;
    }

    /// `window` got the mouse from our source during the last MOVE, and
    /// nothing else happened on that thread.
    pub(super) fn transferred_to(&self, window: Hwnd) -> bool {
        lock(&self.seen).transfer.as_ref().is_some_and(|transfer| {
            !transfer.spoiled
                && transfer
                    .nested
                    .as_ref()
                    .is_some_and(|(nested, watch)| *nested == window && !watch.ended())
        })
    }

    pub(super) fn on_release(&self, wake: Option<Box<dyn Fn() + Send>>) {
        lock(&self.seen).released = wake;
    }

    /// Forgets everything that belongs to one gesture.
    pub(super) fn end(&self) {
        let mut seen = lock(&self.seen);
        seen.token = None;
        seen.transfer = None;
        seen.released = None;
    }

    /// Called on the thread that listens, for the window itself only.
    pub(super) fn handle(&self, win: &dyn Win32, event: u32, window: Hwnd, thread: u32) {
        match event {
            CAPTURE_START | CAPTURE_END => {
                let mut seen = lock(&self.seen);
                if let Some(transfer) = &mut seen.transfer {
                    transfer.changed(event, window, thread, &self.registry);
                }
                if let Some(token) = &seen.token {
                    let mut life = lock(&token.life);
                    if event == CAPTURE_END {
                        life.ended |= life.window.as_ref().is_some_and(|(held, _)| *held == window);
                    } else if token.thread.is_some_and(|thread| win.owner(window).1 == thread)
                        && life.window.is_none()
                        && !life.activated
                        && !life.ended
                        && win.root(window) == Some(token.root)
                    {
                        life.window = Some((window, self.registry.watch(window)));
                    }
                }
                if event == CAPTURE_END && seen.released.is_some() && win.root(window) == win.foreground() {
                    if let Some(wake) = &seen.released {
                        wake();
                    }
                }
            }
            FOREGROUND => {
                let (front, _) = self.foreground(win);
                if front == Some(window) {
                    if let Some(token) = lock(&self.seen).token.as_ref().filter(|token| token.root == window) {
                        let mut life = lock(&token.life);
                        life.activated |= !life.ended;
                    }
                }
            }
            FOCUS if win.root(window).is_some_and(|root| win.foreground() == Some(root)) => {
                lock(&self.seen).focuses += 1;
            }
            _ => return,
        }
        let owner = lock(&self.seen).owner.upgrade();
        if let Some(owner) = owner {
            owner.update(win);
        }
    }

    /// Watches until the result is dropped, also between two of our steps.
    pub(super) fn own(&self, win: &dyn Win32, root: Hwnd, dragging: bool) -> Arc<Owner> {
        let owner = Arc::new(Owner {
            root,
            dragging,
            state: Mutex::default(),
        });
        lock(&self.seen).owner = Arc::downgrade(&owner);
        owner.update(win);
        owner
    }
}

/// Whether the person has started to use the target. Once seen it stays.
/// That another window came to the front is no sign of it.
pub(super) struct Owner {
    root: Hwnd,
    /// While a button is held, moving the real cursor onto the target is
    /// enough: its next click would meet a window that is being dragged in.
    dragging: bool,
    state: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    activity: Option<u32>,
    cursor: Option<Point>,
    lost: bool,
}

impl Owner {
    fn update(&self, win: &dyn Win32) {
        let pressed = pressed_on(win, self.root);
        let (front, activity, cursor) = (win.foreground(), win.activity(), win.cursor());
        let mut state = lock(&self.state);
        state.lost |= pressed;
        if front == Some(self.root) {
            state.lost |= state.activity.is_some() && activity.is_some() && state.activity != activity;
            state.activity = activity.or(state.activity);
        } else if front.is_some() {
            state.activity = None;
        }
        if self.dragging && cursor.is_some() {
            let moved = state.cursor.is_some() && state.cursor != cursor;
            state.cursor = cursor;
            state.lost |= moved && under_cursor(win, self.root);
        }
    }

    pub(super) fn lost(&self, win: &dyn Win32) -> bool {
        self.update(win);
        lock(&self.state).lost
    }
}

#[cfg(test)]
mod tests {
    use super::{super::fake::Fake, *};

    const APP: Hwnd = Hwnd(1);
    const FIELD: Hwnd = Hwnd(2);
    const HIDDEN: Hwnd = Hwnd(3);
    const FRONT: Hwnd = Hwnd(9);
    const THREAD: u32 = 40;

    fn desk() -> Fake {
        let fake = Fake::new();
        fake.window(APP, 4, [0, 0, 100, 100]);
        fake.child(FIELD, APP, [0, 0, 10, 10]);
        fake.window(HIDDEN, 4, [0, 0, 1, 1]);
        fake.window(FRONT, 5, [200, 200, 500, 500]);
        fake.state().front = Some(FRONT);
        fake
    }

    /// The cases of DragCaptureTransfer in the driver's DirectedInputTests.cs.
    #[test]
    fn a_nested_drag_is_one_release_and_one_capture_on_the_same_thread() {
        type Step = (u32, Hwnd, u32);
        const LET_GO: Step = (CAPTURE_END, FIELD, THREAD);
        const TAKE: Step = (CAPTURE_START, HIDDEN, THREAD);
        const DROP: Step = (CAPTURE_END, HIDDEN, THREAD);
        let cases: [(&[Step], bool); 7] = [
            (&[LET_GO, TAKE], true),
            (&[(CAPTURE_START, HIDDEN, 99), LET_GO, TAKE], true),
            (&[LET_GO, (CAPTURE_START, HIDDEN, 99)], false),
            (&[TAKE], false),
            (&[LET_GO, TAKE, DROP], false),
            (&[LET_GO, TAKE, DROP, TAKE], false),
            (&[LET_GO, (CAPTURE_START, FIELD, THREAD), TAKE], false),
        ];
        for (steps, ours) in cases {
            let fake = desk();
            fake.events().expect_transfer(FIELD, THREAD);
            for (event, window, thread) in steps {
                fake.events().handle(&fake, *event, *window, *thread);
            }
            assert_eq!(fake.events().transferred_to(HIDDEN), ours, "{steps:?}");
            assert!(!fake.events().transferred_to(APP));
            fake.events().forget_transfer();
            assert!(!fake.events().transferred_to(HIDDEN));
        }
        // A window number that is used again is another window.
        let fake = desk();
        fake.events().expect_transfer(FIELD, THREAD);
        fake.events().handle(&fake, CAPTURE_END, FIELD, THREAD);
        fake.events().handle(&fake, CAPTURE_START, HIDDEN, THREAD);
        fake.events().registry().destroyed(HIDDEN);
        assert!(!fake.events().transferred_to(HIDDEN));
    }

    #[test]
    fn a_capture_that_ended_once_is_never_ours_again() {
        let fake = desk();
        let token = fake.events().follow(&fake, FIELD, APP);
        assert!(!token.replaced_by(FIELD) && token.replaced_by(APP));
        fake.capture(THREAD, Some(FIELD));
        assert!(!token.ended());
        fake.capture(THREAD, None);
        fake.capture(THREAD, Some(FIELD));
        assert!(token.ended() && token.replaced_by(FIELD));
    }

    #[test]
    fn only_the_first_capture_of_the_awaited_window_and_thread_counts() {
        let fake = desk();
        let token = fake.events().await_capture(&fake, APP, THREAD);
        assert_eq!(token.window(), None);
        fake.events().handle(&fake, CAPTURE_START, HIDDEN, THREAD);
        fake.events().handle(&fake, CAPTURE_START, FRONT, 50);
        assert_eq!(token.window(), None);
        fake.events().handle(&fake, CAPTURE_START, FIELD, THREAD);
        assert_eq!(token.window(), Some(FIELD));
        fake.events().handle(&fake, CAPTURE_START, APP, THREAD);
        assert_eq!(token.window(), Some(FIELD));
        // After the window came to the front, a capture can be the person's.
        let token = fake.events().await_capture(&fake, APP, THREAD);
        fake.bring_to_front(APP);
        assert!(token.activated());
        fake.events().handle(&fake, CAPTURE_START, FIELD, THREAD);
        assert_eq!(token.window(), None);
    }

    /// ForegroundHistory: the desktop is asked, events only say when.
    #[test]
    fn every_change_of_the_front_window_is_counted_once() {
        let fake = desk();
        let (front, count) = fake.events().foreground(&fake);
        assert_eq!(front, Some(FRONT));
        assert_eq!(fake.events().foreground(&fake).1, count);
        // Only active in its own thread.
        fake.events().handle(&fake, FOREGROUND, APP, THREAD);
        assert_eq!(fake.events().foreground(&fake).1, count);
        fake.bring_to_front(APP);
        fake.bring_to_front(FRONT);
        assert_eq!(
            fake.events().foreground(&fake),
            (Some(FRONT), count.map(|count| count + 2))
        );
        // The focus counts only within the window in front.
        let focuses = fake.events().focuses();
        fake.events().handle(&fake, FOCUS, FIELD, THREAD);
        assert_eq!(fake.events().focuses(), focuses);
        fake.events().handle(&fake, FOCUS, FRONT, 50);
        assert_eq!(fake.events().focuses(), focuses.map(|count| count + 1));
        fake.events().set_hooks(Hooks::default());
        assert_eq!(
            (fake.events().foreground(&fake).1, fake.events().focuses()),
            (None, None)
        );
    }

    #[test]
    fn using_the_target_is_noticed_once_and_for_good() {
        let own = |fake: &Fake, dragging| fake.events().own(fake, APP, dragging);
        // A press on it.
        let fake = desk();
        let owner = own(&fake, false);
        assert!(!owner.lost(&fake));
        fake.state().cursor = Some([50, 50]);
        assert!(!owner.lost(&fake), "a cursor on it is no use yet");
        fake.state().keys.insert(1);
        assert!(owner.lost(&fake));
        fake.state().keys.clear();
        assert!(owner.lost(&fake));
        // During a drag the cursor is enough, once it moves there.
        let fake = desk();
        let owner = own(&fake, true);
        fake.state().cursor = Some([700, 700]);
        assert!(!owner.lost(&fake));
        fake.state().cursor = Some([50, 50]);
        assert!(owner.lost(&fake));
        // In front, then a key.
        let fake = desk();
        let owner = own(&fake, false);
        fake.bring_to_front(APP);
        assert!(!owner.lost(&fake), "it may have done that by itself");
        fake.state().activity = Some(78);
        assert!(owner.lost(&fake));
        // Between two of our steps, seen only by the event.
        let fake = desk();
        let owner = own(&fake, false);
        fake.state().cursor = Some([50, 50]);
        fake.state().keys.insert(2);
        fake.events().handle(&fake, CAPTURE_START, FIELD, THREAD);
        fake.state().keys.clear();
        assert!(owner.lost(&fake));
    }
}
