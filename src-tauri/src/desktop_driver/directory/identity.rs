// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Windowing/NativeWindowIdentity.cs, Sources/Windowing/NativeProcessLifetime.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! One window for as long as it lives. "Ended" and "cannot tell" stay apart:
//! only the first may lead to a new record, and both refuse the request.
use super::{
    events::{Registry, Watch},
    system::{Hwnd, System, ENDED, RUNNING, STILL_ACTIVE},
};
use crate::desktop_driver::wire::{Code, Failure, Result};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    Same,
    Ended,
    Unknown,
}

/// The process with this id is still the one that was created then.
fn lifetime(system: &dyn System, pid: u32, created: u64) -> State {
    let mut confirmed = false;
    if let Some(process) = system.open(pid, true) {
        let time = process.created();
        if time.is_some_and(|time| time != created) {
            return State::Ended;
        }
        match process.status() {
            ENDED => return State::Ended,
            RUNNING => confirmed = time.is_some(),
            _ => {}
        }
    }
    if confirmed {
        return State::Same;
    }
    // Some processes refuse the right to wait. Ask once more with less.
    // An ended process stays readable while anyone holds a handle to it, so
    // the time alone is not enough.
    let Some(process) = system.open(pid, false) else {
        return State::Unknown;
    };
    match (process.created(), process.exit_code()) {
        (Some(time), _) if time != created => State::Ended,
        (Some(_), Some(STILL_ACTIVE)) => State::Same,
        (Some(_), Some(_)) => State::Ended,
        _ => State::Unknown,
    }
}

struct Identity {
    window: Hwnd,
    pid: u32,
    thread: u32,
    created: u64,
    name: String,
    watch: Watch,
    system: Arc<dyn System>,
}

/// A window this session has identified. Clones are cheap and may go to
/// another thread. Holding one does not keep the window alive.
#[derive(Clone)]
pub(crate) struct Window(Arc<Identity>);

impl Window {
    /// Fails unless the window can be told apart from every later one.
    pub(super) fn identify(window: Hwnd, registry: &Arc<Registry>, system: &Arc<dyn System>) -> Result<Self> {
        // Watch first. Whatever ends after this line is noticed below.
        let watch = registry.watch(window);
        let (pid, thread) = system.owner(window);
        let process = match pid {
            0 => None,
            pid => system.open(pid, false).and_then(|process| process.created()),
        };
        let name = system.process_name(pid).filter(|_| pid != 0);
        let (Some(created), Some(name)) = (process, name) else {
            return Err(UNKNOWN);
        };
        let found = Self(Arc::new(Identity {
            window,
            pid,
            thread,
            created,
            name,
            watch,
            system: system.clone(),
        }));
        found.validate()?;
        Ok(found)
    }

    pub(crate) fn hwnd(&self) -> Hwnd {
        self.0.window
    }

    /// Both mean the window that was identified at one certain moment.
    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn pid(&self) -> u32 {
        self.0.pid
    }

    /// The executable's name without its extension.
    pub(crate) fn process_name(&self) -> &str {
        &self.0.name
    }

    pub(super) fn created(&self) -> u64 {
        self.0.created
    }

    /// Still the window that was identified. Call it directly before every
    /// step that reads or touches the window, and again after a read.
    pub(crate) fn validate(&self) -> Result<()> {
        match self.state() {
            State::Same => Ok(()),
            State::Ended => Err(Failure::stale("the window ended or now belongs to another program")),
            State::Unknown => Err(UNKNOWN),
        }
    }

    pub(super) fn state(&self) -> State {
        let this = &*self.0;
        if !this.watch.reliable() {
            return State::Unknown;
        }
        // `None`: Windows did not name an owner this time.
        let owned = || {
            let (pid, thread) = this.system.owner(this.window);
            if !this.system.exists(this.window) || this.watch.ended() {
                return Some(false);
            }
            (pid != 0).then_some((pid, thread) == (this.pid, this.thread))
        };
        let first = owned();
        if first == Some(false) {
            return State::Ended;
        }
        match lifetime(&*this.system, this.pid, this.created) {
            State::Same => {}
            other => return other,
        }
        // Ask about the same window once more. Never look for another one.
        match first.or_else(owned) {
            Some(true) if this.watch.ended() => State::Ended,
            Some(true) => State::Same,
            Some(false) => State::Ended,
            None => State::Unknown,
        }
    }
}

const UNKNOWN: Failure = Failure::new(
    Code::ObservationIncomplete,
    "Windows did not confirm which program owns this window",
);

#[cfg(test)]
mod tests {
    use super::{
        super::system::fake::{Fake, FakeProcess},
        *,
    };

    fn identify(fake: &Fake, window: Hwnd) -> Result<Window> {
        let system: Arc<dyn System> = Arc::new(fake.clone());
        Window::identify(window, &fake.registry, &system)
    }

    fn sample() -> (Fake, Window) {
        let fake = Fake::new();
        fake.process(4, "notes");
        let window = fake.window(40, 4, "Draft");
        let found = identify(&fake, window).unwrap();
        (fake, found)
    }

    /// The nine cases of the driver's WindowLifetimeTests.cs.
    #[test]
    fn process_lifetime_cases() {
        let ok = FakeProcess {
            name: None,
            created: Some(1),
            status: RUNNING,
            exit_code: Some(STILL_ACTIVE),
            protected: false,
        };
        // What the first handle reports. A refusal has no handle. The second
        // handle always tells the truth, as in the original cases.
        struct Script {
            first: Option<FakeProcess>,
            second: Option<FakeProcess>,
        }
        let denied = |second| Script { first: None, second };
        let odd = |first: FakeProcess, second| Script {
            first: Some(first),
            second,
        };
        let no_time = FakeProcess {
            created: None,
            ..ok.clone()
        };
        let replaced = FakeProcess {
            created: Some(2),
            ..ok.clone()
        };
        let odd_wait = FakeProcess {
            status: u32::MAX,
            ..ok.clone()
        };
        let ended = FakeProcess {
            status: ENDED,
            created: None,
            ..ok.clone()
        };
        let exited = FakeProcess {
            exit_code: Some(0),
            ..ok.clone()
        };
        let silent = FakeProcess {
            exit_code: None,
            ..ok.clone()
        };
        for (n, (script, state, lookups)) in [
            (odd(ok.clone(), Some(ok.clone())), State::Same, 0),
            (denied(Some(ok.clone())), State::Same, 1),
            (odd(no_time.clone(), Some(ok.clone())), State::Same, 1),
            (odd(odd_wait, Some(ok.clone())), State::Same, 1),
            (odd(replaced.clone(), Some(replaced.clone())), State::Ended, 0),
            (odd(no_time.clone(), Some(replaced)), State::Ended, 1),
            (odd(ended, Some(ok.clone())), State::Ended, 0),
            (denied(None), State::Unknown, 1),
            // Added: an ended process that somebody still holds open.
            (denied(Some(exited)), State::Ended, 1),
            (denied(Some(silent)), State::Unknown, 1),
            (denied(Some(no_time)), State::Unknown, 1),
        ]
        .into_iter()
        .enumerate()
        {
            let probe = Probe::new(script.first, script.second);
            assert_eq!(lifetime(&probe, 4, 1), state, "case {n}");
            assert_eq!(
                probe.lookups.load(std::sync::atomic::Ordering::Relaxed),
                lookups,
                "case {n}"
            );
            assert_eq!(
                probe.open.load(std::sync::atomic::Ordering::Relaxed),
                0,
                "case {n}: every handle is closed"
            );
        }
    }

    struct Probe {
        first: Option<FakeProcess>,
        second: Option<FakeProcess>,
        lookups: std::sync::atomic::AtomicU32,
        open: Arc<std::sync::atomic::AtomicI32>,
    }

    impl Probe {
        fn new(first: Option<FakeProcess>, second: Option<FakeProcess>) -> Self {
            Self {
                first,
                second,
                lookups: Default::default(),
                open: Arc::default(),
            }
        }
    }

    struct Counted(FakeProcess, Arc<std::sync::atomic::AtomicI32>);

    impl super::super::system::Process for Counted {
        fn created(&self) -> Option<u64> {
            self.0.created
        }
        fn status(&self) -> u32 {
            self.0.status
        }
        fn exit_code(&self) -> Option<u32> {
            self.0.exit_code
        }
    }

    impl Drop for Counted {
        fn drop(&mut self) {
            self.1.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    impl System for Probe {
        fn open(&self, _: u32, watch: bool) -> Option<Box<dyn super::super::system::Process>> {
            use std::sync::atomic::Ordering::Relaxed;
            if !watch {
                self.lookups.fetch_add(1, Relaxed);
            }
            let process = if watch { &self.first } else { &self.second }.clone()?;
            self.open.fetch_add(1, Relaxed);
            Some(Box::new(Counted(process, self.open.clone())))
        }
        fn windows(&self) -> (Vec<Hwnd>, bool) {
            unreachable!()
        }
        fn foreground(&self) -> Option<Hwnd> {
            unreachable!()
        }
        fn root(&self, _: Hwnd) -> Option<Hwnd> {
            unreachable!()
        }
        fn exists(&self, _: Hwnd) -> bool {
            unreachable!()
        }
        fn visible(&self, _: Hwnd) -> bool {
            unreachable!()
        }
        fn shadow(&self, _: Hwnd) -> bool {
            unreachable!()
        }
        fn cloaked(&self, _: Hwnd) -> Option<bool> {
            unreachable!()
        }
        fn caption(&self, _: Hwnd) -> Option<Vec<u16>> {
            unreachable!()
        }
        fn owner(&self, _: Hwnd) -> (u32, u32) {
            unreachable!()
        }
        fn process_name(&self, _: u32) -> Option<String> {
            unreachable!()
        }
        fn application_id(&self, _: Hwnd) -> Option<String> {
            unreachable!()
        }
        fn label(&self, _: &str) -> Option<String> {
            unreachable!()
        }
        fn same_text(&self, _: &[u16], _: &[u16]) -> bool {
            unreachable!()
        }
        fn app_inside(&self, _: Hwnd) -> Option<Hwnd> {
            unreachable!()
        }
        fn inside(&self, _: Hwnd, _: Hwnd) -> bool {
            unreachable!()
        }
    }

    #[test]
    fn a_window_stays_the_same_through_a_new_title_and_a_hide() {
        let (fake, window) = sample();
        fake.change(window.hwnd(), |w| {
            w.title = Some(vec![65]);
            w.visible = false;
        });
        assert_eq!(window.validate(), Ok(()));
        assert_eq!((window.pid(), window.0.thread), (4, 5));
        assert_eq!(window.process_name(), "notes");
        assert_eq!(fake.desk().open_handles, 0);
    }

    #[test]
    fn a_reused_handle_process_or_thread_is_another_window() {
        // The same number again in the same process and thread: only the event tells.
        let (fake, window) = sample();
        fake.destroy(window.hwnd());
        fake.window(40, 4, "Draft");
        assert_eq!(window.state(), State::Ended);
        // Even if no event arrived yet.
        let (fake, window) = sample();
        fake.change(window.hwnd(), |w| w.pid = 9);
        assert_eq!(window.state(), State::Ended);
        let (fake, window) = sample();
        fake.change(window.hwnd(), |w| w.thread = 9);
        assert_eq!(window.state(), State::Ended);
        // The process id now belongs to a later process.
        let (fake, window) = sample();
        fake.desk().processes.get_mut(&4).unwrap().created = Some(1);
        assert_eq!(window.state(), State::Ended);
        // Gone without an event.
        let (fake, window) = sample();
        fake.desk().windows.clear();
        assert_eq!(window.validate().unwrap_err().code, Code::StaleTarget);
    }

    #[test]
    fn what_windows_does_not_confirm_is_refused_and_not_called_ended() {
        let (fake, window) = sample();
        fake.registry.set_active(false);
        assert_eq!(window.state(), State::Unknown);
        fake.registry.set_active(true);
        fake.change(window.hwnd(), |w| w.pid = 0);
        assert_eq!(window.state(), State::Unknown);
        fake.change(window.hwnd(), |w| w.pid = 4);
        fake.desk().processes.clear();
        assert_eq!(window.validate().unwrap_err().code, Code::ObservationIncomplete);
    }

    #[test]
    fn a_window_that_cannot_be_identified_gets_no_record() {
        let fake = Fake::new();
        fake.process(4, "notes");
        let window = fake.window(40, 4, "Draft");
        fake.change(window, |w| w.pid = 0);
        assert!(identify(&fake, window).is_err());
        fake.change(window, |w| w.pid = 5);
        assert!(identify(&fake, window).is_err(), "no such process");
        fake.change(window, |w| w.pid = 4);
        fake.desk().processes.get_mut(&4).unwrap().name = None;
        assert!(identify(&fake, window).is_err());
        fake.process(4, "notes");
        fake.registry.set_active(false);
        assert!(identify(&fake, window).is_err(), "no observer, no identity");
    }

    #[test]
    fn a_process_that_refuses_waiting_stays_usable() {
        let (fake, window) = sample();
        fake.desk().processes.get_mut(&4).unwrap().protected = true;
        assert_eq!(window.validate(), Ok(()));
        fake.desk().processes.get_mut(&4).unwrap().exit_code = Some(0);
        assert_eq!(window.state(), State::Ended);
    }
}
