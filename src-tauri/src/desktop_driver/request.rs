// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Contracts/Wire.cs, Sources/System/Native.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! The clock, deadline and cancel token of one request, and the time of our
//! last accepted input. Every wait goes through here, so Stop wakes it.
use super::wire::{Code, Effect, Failure, Result};
use std::{
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
    },
    time::{Duration, Instant},
};

/// Shared by the thread that reads the pipe and every thread that works on a
/// request. Once set it stays set.
#[derive(Clone, Default)]
pub(crate) struct Cancel(Arc<(Mutex<Signals>, Condvar)>);

#[derive(Default)]
struct Signals {
    set: bool,
    rings: u64,
}

impl Cancel {
    pub(crate) fn set(&self) {
        self.signals().set = true;
        self.0 .1.notify_all();
    }

    pub(crate) fn is_set(&self) -> bool {
        self.signals().set
    }

    fn signals(&self) -> MutexGuard<'_, Signals> {
        self.0 .0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns at once when set, else after `time`.
    fn wait(&self, time: Duration) {
        let _ = self
            .0
             .1
            .wait_timeout_while(self.signals(), time, |now| !now.set)
            .unwrap_or_else(PoisonError::into_inner);
    }

    /// The same, and it also returns once the bell rang more than `heard`
    /// times.
    fn listen(&self, heard: &mut u64, time: Duration) {
        let quiet = |now: &mut Signals| !now.set && now.rings == *heard;
        let (now, _) = self
            .0
             .1
            .wait_timeout_while(self.signals(), time, quiet)
            .unwrap_or_else(PoisonError::into_inner);
        *heard = now.rings;
    }
}

/// Wakes the threads that listen for something other than the stop of this
/// request. It cannot stop the request.
#[derive(Clone)]
pub(crate) struct Bell(Cancel);

impl Bell {
    pub(crate) fn ring(&self) {
        self.0.signals().rings += 1;
        self.0 .0 .1.notify_all();
    }
}

/// Tests replace this, so that a deadline in the middle of a wait needs no
/// real time.
pub(crate) trait Clock: Send + Sync {
    fn now(&self) -> Instant;
    fn wait(&self, cancel: &Cancel, time: Duration);
    /// See `Request::listen`.
    fn listen(&self, cancel: &Cancel, heard: &mut u64, time: Duration);
}

pub(crate) struct System;

impl Clock for System {
    fn now(&self) -> Instant {
        Instant::now()
    }

    /// Windows ends a wait for a signal only with a tick of its clock, up to
    /// 16 ms late. That is too coarse between two typed characters: 200 of
    /// them would not fit in one request. A sleep has a finer timer, so a
    /// short wait sleeps in small parts and looks for the cancel in between.
    fn wait(&self, cancel: &Cancel, time: Duration) {
        const SHORT: Duration = Duration::from_millis(100);
        const PART: Duration = Duration::from_millis(5);
        if time > SHORT {
            return cancel.wait(time);
        }
        let end = Instant::now() + time;
        while !cancel.is_set() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            std::thread::sleep(left.min(PART));
        }
    }

    fn listen(&self, cancel: &Cancel, heard: &mut u64, time: Duration) {
        cancel.listen(heard, time);
    }
}

/// One request while it runs. Clones share the cancel flag and the effect, so
/// a helper thread can hold one. `within` and `until` only shorten the time.
#[derive(Clone)]
pub(crate) struct Request {
    clock: Arc<dyn Clock>,
    cancel: Cancel,
    effect: Arc<AtomicU8>,
    deadline: Instant,
}

impl Request {
    pub(crate) fn new(clock: Arc<dyn Clock>, cancel: Cancel, timeout: Duration) -> Self {
        let deadline = clock.now() + timeout;
        Self {
            clock,
            cancel,
            effect: Arc::default(),
            deadline,
        }
    }

    /// Call it before every step that can wait, and directly before every
    /// step the person can notice.
    pub(crate) fn check(&self) -> Result<()> {
        if self.cancel.is_set() {
            return Err(Failure::new(Code::Cancelled, "request cancelled; no input is replayed"));
        }
        if self.now() >= self.deadline {
            return Err(Failure::new(
                Code::DeadlineExceeded,
                "request deadline exceeded; no input is replayed",
            ));
        }
        Ok(())
    }

    /// The only way to wait for a time. Wakes on cancel and never sleeps past
    /// the deadline. Checks before and after.
    pub(crate) fn wait(&self, time: Duration) -> Result<()> {
        self.check()?;
        self.clock.wait(&self.cancel, time.min(self.remaining()));
        self.check()
    }

    pub(crate) fn bell(&self) -> Bell {
        Bell(self.cancel.clone())
    }

    /// How often the bell rang so far. Ask before the first look at what it
    /// tells about, so that no ring gets lost.
    pub(crate) fn heard(&self) -> u64 {
        self.cancel.signals().rings
    }

    /// As `wait`, but it also ends when the bell rings.
    pub(crate) fn listen(&self, heard: &mut u64, time: Duration) -> Result<()> {
        self.check()?;
        self.clock.listen(&self.cancel, heard, time.min(self.remaining()));
        self.check()
    }

    /// For a thread that only waits for another one of the same request. It
    /// returns when the bell rings, on cancel and at the deadline. The other
    /// one waits on the clock, so this one must not: a test's clock would run
    /// twice as fast.
    pub(crate) fn stand_by(&self, heard: &mut u64) {
        self.cancel.listen(heard, self.remaining());
    }

    pub(crate) fn now(&self) -> Instant {
        self.clock.now()
    }

    pub(crate) fn deadline(&self) -> Instant {
        self.deadline
    }

    pub(crate) fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(self.now())
    }

    /// The same request with an earlier end. Never a later one.
    pub(crate) fn until(&self, end: Instant) -> Self {
        Self {
            deadline: self.deadline.min(end),
            ..self.clone()
        }
    }

    pub(crate) fn within(&self, time: Duration) -> Self {
        self.until(self.now() + time)
    }

    /// Call directly before each call that can reach another program. From
    /// here a failure says "possible" even if the call then sends nothing.
    /// Releases must not use it: they run after cancel and deadline too.
    pub(crate) fn sending(&self) -> Result<()> {
        self.check()?;
        self.raise(Effect::Possible);
        Ok(())
    }

    /// Windows accepted at least one event.
    pub(crate) fn accepted(&self) {
        self.raise(Effect::Partial);
    }

    pub(crate) fn effect(&self) -> Effect {
        match self.effect.load(Ordering::Acquire) {
            0 => Effect::None,
            1 => Effect::Possible,
            _ => Effect::Partial,
        }
    }

    fn raise(&self, effect: Effect) {
        self.effect.fetch_max(effect as u8, Ordering::AcqRel);
    }
}

/// When Windows last accepted input from us. A capture right after it would
/// show the window before the app has drawn the change.
#[derive(Clone, Default)]
pub(crate) struct LastInput(Arc<Mutex<Times>>);

#[derive(Clone, Copy, Default)]
struct Times {
    /// Input that goes to whatever is there, or to a control in it.
    desktop: Option<Instant>,
    /// Messages to one window.
    window: Option<Instant>,
}

/// An input whose effect may not be on the screen yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Settle {
    /// When Windows accepted the last of it.
    pub(crate) input: Instant,
    /// Until then a picture has to wait.
    pub(crate) end: Instant,
    /// Only messages to one window. The wait may end earlier when that window
    /// shows an effect. After any other input it never does.
    pub(crate) directed: bool,
}

impl LastInput {
    const SETTLE: Duration = Duration::from_millis(500);

    fn times(&self) -> MutexGuard<'_, Times> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Call after every accepted event, releases and pointer moves included.
    pub(crate) fn note(&self, request: &Request) {
        let last = &mut self.times().desktop;
        *last = (*last).max(Some(request.now()));
    }

    /// For a release that runs without a request, such as a drop guard.
    pub(crate) fn note_now(&self) {
        let last = &mut self.times().desktop;
        *last = (*last).max(Some(Instant::now()));
    }

    /// As `note`, for a message to one window.
    pub(crate) fn note_message(&self, request: &Request) {
        let last = &mut self.times().window;
        *last = (*last).max(Some(request.now()));
    }

    pub(crate) fn note_message_now(&self) {
        let last = &mut self.times().window;
        *last = (*last).max(Some(Instant::now()));
    }

    /// What there is to wait for now, if anything.
    pub(crate) fn pending(&self, request: &Request) -> Option<Settle> {
        let (now, last) = (request.now(), *self.times());
        let open = |at: Option<Instant>| at.filter(|at| *at + Self::SETTLE > now);
        let input = open(last.desktop.max(last.window))?;
        Some(Settle {
            input,
            end: input + Self::SETTLE,
            directed: open(last.desktop).is_none(),
        })
    }

    /// Waits until our last input is 500 ms old. `true` if there was something
    /// to wait for: the caller then also waits for one composition.
    pub(crate) fn settle(&self, request: &Request) -> Result<bool> {
        request.check()?;
        let Some(Settle { end, .. }) = self.pending(request) else {
            return Ok(false);
        };
        while request.now() < end {
            request.wait(end.saturating_duration_since(request.now()))?;
        }
        Ok(true)
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;

    /// Moves only when somebody waits. What was planned for a moment happens
    /// when the clock reaches it.
    #[derive(Clone)]
    pub(crate) struct Manual(Arc<Mutex<Hands>>);

    struct Hands {
        now: Instant,
        plans: Vec<(Instant, Box<dyn FnOnce() + Send>)>,
        waits: Vec<Duration>,
    }

    impl Manual {
        pub(crate) fn new() -> Self {
            Self(Arc::new(Mutex::new(Hands {
                now: Instant::now(),
                plans: Vec::new(),
                waits: Vec::new(),
            })))
        }

        pub(crate) fn advance(&self, time: Duration) {
            let end = self.now() + time;
            while let Some(plan) = self.next(end) {
                plan();
            }
            let mut hands = self.0.lock().unwrap();
            hands.now = hands.now.max(end);
        }

        /// The first thing planned until `end`, with the clock at its moment.
        fn next(&self, end: Instant) -> Option<Box<dyn FnOnce() + Send>> {
            let mut hands = self.0.lock().unwrap();
            let due = hands.plans.iter().enumerate().filter(|(_, (at, _))| *at <= end);
            let (first, _) = due.min_by_key(|(_, (at, _))| *at)?;
            let (at, plan) = hands.plans.remove(first);
            hands.now = hands.now.max(at);
            Some(plan)
        }

        pub(crate) fn after(&self, time: Duration, plan: impl FnOnce() + Send + 'static) {
            let mut hands = self.0.lock().unwrap();
            let at = hands.now + time;
            hands.plans.push((at, Box::new(plan)));
        }

        pub(crate) fn cancel_after(&self, time: Duration, cancel: &Cancel) {
            let cancel = cancel.clone();
            self.after(time, move || cancel.set());
        }

        pub(crate) fn waits(&self) -> Vec<Duration> {
            self.0.lock().unwrap().waits.clone()
        }

        pub(crate) fn request(&self, timeout: Duration) -> (Request, Cancel) {
            let cancel = Cancel::default();
            (Request::new(Arc::new(self.clone()), cancel.clone(), timeout), cancel)
        }
    }

    impl Clock for Manual {
        fn now(&self) -> Instant {
            self.0.lock().unwrap().now
        }

        fn wait(&self, cancel: &Cancel, time: Duration) {
            self.0.lock().unwrap().waits.push(time);
            if !cancel.is_set() {
                self.advance(time);
            }
        }

        /// Notes the time that passed and not the time that was asked for.
        fn listen(&self, cancel: &Cancel, heard: &mut u64, time: Duration) {
            let start = self.now();
            let quiet = || !cancel.is_set() && cancel.signals().rings == *heard;
            while quiet() {
                let Some(plan) = self.next(start + time) else {
                    self.advance((start + time).saturating_duration_since(self.now()));
                    break;
                };
                plan();
            }
            *heard = cancel.signals().rings;
            let passed = self.now() - start;
            self.0.lock().unwrap().waits.push(passed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn cancel_and_deadline_stop_a_request_and_cancel_wins() {
        let clock = fake::Manual::new();
        let (request, cancel) = clock.request(100 * MS);
        assert!(request.check().is_ok());
        clock.advance(99 * MS);
        assert!(request.check().is_ok());
        clock.advance(MS);
        assert_eq!(request.check().unwrap_err().code, Code::DeadlineExceeded);
        cancel.set();
        assert_eq!(request.check().unwrap_err().code, Code::Cancelled);
    }

    #[test]
    fn a_wait_ends_at_the_deadline_or_at_the_cancel() {
        let clock = fake::Manual::new();
        let (request, _) = clock.request(100 * MS);
        assert_eq!(request.wait(500 * MS).unwrap_err().code, Code::DeadlineExceeded);
        assert_eq!(clock.waits(), [100 * MS]);
        let (request, cancel) = clock.request(1000 * MS);
        clock.cancel_after(20 * MS, &cancel);
        assert_eq!(request.wait(50 * MS).unwrap_err().code, Code::Cancelled);
        assert_eq!(request.wait(50 * MS).unwrap_err().code, Code::Cancelled);
        assert_eq!(clock.waits().len(), 2, "a stopped request does not wait again");
    }

    #[test]
    fn a_real_wait_wakes_on_cancel_from_another_thread() {
        let cancel = Cancel::default();
        let request = Request::new(Arc::new(System), cancel.clone(), Duration::from_secs(60));
        let started = Instant::now();
        let stop = std::thread::spawn(move || {
            std::thread::sleep(20 * MS);
            cancel.set();
        });
        assert_eq!(request.wait(Duration::from_secs(30)).unwrap_err().code, Code::Cancelled);
        assert!(started.elapsed() < Duration::from_secs(10));
        stop.join().unwrap();
    }

    #[test]
    fn a_short_wait_is_never_shorter_than_asked_and_wakes_on_cancel_too() {
        let cancel = Cancel::default();
        let request = Request::new(Arc::new(System), cancel.clone(), Duration::from_secs(60));
        for time in [MS, 10 * MS, 15 * MS] {
            let started = Instant::now();
            request.wait(time).unwrap();
            assert!(started.elapsed() >= time);
        }
        cancel.set();
        let started = Instant::now();
        System.wait(&cancel, 100 * MS);
        assert!(started.elapsed() < 90 * MS);
    }

    #[test]
    fn a_ring_ends_only_a_wait_that_listens_for_it() {
        let clock = fake::Manual::new();
        let (request, cancel) = clock.request(1000 * MS);
        let mut heard = request.heard();
        // Rung before anybody waits: not lost.
        request.bell().ring();
        request.listen(&mut heard, 100 * MS).unwrap();
        assert_eq!(clock.waits(), [Duration::ZERO]);
        let bell = request.bell();
        clock.after(30 * MS, move || bell.ring());
        request.listen(&mut heard, 100 * MS).unwrap();
        request.listen(&mut heard, 100 * MS).unwrap();
        let bell = request.bell();
        clock.after(10 * MS, move || bell.ring());
        request.wait(50 * MS).unwrap();
        assert_eq!(clock.waits()[1..], [30 * MS, 100 * MS, 50 * MS]);
        heard = request.heard();
        clock.cancel_after(20 * MS, &cancel);
        assert_eq!(request.listen(&mut heard, 100 * MS).unwrap_err().code, Code::Cancelled);
        assert_eq!(clock.waits()[4], 20 * MS);
    }

    #[test]
    fn a_real_ring_and_a_real_stop_wake_the_thread_that_listens() {
        for stop in [false, true] {
            let cancel = Cancel::default();
            let request = Request::new(Arc::new(System), cancel.clone(), Duration::from_secs(60));
            let (mut heard, bell, started) = (request.heard(), request.bell(), Instant::now());
            let other = std::thread::spawn(move || {
                std::thread::sleep(20 * MS);
                if stop {
                    cancel.set();
                } else {
                    bell.ring();
                }
            });
            assert_eq!(request.listen(&mut heard, Duration::from_secs(30)).is_err(), stop);
            assert!(started.elapsed() < Duration::from_secs(10));
            other.join().unwrap();
        }
    }

    #[test]
    fn a_limit_shortens_and_shares_the_stop_and_the_effect() {
        let clock = fake::Manual::new();
        let (request, cancel) = clock.request(100 * MS);
        assert_eq!(request.within(500 * MS).deadline(), request.deadline());
        let short = request.within(10 * MS);
        clock.advance(10 * MS);
        assert!(short.check().is_err() && request.check().is_ok());
        assert_eq!(short.effect(), Effect::None);
        request.sending().unwrap();
        assert_eq!(short.effect(), Effect::Possible);
        short.accepted();
        request.sending().unwrap();
        assert_eq!(request.effect(), Effect::Partial, "a later call does not lower it");
        cancel.set();
        assert_eq!(short.check().unwrap_err().code, Code::Cancelled);
    }

    #[test]
    fn nothing_is_marked_as_sent_after_a_stop() {
        let clock = fake::Manual::new();
        let (request, cancel) = clock.request(100 * MS);
        cancel.set();
        assert!(request.sending().is_err());
        assert_eq!(request.effect(), Effect::None);
    }

    #[test]
    fn a_capture_waits_half_a_second_after_our_input_and_not_otherwise() {
        let clock = fake::Manual::new();
        let (request, cancel) = clock.request(5000 * MS);
        let last = LastInput::default();
        assert_eq!(last.settle(&request), Ok(false));
        last.note(&request);
        clock.advance(200 * MS);
        assert_eq!(last.settle(&request), Ok(true));
        assert_eq!(clock.waits(), [300 * MS]);
        assert_eq!(last.settle(&request), Ok(false));
        last.note(&request);
        clock.cancel_after(MS, &cancel);
        assert_eq!(last.settle(&request).unwrap_err().code, Code::Cancelled);
    }

    #[test]
    fn only_a_wait_after_nothing_but_messages_may_end_early() {
        let clock = fake::Manual::new();
        let (request, _) = clock.request(5000 * MS);
        let last = LastInput::default();
        assert_eq!(last.pending(&request), None);
        last.note(&request);
        let start = clock.now();
        let settle = |input: u32, directed| {
            Some(Settle {
                input: start + input * MS,
                end: start + (input + 500) * MS,
                directed,
            })
        };
        clock.advance(100 * MS);
        last.note_message(&request);
        assert_eq!(last.pending(&request), settle(100, false));
        clock.advance(399 * MS);
        assert_eq!(last.pending(&request), settle(100, false));
        // The other input is old enough now.
        clock.advance(MS);
        assert_eq!(last.pending(&request), settle(100, true));
        clock.advance(50 * MS);
        last.note(&request);
        assert_eq!(last.pending(&request), settle(550, false));
        // A message after it does not make it older.
        last.note_message(&request);
        assert_eq!(last.pending(&request), settle(550, false));
        assert_eq!(last.settle(&request), Ok(true));
        assert_eq!(clock.waits(), [500 * MS]);
        assert_eq!(last.pending(&request), None);
    }
}
