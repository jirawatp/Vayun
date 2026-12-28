// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/System/Native.cs, Sources/Control/NativeClientPoint.cs, Sources/Control/VirtualInput/PointerCoordinates.cs, Sources/Runtime/NativeDesktopImpact.cs, Sources/Control/Directed/DirectedQueueState.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! The real desktop behind this area's traits. Messages go to the one window
//! or thread that is named. There is no call here that brings a window to the
//! front, moves the cursor, presses a real key or changes the clipboard.
use super::{
    events::{Events, Hooks, CAPTURE_END, CAPTURE_START, FOCUS, FOREGROUND},
    point::unavailable,
    queue::{self, Queue},
    shield,
    system::{Borrowed, Gui, Helpers, Loan, Message, Point, Shield, Win32},
};
use crate::desktop_driver::{
    directory::{
        identity::Window,
        system::{Hwnd, System},
        win32::Live as Directory,
    },
    observer::Observer,
    request::Request,
    rights,
    screen::Rect,
    wire::{Code, Failure, Result},
};
use std::{cell::RefCell, panic::catch_unwind, ptr::null_mut, sync::Arc, time::Duration};
use windows_sys::Win32::{
    Foundation::{GetLastError, SetLastError, HWND, POINT, RECT},
    Graphics::Gdi::{MapWindowPoints, MonitorFromWindow, ScreenToClient, MONITOR_DEFAULTTONULL},
    System::{
        DataExchange::GetClipboardSequenceNumber,
        SystemInformation::GetTickCount,
        Threading::{AttachThreadInput, GetCurrentThreadId},
    },
    UI::{
        Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK},
        HiDpi::{
            AreDpiAwarenessContextsEqual, GetAwarenessFromDpiAwarenessContext, GetDpiForWindow,
            GetWindowDpiAwarenessContext, PhysicalToLogicalPointForPerMonitorDPI, DPI_AWARENESS_PER_MONITOR_AWARE,
        },
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, GetCapture, GetKeyState, GetKeyboardState, GetLastInputInfo, IsWindowEnabled,
            ReleaseCapture, SetKeyboardState, LASTINPUTINFO,
        },
        WindowsAndMessaging::{
            ChildWindowFromPointEx, GetClassLongPtrW, GetClassNameW, GetClientRect, GetClipCursor, GetCursorPos,
            GetGUIThreadInfo, GetSystemMetrics, GetWindow, GetWindowDisplayAffinity, GetWindowLongPtrW, GetWindowRect,
            IsChild, IsIconic, IsWindowUnicode, PeekMessageW, PostMessageW, PostThreadMessageW, RealGetWindowClassW,
            SendMessageTimeoutW, SendNotifyMessageW, WindowFromPoint, CS_DBLCLKS, CWP_SKIPINVISIBLE,
            CWP_SKIPTRANSPARENT, GCL_STYLE, GUITHREADINFO, GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE,
            GUI_SYSTEMMENUMODE, GWL_EXSTYLE, GW_CHILD, GW_HWNDPREV, MSG, PM_NOREMOVE, SMTO_ABORTIFHUNG, SMTO_BLOCK,
            SMTO_ERRORONEXIT, SM_SWAPBUTTON, WINEVENT_OUTOFCONTEXT, WS_EX_LAYOUTRTL,
        },
    },
};

const INSTALL: Duration = Duration::from_secs(1);

/// Lives on the observer's thread, which also calls it back.
struct Hooked {
    events: Arc<Events>,
    /// Without an observer, or the two would keep each other alive.
    win: Live,
    hooks: [HWINEVENTHOOK; 3],
}

impl Drop for Hooked {
    fn drop(&mut self) {
        self.events.set_hooks(Hooks::default());
        for hook in self.hooks.into_iter().filter(|hook| !hook.is_null()) {
            // SAFETY: set on this thread by `install`, removed once.
            unsafe { UnhookWinEvent(hook) };
        }
    }
}

thread_local! {
    static HOOKED: RefCell<Option<Hooked>> = const { RefCell::new(None) };
}

unsafe extern "system" fn seen(_: HWINEVENTHOOK, event: u32, window: HWND, _: i32, _: i32, thread: u32, _: u32) {
    // Nothing may unwind into Windows.
    let _ = catch_unwind(|| {
        HOOKED.with(|hooked| {
            if let Ok(Some(hooked)) = hooked.try_borrow().as_deref() {
                hooked.events.handle(&hooked.win, event, window.into(), thread);
            }
        });
    });
}

/// Runs on the observer's thread.
fn install(events: Arc<Events>) {
    let hook = |first, last| {
        // SAFETY: a static callback with the required signature, all threads
        // of the desktop, called back through this thread's message loop.
        unsafe { SetWinEventHook(first, last, null_mut(), Some(seen), 0, 0, WINEVENT_OUTOFCONTEXT) }
    };
    let hooks = [
        hook(FOREGROUND, FOREGROUND),
        hook(CAPTURE_START, CAPTURE_END),
        hook(FOCUS, FOCUS),
    ];
    events.set_hooks(Hooks {
        foreground: !hooks[0].is_null(),
        capture: !hooks[1].is_null(),
        focus: !hooks[2].is_null(),
    });
    let win = Live { observer: None };
    HOOKED.with(|hooked| hooked.replace(Some(Hooked { events, win, hooks })));
}

pub(super) struct Live {
    observer: Option<Arc<Observer>>,
}

impl Live {
    /// Returns once Windows reports what this area needs to know.
    pub(super) fn start(observer: Arc<Observer>, events: &Arc<Events>, request: &Request) -> Result<Self> {
        let events = events.clone();
        observer
            .run(INSTALL.min(request.remaining()), move || install(events))
            .ok_or(Failure::new(
                Code::ObservationUnavailable,
                "Windows does not report what happens during background input",
            ))?;
        Ok(Self {
            observer: Some(observer),
        })
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        if let Some(observer) = &self.observer {
            observer.run(INSTALL, || HOOKED.with(|hooked| drop(hooked.take())));
        }
    }
}

fn some(window: HWND) -> Option<Hwnd> {
    (!window.is_null()).then(|| window.into())
}

fn point([x, y]: Point) -> POINT {
    POINT { x, y }
}

fn area(rect: RECT) -> Rect {
    Rect {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    }
}

fn name(read: impl FnOnce(&mut [u16; 257]) -> u32) -> Option<String> {
    let mut name = [0; 257];
    let length = read(&mut name) as usize;
    let name = name.get(..length).filter(|name| !name.is_empty())?;
    Some(String::from_utf16_lossy(name))
}

// Windows checks each window number it is given, and a number that ended
// makes the call fail. Nothing here reads memory behind it.
impl Win32 for Live {
    fn exists(&self, window: Hwnd) -> bool {
        Directory.exists(window)
    }

    fn owner(&self, window: Hwnd) -> (u32, u32) {
        Directory.owner(window)
    }

    fn inside(&self, root: Hwnd, window: Hwnd) -> bool {
        // SAFETY: plain values.
        root == window || unsafe { IsChild(root.raw(), window.raw()) } != 0
    }

    fn root(&self, window: Hwnd) -> Option<Hwnd> {
        Directory.root(window)
    }

    fn above(&self, window: Hwnd) -> Option<Hwnd> {
        // SAFETY: plain values.
        some(unsafe { GetWindow(window.raw(), GW_HWNDPREV) })
    }

    fn has_child(&self, window: Hwnd) -> bool {
        // SAFETY: plain values.
        !unsafe { GetWindow(window.raw(), GW_CHILD) }.is_null()
    }

    fn visible(&self, window: Hwnd) -> bool {
        Directory.visible(window)
    }

    fn enabled(&self, window: Hwnd) -> bool {
        // SAFETY: plain values.
        unsafe { IsWindowEnabled(window.raw()) != 0 }
    }

    fn minimised(&self, window: Hwnd) -> bool {
        // SAFETY: plain values.
        unsafe { IsIconic(window.raw()) != 0 }
    }

    fn cloaked(&self, window: Hwnd) -> Option<bool> {
        // Wine, where the tests run, does not answer this. Windows does.
        Directory.cloaked(window).or(cfg!(test).then_some(false))
    }

    fn on_display(&self, window: Hwnd) -> bool {
        // SAFETY: plain values.
        !unsafe { MonitorFromWindow(window.raw(), MONITOR_DEFAULTTONULL) }.is_null()
    }

    fn protected(&self, window: Hwnd) -> Option<bool> {
        let mut affinity = 0;
        // SAFETY: one exclusive, valid buffer.
        let read = unsafe { GetWindowDisplayAffinity(window.raw(), &mut affinity) } != 0;
        read.then_some(affinity != 0)
    }

    fn permitted(&self, window: Hwnd) -> Option<bool> {
        rights::permitted(self.owner(window).0)
    }

    fn dpi(&self, window: Hwnd) -> u32 {
        // SAFETY: plain values.
        unsafe { GetDpiForWindow(window.raw()) }
    }

    fn class(&self, window: Hwnd) -> Option<String> {
        // SAFETY: the buffer is valid for the length passed.
        name(|text| unsafe { GetClassNameW(window.raw(), text.as_mut_ptr(), text.len() as i32) }.max(0) as u32)
    }

    fn base_class(&self, window: Hwnd) -> Option<String> {
        // SAFETY: the buffer is valid for the length passed.
        name(|text| unsafe { RealGetWindowClassW(window.raw(), text.as_mut_ptr(), text.len() as u32) })
    }

    fn unicode(&self, window: Hwnd) -> bool {
        // SAFETY: plain values.
        unsafe { IsWindowUnicode(window.raw()) != 0 }
    }

    fn double_clicks(&self, window: Hwnd) -> bool {
        // SAFETY: plain values.
        unsafe { GetClassLongPtrW(window.raw(), GCL_STYLE) as u32 & CS_DBLCLKS != 0 }
    }

    fn rect(&self, window: Hwnd) -> Option<Rect> {
        let mut rect = RECT::default();
        // SAFETY: one exclusive, valid buffer.
        (unsafe { GetWindowRect(window.raw(), &mut rect) } != 0).then(|| area(rect))
    }

    fn client(&self, window: Hwnd) -> Option<Point> {
        let mut rect = RECT::default();
        // SAFETY: one exclusive, valid buffer.
        (unsafe { GetClientRect(window.raw(), &mut rect) } != 0).then_some([rect.right, rect.bottom])
    }

    fn to_client(&self, window: Hwnd, screen: Point) -> Option<Point> {
        let mut place = point(screen);
        // SAFETY: one exclusive, valid point. The result is a distance, not a
        // success, so the error code decides.
        unsafe {
            SetLastError(0);
            if MapWindowPoints(null_mut(), window.raw(), &mut place, 1) != 0 || GetLastError() == 0 {
                return Some([place.x, place.y]);
            }
            // This call does not know windows that run from right to left.
            place = point(screen);
            let mirrored = GetWindowLongPtrW(window.raw(), GWL_EXSTYLE) as u32 & WS_EX_LAYOUTRTL != 0;
            (!mirrored && ScreenToClient(window.raw(), &mut place) != 0).then_some([place.x, place.y])
        }
    }

    fn child_at(&self, window: Hwnd, client: Point) -> Option<Hwnd> {
        // SAFETY: plain values.
        some(unsafe { ChildWindowFromPointEx(window.raw(), point(client), CWP_SKIPINVISIBLE | CWP_SKIPTRANSPARENT) })
    }

    fn logical(&self, root: Hwnd, window: Hwnd, screen: Point) -> Option<(Point, bool)> {
        // SAFETY: plain values, and one exclusive, valid point per call.
        unsafe {
            let context = GetWindowDpiAwarenessContext(window.raw());
            if context.is_null() {
                return None;
            }
            if GetAwarenessFromDpiAwarenessContext(context) == DPI_AWARENESS_PER_MONITOR_AWARE {
                return Some((screen, false));
            }
            let convert = |window: Hwnd| {
                let mut place = point(screen);
                (PhysicalToLogicalPointForPerMonitorDPI(window.raw(), &mut place) != 0)
                    .then_some(([place.x, place.y], true))
            };
            // A control with the capture also gets moves outside its bounds.
            // Only a root with the same units can convert those.
            convert(window).or_else(|| {
                let same = window != root
                    && AreDpiAwarenessContextsEqual(context, GetWindowDpiAwarenessContext(root.raw())) != 0;
                convert(root).filter(|_| same)
            })
        }
    }

    fn foreground(&self) -> Option<Hwnd> {
        Directory.foreground()
    }

    fn gui(&self, thread: u32) -> Option<Gui> {
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        const BUSY: u32 = GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE;
        // SAFETY: one exclusive buffer with its size set.
        (unsafe { GetGUIThreadInfo(thread, &mut info) } != 0).then(|| Gui {
            active: some(info.hwndActive),
            focus: some(info.hwndFocus),
            capture: some(info.hwndCapture),
            busy: info.flags & BUSY != 0,
        })
    }

    fn cursor(&self) -> Option<Point> {
        let mut place = POINT::default();
        // SAFETY: one exclusive, valid buffer.
        (unsafe { GetCursorPos(&mut place) } != 0).then_some([place.x, place.y])
    }

    fn clip(&self) -> Option<Rect> {
        let mut rect = RECT::default();
        // SAFETY: one exclusive, valid buffer.
        (unsafe { GetClipCursor(&mut rect) } != 0).then(|| area(rect))
    }

    fn window_at(&self, screen: Point) -> Option<Hwnd> {
        // SAFETY: plain values.
        some(unsafe { WindowFromPoint(point(screen)) })
    }

    fn key_down(&self, key: usize) -> bool {
        // SAFETY: plain values. The high bit is the state right now.
        unsafe { GetAsyncKeyState(key as i32) < 0 }
    }

    fn swapped(&self) -> bool {
        // SAFETY: plain values.
        unsafe { GetSystemMetrics(SM_SWAPBUTTON) != 0 }
    }

    fn activity(&self) -> Option<u32> {
        let mut info = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: one exclusive buffer with its size set.
        (unsafe { GetLastInputInfo(&mut info) } != 0).then_some(info.dwTime)
    }

    fn tick(&self) -> u32 {
        // SAFETY: no arguments.
        unsafe { GetTickCount() }
    }

    fn clipboard(&self) -> u32 {
        // SAFETY: no arguments. Does not open the clipboard.
        unsafe { GetClipboardSequenceNumber() }
    }

    fn send(&self, window: Hwnd, message: Message, limit: Duration) -> Option<usize> {
        let mut answer = 0;
        let limit = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX).max(1);
        // SAFETY: every message of this area has plain numbers, never a
        // pointer. The answer goes to one exclusive, valid buffer, which
        // Windows does not touch after the call returns.
        let sent = unsafe {
            SendMessageTimeoutW(
                window.raw(),
                message.id,
                message.wparam,
                message.lparam,
                SMTO_BLOCK | SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                limit,
                &mut answer,
            )
        };
        (sent != 0).then_some(answer)
    }

    fn post(&self, window: Hwnd, message: Message) -> bool {
        // SAFETY: as in `send`. A null window would mean this thread.
        window.0 != 0 && unsafe { PostMessageW(window.raw(), message.id, message.wparam, message.lparam) } != 0
    }

    fn notify(&self, window: Hwnd, message: Message) -> bool {
        // SAFETY: as in `send`.
        window.0 != 0 && unsafe { SendNotifyMessageW(window.raw(), message.id, message.wparam, message.lparam) } != 0
    }

    fn post_thread(&self, thread: u32, message: Message) -> bool {
        // SAFETY: as in `send`.
        thread != 0 && unsafe { PostThreadMessageW(thread, message.id, message.wparam, message.lparam) } != 0
    }

    fn drain(&self, limit: Duration) {
        // The job is queued behind every event that has already arrived.
        if let Some(observer) = &self.observer {
            observer.run(limit, || ());
        }
    }

    fn pause(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// The queue of the thread that made it.
struct Own;

impl Queue for Own {
    fn open(&self) {
        let mut message = MSG::default();
        // SAFETY: one exclusive, valid buffer. Nothing is taken out.
        unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE) };
    }

    fn attach(&self, thread: u32, on: bool) -> bool {
        // SAFETY: plain values.
        unsafe { AttachThreadInput(GetCurrentThreadId(), thread, on.into()) != 0 }
    }

    fn table(&self) -> Option<[u8; 256]> {
        let mut table = [0; 256];
        // SAFETY: Windows writes exactly 256 bytes.
        (unsafe { GetKeyboardState(table.as_mut_ptr()) } != 0).then_some(table)
    }

    fn set(&self, table: &[u8; 256]) -> bool {
        // SAFETY: Windows reads exactly 256 bytes.
        unsafe { SetKeyboardState(table.as_ptr()) != 0 }
    }

    fn down(&self, key: usize) -> bool {
        // SAFETY: plain values.
        unsafe { GetKeyState(key as i32) < 0 }
    }

    fn capture(&self) -> Option<Hwnd> {
        // SAFETY: no arguments.
        some(unsafe { GetCapture() })
    }

    fn release_capture(&self) -> bool {
        // SAFETY: no arguments.
        unsafe { ReleaseCapture() != 0 }
    }
}

fn reader() -> Arc<dyn Win32> {
    Arc::new(Live { observer: None })
}

impl Helpers for Live {
    fn borrow(&self, loan: Loan, events: &Arc<Events>, limit: Duration) -> Result<Option<Box<dyn Borrowed>>> {
        queue::borrow(reader(), Box::new(|| Box::new(Own)), loan, events, limit)
    }

    fn uncapture(&self, loan: Loan, limit: Duration) -> Result<()> {
        queue::uncapture(reader(), Box::new(|| Box::new(Own)), loan, limit)
    }

    fn shield(&self, root: &Window, limit: Duration, stop: &mut dyn FnMut() -> Result<()>) -> Result<Box<dyn Shield>> {
        if limit.is_zero() {
            return Err(unavailable("there is not enough time left for a drag"));
        }
        shield::show(reader(), root, limit, stop)
    }
}

#[cfg(test)]
mod tests;
