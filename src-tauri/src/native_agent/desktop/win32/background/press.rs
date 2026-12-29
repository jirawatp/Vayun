//! A press sent to a covered window can stay held there if the driver ends in
//! the middle of it. Then the window is asked once to drop it. Nothing is
//! sent if anything about the window changed, or if the person uses it.
use super::{BackgroundWindow, Receiver, Result, STALE};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{FILETIME, HWND},
    System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    UI::{
        Input::KeyboardAndMouse::GetAsyncKeyState,
        WindowsAndMessaging::{
            GetAncestor, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, SendMessageTimeoutW, GA_ROOT,
            GUITHREADINFO, SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_ERRORONEXIT, WM_CANCELMODE,
        },
    },
};

const ANSWER_MS: u32 = 500;
pub(super) const MOUSE_BUTTONS: [i32; 5] = [1, 2, 4, 5, 6];

/// What the check asks Windows. A test has a made-up desktop.
pub(in crate::native_agent::desktop) trait Windows {
    fn owner(&self, window: usize) -> (u32, u32);
    fn root(&self, window: usize) -> usize;
    fn created(&self, pid: u32) -> Option<u64>;
    /// `Some(0)`: nothing has the mouse. `None`: not readable.
    fn capture(&self, thread: u32) -> Option<usize>;
    /// The person has it in front, or has a mouse button down anywhere.
    fn in_use(&self, pid: u32) -> bool;
    fn cancel(&self, window: usize);
}

/// Who gets the press. Made before it is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::native_agent::desktop) struct Press {
    root: usize,
    window: usize,
    /// Who owns the root. For a store app not the program of the window.
    owner: u32,
    pid: u32,
    thread: u32,
    created: u64,
}

impl Press {
    /// Refused if the window already holds the mouse: that is not ours.
    pub(in crate::native_agent::desktop) fn new(
        target: &BackgroundWindow,
        receiver: &Receiver,
        windows: &impl Windows,
    ) -> Result<Self> {
        let layer = receiver.0.last().ok_or(STALE)?;
        let press = Self {
            root: target.hwnd,
            window: layer.hwnd,
            owner: target.pid,
            pid: layer.pid,
            thread: layer.thread,
            created: windows.created(layer.pid).ok_or(STALE)?,
        };
        (press.same(windows) && windows.capture(press.thread) == Some(0))
            .then_some(press)
            .ok_or(STALE)
    }

    fn same(&self, windows: &impl Windows) -> bool {
        let owner = (self.thread, self.pid);
        [self.root, self.window]
            .iter()
            .all(|window| windows.root(*window) == self.root)
            && windows.owner(self.window) == owner
            && windows.owner(self.root).1 == self.owner
            && windows.created(self.pid) == Some(self.created)
    }

    /// The window that has the mouse now, if only our press explains that.
    pub(in crate::native_agent::desktop) fn held(&self, windows: &impl Windows) -> Option<usize> {
        let holder = windows.capture(self.thread).filter(|holder| *holder != 0)?;
        (self.same(windows)
            && windows.root(holder) == self.root
            && windows.owner(holder) == (self.thread, self.pid)
            && !windows.in_use(self.owner))
        .then_some(holder)
    }
}

pub(in crate::native_agent::desktop) struct Live;

impl Windows for Live {
    fn owner(&self, window: usize) -> (u32, u32) {
        let mut pid = 0;
        // SAFETY: a borrowed window number and an exclusive output.
        let thread = unsafe { GetWindowThreadProcessId(window as HWND, &mut pid) };
        (thread, pid)
    }

    fn root(&self, window: usize) -> usize {
        // SAFETY: a borrowed window number. Zero if it is gone.
        unsafe { GetAncestor(window as HWND, GA_ROOT) as usize }
    }

    fn created(&self, pid: u32) -> Option<u64> {
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        // SAFETY: a query-only handle, closed on every path, and four
        // exclusive buffers.
        let read = unsafe {
            let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if raw.is_null() {
                return None;
            }
            let process = OwnedHandle::from_raw_handle(raw);
            GetProcessTimes(process.as_raw_handle(), created, exited, kernel, user) != 0
        };
        let created = (u64::from(times[0].dwHighDateTime) << 32) | u64::from(times[0].dwLowDateTime);
        (read && created != 0).then_some(created)
    }

    fn capture(&self, thread: u32) -> Option<usize> {
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: a thread number that is not zero (zero means the thread in
        // front) and a buffer that states its size.
        (thread != 0 && unsafe { GetGUIThreadInfo(thread, &mut gui) } != 0).then_some(gui.hwndCapture as usize)
    }

    fn in_use(&self, pid: u32) -> bool {
        // SAFETY: neither call takes a pointer.
        let (front, down) = unsafe {
            let down = |key: &i32| GetAsyncKeyState(*key) < 0;
            (GetForegroundWindow(), MOUSE_BUTTONS.iter().any(down))
        };
        front.is_null() || self.owner(front as usize).1 == pid || down
    }

    fn cancel(&self, window: usize) {
        let flags = SMTO_BLOCK | SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT;
        // SAFETY: a borrowed window number and a message without pointers.
        // The answer is not needed.
        unsafe { SendMessageTimeoutW(window as HWND, WM_CANCELMODE, 0, 0, flags, ANSWER_MS, null_mut()) };
    }
}

#[cfg(test)]
pub(in crate::native_agent::desktop) mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    /// Window 1 of process 7 with the control 2 on thread 9.
    pub(in crate::native_agent::desktop) struct Fake {
        pub(in crate::native_agent::desktop) capture: Cell<Option<usize>>,
        pub(in crate::native_agent::desktop) cancelled: RefCell<Vec<usize>>,
        /// The capture from the second look on.
        pub(in crate::native_agent::desktop) later: Cell<Option<usize>>,
        owner: Cell<(u32, u32)>,
        created: Cell<Option<u64>>,
        in_use: Cell<bool>,
    }

    pub(in crate::native_agent::desktop) fn fake() -> (Fake, Press) {
        let fake = Fake {
            capture: Cell::new(Some(2)),
            cancelled: RefCell::default(),
            later: Cell::new(None),
            owner: Cell::new((9, 7)),
            created: Cell::new(Some(50)),
            in_use: Cell::new(false),
        };
        let press = Press {
            root: 1,
            window: 2,
            owner: 7,
            pid: 7,
            thread: 9,
            created: 50,
        };
        (fake, press)
    }

    impl Windows for Fake {
        fn owner(&self, window: usize) -> (u32, u32) {
            if window == 8 {
                (10, 7)
            } else {
                self.owner.get()
            }
        }
        fn root(&self, window: usize) -> usize {
            [0, 1, 1, 3].get(window).copied().unwrap_or(1)
        }
        fn created(&self, _pid: u32) -> Option<u64> {
            self.created.get()
        }
        fn capture(&self, thread: u32) -> Option<usize> {
            assert_eq!(thread, 9);
            let now = self.capture.get();
            self.capture.set(self.later.get().or(now));
            now
        }
        fn in_use(&self, pid: u32) -> bool {
            assert_eq!(pid, 7);
            self.in_use.get()
        }
        fn cancel(&self, window: usize) {
            self.cancelled.borrow_mut().push(window);
        }
    }

    #[test]
    fn only_the_same_window_that_still_holds_our_press_counts() {
        type Change = fn(&Fake);
        let held = |change: Change| {
            let (fake, press) = fake();
            change(&fake);
            press.held(&fake)
        };
        assert_eq!(held(|_| {}), Some(2));
        // A parent in the same window can take the mouse for its control.
        assert_eq!(held(|fake| fake.capture.set(Some(1))), Some(1));
        let refused: [Change; 9] = [
            |fake| fake.capture.set(Some(0)),
            |fake| fake.capture.set(None),
            // Another window, or another thread of this one.
            |fake| fake.capture.set(Some(3)),
            |fake| fake.capture.set(Some(8)),
            |fake| fake.owner.set((9, 6)),
            |fake| fake.owner.set((4, 7)),
            // The process number was used again.
            |fake| fake.created.set(Some(51)),
            |fake| fake.created.set(None),
            |fake| fake.in_use.set(true),
        ];
        for change in refused {
            assert_eq!(held(change), None);
        }
    }

    #[test]
    fn a_window_that_holds_the_mouse_before_our_press_gets_none() {
        let target = BackgroundWindow {
            hwnd: 1,
            pid: 7,
            app: None,
            title: "Offline".into(),
            process: "example".into(),
            rect: [0, 0, 50, 50],
            extended: [0, 0, 50, 50],
        };
        let receiver = super::super::receiver::tests::ends_in(2);
        let (fake, expected) = fake();
        assert!(Press::new(&target, &receiver, &fake).is_err());
        fake.capture.set(None);
        assert!(Press::new(&target, &receiver, &fake).is_err());
        fake.capture.set(Some(0));
        assert_eq!(Press::new(&target, &receiver, &fake), Ok(expected));
        fake.created.set(None);
        assert!(Press::new(&target, &receiver, &fake).is_err());
    }
}
