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
        Arc, Condvar, Mutex, PoisonError,
    },
    time::{Duration, Instant},
};

/// Shared by the thread that reads the pipe and every thread that works on a
/// request. Once set it stays set.
#[derive(Clone, Default)]
pub(crate) struct Cancel(Arc<(Mutex<bool>, Condvar)>);

impl Cancel {
    pub(crate) fn set(&self) {
        let (flag, wake) = &*self.0;
        *flag.lock().unwrap_or_else(PoisonError::into_inner) = true;
        wake.notify_all();
    }

    pub(crate) fn is_set(&self) -> bool {
        *self.0 .0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns at once when set, else after `time`.
    fn wait(&self, time: Duration) {
        let (flag, wake) = &*self.0;
        let guard = flag.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = wake
            .wait_timeout_while(guard, time, |set| !*set)
            .unwrap_or_else(PoisonError::into_inner);
    }
}

/// Tests replace this, so that a deadline in the middle of a wait needs no
/// real time.
pub(crate) trait Clock: Send + Sync {
    fn now(&self) -> Instant;
    fn wait(&self, cancel: &Cancel, time: Duration);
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

    /// The only way to wait. Wakes on cancel and never sleeps past the
    /// deadline. Checks before and after.
    pub(crate) fn wait(&self, time: Duration) -> Result<()> {
        self.check()?;
        self.clock.wait(&self.cancel, time.min(self.remaining()));
        self.check()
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

    #[allow(dead_code, reason = "route limits of the capture and input parts")]
    pub(crate) fn within(&self, time: Duration) -> Self {
        self.until(self.now() + time)
    }

    /// Time to release what this request still holds. It ignores cancel and
    /// deadline, because a release must also run after both. Never send
    /// anything but releases with it. The client kills the process 900 ms
    /// after a cancel, so release first and wait afterwards.
    #[allow(dead_code, reason = "used by the input parts")]
    pub(crate) fn cleanup(&self, time: Duration) -> Self {
        Self {
            clock: self.clock.clone(),
            cancel: Cancel::default(),
            effect: self.effect.clone(),
            deadline: self.now() + time,
        }
    }

    /// Call directly before each call that can reach another program. From
    /// here a failure says "possible" even if the call then sends nothing.
    /// Releases must not use it: they run after cancel and deadline too.
    #[allow(dead_code, reason = "used by the input parts")]
    pub(crate) fn sending(&self) -> Result<()> {
        self.check()?;
        self.raise(Effect::Possible);
        Ok(())
    }

    /// Windows accepted at least one event.
    #[allow(dead_code, reason = "used by the input parts")]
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
pub(crate) struct LastInput(Arc<Mutex<Option<Instant>>>);

impl LastInput {
    const SETTLE: Duration = Duration::from_millis(500);

    /// Call after every accepted event, releases and pointer moves included.
    #[allow(dead_code, reason = "used by the input parts")]
    pub(crate) fn note(&self, request: &Request) {
        self.set(request.now());
    }

    /// For a release that runs without a request, such as a drop guard.
    #[allow(dead_code, reason = "used by the input parts")]
    pub(crate) fn note_now(&self) {
        self.set(Instant::now());
    }

    fn set(&self, at: Instant) {
        let mut last = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *last = Some(last.map_or(at, |old| old.max(at)));
    }

    /// Waits until our last input is 500 ms old. `true` if there was something
    /// to wait for: the caller then also waits for one composition.
    #[allow(dead_code, reason = "used by the capture part")]
    pub(crate) fn settle(&self, request: &Request) -> Result<bool> {
        request.check()?;
        let last = *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(end) = last.map(|at| at + Self::SETTLE).filter(|end| *end > request.now()) else {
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

    /// Moves only when somebody waits. Can set a cancel flag at a chosen time.
    #[derive(Clone)]
    pub(crate) struct Manual(Arc<Mutex<Hands>>);

    struct Hands {
        now: Instant,
        cancel: Option<(Instant, Cancel)>,
        waits: Vec<Duration>,
    }

    impl Manual {
        pub(crate) fn new() -> Self {
            Self(Arc::new(Mutex::new(Hands {
                now: Instant::now(),
                cancel: None,
                waits: Vec::new(),
            })))
        }

        pub(crate) fn advance(&self, time: Duration) {
            let mut hands = self.0.lock().unwrap();
            hands.now += time;
            if let Some((at, cancel)) = &hands.cancel {
                if hands.now >= *at {
                    cancel.set();
                }
            }
        }

        pub(crate) fn cancel_after(&self, time: Duration, cancel: &Cancel) {
            let mut hands = self.0.lock().unwrap();
            hands.cancel = Some((hands.now + time, cancel.clone()));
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
    fn a_release_may_wait_after_a_stop_but_not_for_ever() {
        let clock = fake::Manual::new();
        let (request, cancel) = clock.request(100 * MS);
        cancel.set();
        let release = request.cleanup(50 * MS);
        assert!(release.wait(20 * MS).is_ok());
        assert_eq!(release.wait(40 * MS).unwrap_err().code, Code::DeadlineExceeded);
        assert!(request.check().is_err());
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
}
