// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/System/Native.cs, Sources/System/NativeDesktopState.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! The one thread that listens to Windows: which windows end, and what the
//! lid and the display do. It has a message loop and nothing else to do, so
//! other parts can install their own hooks on it.
use super::{
    directory::{events::Registry, system::Hwnd},
    screen::Power,
    wire::{Code, Failure, Result},
};
use std::{
    cell::RefCell,
    panic::{catch_unwind, AssertUnwindSafe},
    ptr::null_mut,
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc,
    },
    thread::JoinHandle,
    time::Duration,
};
use windows_sys::{
    core::{w, GUID},
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::{
            LibraryLoader::GetModuleHandleW,
            Power::{RegisterPowerSettingNotification, UnregisterPowerSettingNotification, POWERBROADCAST_SETTING},
            Threading::GetCurrentThreadId,
        },
        UI::{
            Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK},
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PeekMessageW,
                PostThreadMessageW, RegisterClassW, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, HWND_MESSAGE, MSG,
                PBT_POWERSETTINGCHANGE, PM_NOREMOVE, WINEVENT_OUTOFCONTEXT, WM_APP, WM_POWERBROADCAST, WM_QUIT,
                WNDCLASSW,
            },
        },
    },
};

const DISPLAY: GUID = GUID::from_u128(0x2b84c20e_ad23_4ddf_93db_05ffbd7efca5);
const LID: GUID = GUID::from_u128(0xba3e0f4d_b817_4094_a2d1_d56379e6a0f3);
const START: Duration = Duration::from_secs(5);

type Job = Box<dyn FnOnce() + Send>;

struct Shared {
    registry: Arc<Registry>,
    power: Arc<Power>,
}

thread_local! {
    /// Set on the observer thread only. Windows calls back on that thread.
    static SHARED: RefCell<Option<Shared>> = const { RefCell::new(None) };
}

fn shared(use_it: impl FnOnce(&Shared)) {
    SHARED.with(|shared| {
        if let Ok(Some(shared)) = shared.try_borrow().as_deref() {
            use_it(shared);
        }
    });
}

/// Ends its thread and its hooks when dropped.
pub(crate) struct Observer {
    registry: Arc<Registry>,
    power: Arc<Power>,
    thread: u32,
    jobs: Sender<Job>,
    join: Option<JoinHandle<()>>,
}

impl Observer {
    /// Returns once the hook is in place. Without it no window identity can
    /// be confirmed, so there is no session either.
    pub(crate) fn start() -> Result<Self> {
        const FAILED: Failure = Failure::new(Code::ObservationUnavailable, "Windows does not report ended windows");
        let (registry, power) = (Arc::new(Registry::default()), Arc::new(Power::default()));
        let shared = Shared {
            registry: registry.clone(),
            power: power.clone(),
        };
        let (jobs, queue) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let join = std::thread::Builder::new()
            .name("driver-events".into())
            .spawn(move || listen(shared, &queue, &ready))
            .map_err(|_| FAILED)?;
        let thread = started.recv_timeout(START).map_err(|_| FAILED)?;
        let observer = Self {
            registry,
            power,
            thread,
            jobs,
            join: Some(join),
        };
        match observer.registry.active() {
            true => Ok(observer),
            false => Err(FAILED),
        }
    }

    pub(crate) fn registry(&self) -> &Arc<Registry> {
        &self.registry
    }

    pub(crate) fn power(&self) -> &Arc<Power> {
        &self.power
    }

    /// Runs `job` on the listening thread and returns its result, for example
    /// to install a hook there or to remove it. `None` after `wait`: the job
    /// may still run later. A job must return at once and must not wait for
    /// another window.
    #[allow(dead_code, reason = "used by the directed input part")]
    pub(crate) fn run<T: Send + 'static>(&self, wait: Duration, job: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        let (answer, result) = mpsc::channel();
        let job: Job = Box::new(move || drop(answer.send(job())));
        self.jobs.send(job).ok()?;
        // SAFETY: posts a message without a pointer to a thread id.
        if unsafe { PostThreadMessageW(self.thread, WM_APP, 0, 0) } == 0 {
            return None;
        }
        result.recv_timeout(wait).ok()
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        // Nothing may be confirmed from a thread that is about to stop.
        self.registry.set_active(false);
        // SAFETY: as above. The thread is joined, so its id is still its own.
        let posted = unsafe { PostThreadMessageW(self.thread, WM_QUIT, 0, 0) } != 0;
        if let Some(join) = self.join.take().filter(|_| posted) {
            let _ = join.join();
        }
    }
}

/// Undoes everything `listen` installed, on the thread that installed it.
struct Installed {
    registry: Arc<Registry>,
    hook: HWINEVENTHOOK,
    window: HWND,
    power: [windows_sys::Win32::System::Power::HPOWERNOTIFY; 2],
}

impl Drop for Installed {
    fn drop(&mut self) {
        self.registry.set_active(false);
        // SAFETY: each value came from the matching call in `install` on this
        // thread and is released once. Null values are skipped.
        unsafe {
            if !self.hook.is_null() {
                UnhookWinEvent(self.hook);
            }
            for notification in self.power {
                if notification != 0 {
                    UnregisterPowerSettingNotification(notification);
                }
            }
            if !self.window.is_null() {
                DestroyWindow(self.window);
            }
        }
        SHARED.with(|shared| drop(shared.take()));
    }
}

fn install(shared: Shared) -> Installed {
    let registry = shared.registry.clone();
    SHARED.with(|slot| slot.replace(Some(shared)));
    let class = w!("VayunDriverEvents");
    // SAFETY: the class and window names are static text and the procedures
    // are static functions with the required signature. All other arguments
    // are plain values. The message queue exists before the hook is set.
    unsafe {
        let mut message = MSG::default();
        PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE);
        let hook = |event| SetWinEventHook(event, event, null_mut(), Some(ended), 0, 0, WINEVENT_OUTOFCONTEXT);
        let mut events = hook(EVENT_OBJECT_DESTROY);
        if events.is_null() {
            // A reused handle needs a new window first, so this proves it too.
            events = hook(EVENT_OBJECT_CREATE);
        }
        let instance = GetModuleHandleW(std::ptr::null());
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            lpszClassName: class,
            ..Default::default()
        });
        // Never visible, never in a window list, no input.
        let window = CreateWindowExW(
            0,
            class,
            class,
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            instance,
            std::ptr::null(),
        );
        let mut installed = Installed {
            registry,
            hook: events,
            window,
            power: Default::default(),
        };
        if !window.is_null() {
            installed.power = [DISPLAY, LID].map(|setting| RegisterPowerSettingNotification(window, &setting, 0));
        }
        installed.registry.set_active(!events.is_null());
        installed
    }
}

fn listen(shared: Shared, jobs: &Receiver<Job>, ready: &Sender<u32>) {
    let _installed = install(shared);
    // SAFETY: no arguments.
    if ready.send(unsafe { GetCurrentThreadId() }).is_err() {
        return;
    }
    let mut message = MSG::default();
    // SAFETY: `message` is a valid, exclusive buffer for one message.
    while unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } > 0 {
        if message.hwnd.is_null() && message.message == WM_APP {
            while let Ok(job) = jobs.try_recv() {
                // A part's mistake must not end the watch over all windows.
                let _ = catch_unwind(AssertUnwindSafe(job));
            }
        }
        // SAFETY: the message was filled in by `GetMessageW` just above.
        unsafe { DispatchMessageW(&message) };
    }
}

/// Object 0 and child 0 mean the window itself.
unsafe extern "system" fn ended(_: HWINEVENTHOOK, _: u32, window: HWND, object: i32, child: i32, _: u32, _: u32) {
    if object == 0 && child == 0 && !window.is_null() {
        // Unwinding into Windows is undefined, so nothing leaves this function.
        let _ = catch_unwind(|| shared(|shared| shared.registry.destroyed(Hwnd::from(window))));
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if message == WM_POWERBROADCAST && wparam == PBT_POWERSETTINGCHANGE as usize && lparam != 0 {
        // SAFETY: for this message Windows passes a valid setting that lives
        // until we return. The value is read only when it has four bytes. The
        // struct starts at any address, so nothing is borrowed from it.
        let (setting, value) = unsafe {
            let packet = lparam as *const POWERBROADCAST_SETTING;
            let value = &raw const (*packet).Data;
            match (&raw const (*packet).DataLength).read_unaligned() {
                4 => (
                    (&raw const (*packet).PowerSetting).read_unaligned(),
                    value.cast::<u32>().read_unaligned(),
                ),
                _ => return 1,
            }
        };
        let is = |other: &GUID| {
            (setting.data1, setting.data2, setting.data3, setting.data4)
                == (other.data1, other.data2, other.data3, other.data4)
        };
        let _ = catch_unwind(AssertUnwindSafe(|| {
            shared(|shared| {
                if is(&DISPLAY) {
                    shared.power.display(value);
                } else if is(&LID) {
                    shared.power.lid(value);
                }
            });
        }));
        return 1;
    }
    // SAFETY: passes on exactly what Windows handed in.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::{Accessibility::NotifyWinEvent, WindowsAndMessaging::FindWindowExW};

    #[test]
    fn a_destroyed_window_is_reported_and_jobs_run_on_the_listening_thread() {
        let observer = Observer::start().unwrap();
        let thread = observer.thread;
        // SAFETY: no arguments.
        let ran = observer.run(START, || unsafe { GetCurrentThreadId() });
        assert_eq!(ran, Some(thread));
        assert_eq!(observer.run(START, || -> u32 { panic!("a mistake in a job") }), None);
        // SAFETY: a hidden system class window, destroyed on the same thread.
        unsafe {
            let window = CreateWindowExW(
                0,
                w!("STATIC"),
                w!("observer test"),
                0,
                0,
                0,
                9,
                9,
                null_mut(),
                null_mut(),
                null_mut(),
                std::ptr::null(),
            );
            assert!(!window.is_null());
            let watch = observer.registry().watch(Hwnd::from(window));
            assert!(watch.reliable() && !watch.ended());
            // Child parts and other windows do not count.
            NotifyWinEvent(EVENT_OBJECT_DESTROY, window, 0, 1);
            NotifyWinEvent(EVENT_OBJECT_DESTROY, window, -4, 0);
            assert_eq!(observer.run(START, || ()), Some(()));
            assert!(!watch.ended());
            // Wine does not send this event itself. Windows sends it again.
            NotifyWinEvent(EVENT_OBJECT_DESTROY, window, 0, 0);
            DestroyWindow(window);
            let end = std::time::Instant::now() + START;
            while !watch.ended() && std::time::Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(watch.ended());
        }
        let registry = observer.registry().clone();
        drop(observer);
        assert!(!registry.active(), "nothing is confirmed after the end");
    }

    #[test]
    fn power_messages_change_the_state_and_odd_ones_do_not() {
        #[repr(C)]
        struct Setting(GUID, u32, u32);
        let observer = Observer::start().unwrap();
        let send = |setting: GUID, length: u32, value: u32| {
            observer.run(START, move || {
                let packet = Setting(setting, length, value);
                // SAFETY: a window of this thread and a packet that lives
                // through the call, laid out like the real one.
                unsafe {
                    let window = FindWindowExW(HWND_MESSAGE, null_mut(), w!("VayunDriverEvents"), std::ptr::null());
                    let packet = std::ptr::from_ref(&packet) as LPARAM;
                    procedure(window, WM_POWERBROADCAST, PBT_POWERSETTINGCHANGE as usize, packet)
                }
            })
        };
        assert_eq!(send(DISPLAY, 4, 0), Some(1));
        assert_eq!(send(LID, 8, 0), Some(1));
        assert!(!observer.power().asleep());
        assert_eq!(send(LID, 4, 0), Some(1));
        assert!(observer.power().asleep());
        assert_eq!(send(LID, 4, 1), Some(1));
        assert!(!observer.power().asleep());
    }
}
