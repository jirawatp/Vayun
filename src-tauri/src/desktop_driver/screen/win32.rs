// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/System/Native.cs, Sources/System/NativeNullForegroundDesktop.cs, Sources/Control/NativeDragInputWin32.cs, Sources/Control/NativePointerWin32.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! The real desktop behind `Desktop`.
use super::{Desktop, Layout, Lease, Power, Rect};
use crate::desktop_driver::{
    request::Request,
    wire::{Code, Failure, Result},
};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null_mut,
    sync::Arc,
};
use windows_sys::Win32::{
    Foundation::{CompareObjectHandles, LocalFree, HANDLE, LPARAM, RECT, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW},
    Security::{Authorization::ConvertSidToStringSidW, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER},
    System::{
        RemoteDesktop::{
            ProcessIdToSessionId, WTSActive, WTSConnectState, WTSFreeMemory, WTSQuerySessionInformationW,
            WTSSessionInfoEx, WTS_INFO_CLASS,
        },
        StationsAndDesktops::{
            CloseDesktop, GetThreadDesktop, GetUserObjectInformationW, OpenInputDesktop, DESKTOP_READOBJECTS, HDESK,
            UOI_NAME,
        },
        Threading::{
            CreateMutexW, GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, OpenProcessToken, ReleaseMutex,
            WaitForSingleObject,
        },
    },
    UI::WindowsAndMessaging::{
        GetForegroundWindow, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    },
};

/// Its answers are about the calling thread, so call it where the input or
/// the capture runs.
pub(crate) struct Live {
    power: Arc<Power>,
}

impl Live {
    pub(crate) fn new(power: Arc<Power>) -> Self {
        Self { power }
    }
}

struct InputDesktop(HDESK);

impl Drop for InputDesktop {
    fn drop(&mut self) {
        // SAFETY: opened by `interactive` and closed once.
        unsafe { CloseDesktop(self.0) };
    }
}

fn desktop_name(desktop: HDESK) -> Option<Vec<u16>> {
    let mut name = [0u16; 256];
    let mut bytes = 0;
    // SAFETY: the buffer is valid for the number of bytes passed.
    let read = unsafe {
        GetUserObjectInformationW(
            desktop,
            UOI_NAME,
            name.as_mut_ptr().cast(),
            size_of_val(&name) as u32,
            &mut bytes,
        )
    };
    let name: Vec<u16> = name.into_iter().take_while(|unit| *unit != 0).collect();
    (read != 0 && !name.is_empty()).then_some(name)
}

/// Memory from the terminal service, at least as long as it says.
struct SessionInfo(*mut u16, usize);

impl Drop for SessionInfo {
    fn drop(&mut self) {
        // SAFETY: allocated by the query below and freed once.
        unsafe { WTSFreeMemory(self.0.cast()) };
    }
}

impl SessionInfo {
    fn read(session: u32, class: WTS_INFO_CLASS) -> Option<Self> {
        let (mut data, mut bytes) = (null_mut(), 0);
        // SAFETY: two exclusive, valid buffers. A null server is this computer.
        let read = unsafe { WTSQuerySessionInformationW(null_mut(), session, class, &mut data, &mut bytes) };
        // Owned even after a failure, so that it is freed.
        let info = (!data.is_null()).then_some(Self(data, bytes as usize))?;
        (read != 0).then_some(info)
    }

    /// The first `count` numbers, if there are that many. Session names and
    /// user names further back are never read.
    fn numbers(&self, count: usize) -> Option<Vec<u32>> {
        // SAFETY: the length was checked against what Windows allocated.
        (self.1 >= count * 4).then(|| {
            (0..count)
                .map(|n| unsafe { self.0.cast::<u32>().add(n).read_unaligned() })
                .collect()
        })
    }
}

/// `WTSINFOEXW` on 64 bit: level, padding, then session id, state and lock
/// flag. The lock flag is 1 for unlocked.
fn unlocked(info: &[u32], session: u32) -> bool {
    matches!(info, [1, _, id, state, 1, ..] if *id == session && *state == WTSActive as u32)
}

/// Between two foreground windows there is none for a moment. Then the
/// session itself must say that it is active and unlocked.
fn active_session(input: HDESK, own: HDESK) -> bool {
    let mut session = u32::MAX;
    // SAFETY: two desktop handles that are open now, and one valid buffer.
    let known = unsafe {
        CompareObjectHandles(input, own) != 0 && ProcessIdToSessionId(GetCurrentProcessId(), &mut session) != 0
    };
    if !known || session == u32::MAX {
        return false;
    }
    let numbers = |class, count| SessionInfo::read(session, class).and_then(|info| info.numbers(count));
    numbers(WTSConnectState, 1).is_some_and(|state| state == [WTSActive as u32])
        && numbers(WTSSessionInfoEx, 5).is_some_and(|info| unlocked(&info, session))
}

unsafe extern "system" fn display(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> i32 {
    // SAFETY: `layout` passes its own list and waits for the enumeration,
    // which calls back on the same thread.
    let list = unsafe { &mut *(list as *mut Vec<Option<(String, Rect)>>) };
    let mut info = MONITORINFOEXW {
        monitorInfo: MONITORINFO {
            cbSize: size_of::<MONITORINFOEXW>() as u32,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: the size field says that the buffer is the longer struct.
    let read = unsafe { GetMonitorInfoW(monitor, std::ptr::from_mut(&mut info).cast()) } != 0;
    let name: Vec<u16> = info.szDevice.iter().copied().take_while(|unit| *unit != 0).collect();
    let area = rect(info.monitorInfo.rcMonitor);
    list.push(String::from_utf16(&name).ok().filter(|_| read).map(|name| (name, area)));
    1
}

fn rect(area: RECT) -> Rect {
    Rect {
        left: area.left,
        top: area.top,
        right: area.right,
        bottom: area.bottom,
    }
}

const NO_LEASE: Failure = Failure::new(Code::DesktopUnavailable, "the right to send input could not be taken");

/// The person's own name in the lock, so that two people on one computer do
/// not wait for each other. All computer-use drivers use this name.
fn lease_name() -> Option<Vec<u16>> {
    // Room for the struct and the longest possible SID. Aligned for both.
    let mut user = [0u64; 32];
    let mut name = Vec::new();
    // SAFETY: the token is owned as soon as it is known to be open. The buffer
    // is large and aligned enough and outlives the pointer into it. The text
    // is copied up to its end mark and freed once.
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut length = 0;
        let size = size_of_val(&user) as u32;
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            user.as_mut_ptr().cast(),
            size,
            &mut length,
        ) == 0
        {
            return None;
        }
        let mut text = null_mut();
        let sid = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        if ConvertSidToStringSidW(sid, &mut text) == 0 || text.is_null() {
            return None;
        }
        name.extend("Local\\ComputerUse-".encode_utf16());
        let mut next = text;
        while *next != 0 {
            name.push(*next);
            next = next.add(1);
        }
        LocalFree(text.cast());
    }
    name.push(0);
    Some(name)
}

/// Not `Send`: Windows lets only the thread that waited release it.
struct Held {
    mutex: OwnedHandle,
    held: bool,
    _thread: std::marker::PhantomData<*const ()>,
}

impl Lease for Held {
    fn release(&mut self) -> bool {
        if !std::mem::take(&mut self.held) {
            return true;
        }
        // SAFETY: an owned mutex that this thread holds.
        unsafe { ReleaseMutex(self.mutex.as_raw_handle()) != 0 }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.release();
    }
}

fn acquire(name: &[u16], request: &Request) -> Result<Held> {
    // SAFETY: the name ends with a zero. The result is owned unless it is null.
    let mutex: HANDLE = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if mutex.is_null() {
        return Err(NO_LEASE);
    }
    let mut lease = Held {
        // SAFETY: a new handle that nobody else owns or closes.
        mutex: unsafe { OwnedHandle::from_raw_handle(mutex) },
        held: false,
        _thread: std::marker::PhantomData,
    };
    loop {
        request.check()?;
        // SAFETY: an owned mutex. No longer than the next look at the request.
        match unsafe { WaitForSingleObject(lease.mutex.as_raw_handle(), 25) } {
            // Abandoned: another driver died with it. Now it is ours.
            WAIT_OBJECT_0 | WAIT_ABANDONED => {
                lease.held = true;
                request.check()?;
                return Ok(lease);
            }
            WAIT_TIMEOUT => {}
            _ => return Err(NO_LEASE),
        }
    }
}

impl Desktop for Live {
    fn interactive(&self) -> bool {
        // SAFETY: plain values. The result is owned unless it is null.
        let input = unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS) };
        if input.is_null() {
            return false;
        }
        let input = InputDesktop(input);
        // SAFETY: this handle belongs to the thread and must not be closed.
        let own = unsafe { GetThreadDesktop(GetCurrentThreadId()) };
        let (Some(shown), Some(ours)) = (desktop_name(input.0), desktop_name(own)) else {
            return false;
        };
        // SAFETY: no arguments.
        shown == ours && (!unsafe { GetForegroundWindow() }.is_null() || active_session(input.0, own))
    }

    fn asleep(&self) -> bool {
        self.power.asleep()
    }

    fn layout(&self) -> Result<Layout> {
        let mut displays: Vec<Option<(String, Rect)>> = Vec::new();
        // SAFETY: the list outlives the synchronous call and nobody else
        // touches it meanwhile. The other calls take plain values.
        let (complete, [left, top, width, height]) = unsafe {
            (
                EnumDisplayMonitors(
                    null_mut(),
                    std::ptr::null(),
                    Some(display),
                    std::ptr::from_mut(&mut displays) as LPARAM,
                ) != 0,
                [
                    SM_XVIRTUALSCREEN,
                    SM_YVIRTUALSCREEN,
                    SM_CXVIRTUALSCREEN,
                    SM_CYVIRTUALSCREEN,
                ]
                .map(|metric| GetSystemMetrics(metric)),
            )
        };
        let displays = displays
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .filter(|_| complete)
            .unwrap_or_default();
        let canvas = Rect {
            left,
            top,
            right: left.saturating_add(width),
            bottom: top.saturating_add(height),
        };
        Layout::new(canvas, displays)
    }

    fn lease(&self, request: &Request) -> Result<Box<dyn Lease>> {
        let name = lease_name().ok_or(NO_LEASE)?;
        Ok(Box::new(acquire(&name, request)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_driver::request::{Cancel, System};
    use std::{sync::mpsc, time::Duration};

    fn request(time: u64) -> (Request, Cancel) {
        let cancel = Cancel::default();
        let time = Duration::from_millis(time);
        (Request::new(Arc::new(System), cancel.clone(), time), cancel)
    }

    #[test]
    fn only_an_active_unlocked_session_counts() {
        assert!(unlocked(&[1, 0, 7, 0, 1], 7));
        for bad in [
            [2, 0, 7, 0, 1],
            [1, 0, 8, 0, 1],
            [1, 0, 7, 4, 1],
            [1, 0, 7, 0, 0],
            [1, 0, 7, 0, u32::MAX],
        ] {
            assert!(!unlocked(&bad, 7), "{bad:?}");
        }
        assert!(!unlocked(&[1, 0, 7, 0], 7));
    }

    #[test]
    fn the_layout_of_this_desktop_is_valid_and_stable() {
        let desktop = Live::new(Arc::default());
        let layout = desktop.layout().unwrap();
        assert_eq!(layout, desktop.layout().unwrap());
        let (_, first) = &layout.displays[0];
        assert!(layout.shows([first.left, first.top]));
    }

    /// Other threads stand in for other drivers: Windows treats both alike.
    #[test]
    fn the_lease_is_exclusive_waits_and_survives_a_dead_holder() {
        let name: Vec<u16> = format!("Local\\VayunLeaseTest-{}\0", std::process::id())
            .encode_utf16()
            .collect();
        let (held, wait) = mpsc::channel();
        let (go, gone) = mpsc::channel::<()>();
        let theirs = name.clone();
        let other = std::thread::spawn(move || {
            let mut lease = acquire(&theirs, &request(5000).0).unwrap();
            held.send(()).unwrap();
            gone.recv().unwrap();
            assert!(lease.release() && lease.release(), "twice is harmless");
            // Now die with it.
            let lease = acquire(&theirs, &request(5000).0).unwrap();
            std::mem::forget(lease);
        });
        wait.recv().unwrap();
        let late = acquire(&name, &request(80).0).err();
        assert_eq!(late.map(|f| f.code), Some(Code::DeadlineExceeded));
        let (stopped, cancel) = request(5000);
        cancel.set();
        assert_eq!(acquire(&name, &stopped).err().map(|f| f.code), Some(Code::Cancelled));
        go.send(()).unwrap();
        other.join().unwrap();
        let mut lease = acquire(&name, &request(5000).0).unwrap();
        assert!(lease.release());
    }

    #[test]
    fn the_lease_name_is_the_one_of_the_other_drivers() {
        let name = String::from_utf16(&lease_name().unwrap()).unwrap();
        assert!(name.starts_with("Local\\ComputerUse-S-1-") && name.ends_with('\0'));
        assert_eq!(name.matches('\0').count(), 1);
    }
}
