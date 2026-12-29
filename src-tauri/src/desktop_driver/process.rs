// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Runtime/Program.cs, Sources/System/Native.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! Start and end of the driver process. Runs before anything else in `main`:
//! no window, no settings, no key and no environment variable is touched.
use super::{
    capabilities,
    directory::{win32 as directory, Windows},
    observer::Observer,
    request,
    screen::win32 as screen,
    serve,
    session::{Context, Session},
    stream,
    wire::{Code, Failure, Permits, Result},
};
use crate::accessibility::Door;
use std::{
    ffi::OsString,
    fs::File,
    os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle},
    rc::Rc,
    sync::Arc,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, DuplicateHandle, GetLastError, DUPLICATE_SAME_ACCESS, ERROR_INVALID_PARAMETER,
        INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    },
    Storage::FileSystem::{GetFileType, FILE_TYPE_PIPE},
    System::{
        Console::{GetStdHandle, SetStdHandle, STD_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
        },
        Threading::{
            GetCurrentProcess, GetCurrentProcessId, OpenProcess, TerminateProcess, WaitForSingleObject, INFINITE,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        },
    },
    UI::HiDpi::{
        GetAwarenessFromDpiAwarenessContext, GetThreadDpiAwarenessContext, SetProcessDpiAwarenessContext,
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, DPI_AWARENESS_PER_MONITOR_AWARE,
    },
};

/// The one argument of the driver process. The package check looks for this
/// text in the finished program: only a program with its own driver has it.
pub(crate) const DRIVER: &str = "--desktop-driver";

const REFUSED: i32 = 2;
const FAILED: i32 = 1;
/// Longer than the clean-up of any input needs. In a covered window that hangs
/// this can take 4.5 seconds, all its limits added up.
const LAST_MOMENT: Duration = Duration::from_secs(5);

/// The exit code if this start was for the driver, else `None`. A wrong
/// start never falls through to the app.
pub fn run() -> Option<i32> {
    let mut arguments = std::env::args_os().skip(1);
    let mode = arguments.next()?;
    let rest: Vec<OsString> = arguments.collect();
    if mode != DRIVER && mode != stream::MODE {
        return None;
    }
    if !crate::libraries::load() {
        return Some(REFUSED);
    }
    Some(if mode == stream::MODE {
        stream::run(&rest)
    } else if rest.is_empty() {
        drive()
    } else {
        REFUSED
    })
}

fn drive() -> i32 {
    // A panic message can hold text from the screen.
    std::panic::set_hook(Box::new(|_| {}));
    let Some((input, output)) = pipes() else {
        return REFUSED;
    };
    let aware = physical_pixels();
    let _com = directory::Com::enter();
    let Ok(parent) = Parent::find() else {
        return REFUSED;
    };
    let start = move |id: String, permits: Permits| {
        if !aware {
            return Err(Failure::new(
                Code::DesktopUnavailable,
                "Windows did not give this process physical pixels",
            ));
        }
        session(id, permits)
    };
    let served = serve::run(
        input,
        output,
        Arc::new(request::System),
        capabilities,
        Box::new(start),
        |stop| {
            let Some(parent) = parent else { return };
            // Usually the pipe says it first. It stays open if the app was
            // killed while another of its children held a copy.
            let _ = std::thread::Builder::new().name("driver-parent".into()).spawn(move || {
                parent.wait();
                end_soon();
                stop();
            });
        },
        end_soon,
    );
    if served.is_ok() {
        0
    } else {
        FAILED
    }
}

fn session(id: String, permits: Permits) -> Result<Session> {
    let observer = Arc::new(Observer::start()?);
    let windows = Windows::new(id.clone(), Arc::new(directory::Live), observer.registry().clone());
    let desktop = Rc::new(screen::Live::new(observer.power().clone()));
    let mut cx = Context::new(windows, desktop);
    cx.observer = Some(observer);
    cx.door = Door::new(permits.pixels_only);
    Ok(Session::new(id, permits.global_input, cx))
}

/// Nobody is left to read a reply. A call that hangs in another program must
/// not keep this process alive. Until then held input is still released.
fn end_soon() {
    let _ = std::thread::Builder::new().name("driver-end".into()).spawn(|| {
        std::thread::sleep(LAST_MOMENT);
        // SAFETY: ends this process only, without running any more code.
        unsafe { TerminateProcess(GetCurrentProcess(), FAILED as u32) };
    });
}

/// Takes both standard pipes away from the rest of the program, so that no
/// stray print can end up between two replies. Anything but a pipe is refused:
/// this mode is not for a console.
pub(super) fn pipes() -> Option<(File, File)> {
    let take = |which: STD_HANDLE| {
        // SAFETY: plain values. The copy is owned unless the call failed. The
        // original is closed once, after nobody can find it any more.
        unsafe {
            let handle = GetStdHandle(which);
            if handle.is_null() || handle == INVALID_HANDLE_VALUE || GetFileType(handle) != FILE_TYPE_PIPE {
                return None;
            }
            let (own, mut copy) = (GetCurrentProcess(), std::ptr::null_mut());
            if DuplicateHandle(own, handle, own, &mut copy, 0, 0, DUPLICATE_SAME_ACCESS) == 0 {
                return None;
            }
            SetStdHandle(which, std::ptr::null_mut());
            CloseHandle(handle);
            Some(File::from_raw_handle(copy))
        }
    };
    Some((take(STD_INPUT_HANDLE)?, take(STD_OUTPUT_HANDLE)?))
}

/// Without this Windows would report scaled coordinates, and a click would
/// land somewhere else. Must run before the first window call.
pub(super) fn physical_pixels() -> bool {
    // SAFETY: plain values. The answer of the first call is not enough: it also
    // fails when the process already is what we want. Both per-monitor modes
    // have the same coordinates. Wine 9 only knows the older one.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext()) == DPI_AWARENESS_PER_MONITOR_AWARE
    }
}

/// The app that started us.
pub(super) struct Parent(OwnedHandle);

/// The app ended before we could look.
pub(super) struct Gone;

impl Parent {
    /// `None` when Windows does not say. Then only the pipe and the app's job
    /// object end this process, as before.
    pub(super) fn find() -> std::result::Result<Option<Self>, Gone> {
        // SAFETY: a plain call. The snapshot is owned unless it failed.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot.is_null() || snapshot == INVALID_HANDLE_VALUE {
            return Ok(None);
        }
        // SAFETY: a new handle that nobody else owns or closes.
        let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        // SAFETY: an owned snapshot and one entry that knows its own size.
        let own = unsafe { GetCurrentProcessId() };
        // SAFETY: as above.
        let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } != 0;
        while more && entry.th32ProcessID != own {
            // SAFETY: as above.
            more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } != 0;
        }
        if !more || entry.th32ParentProcessID == 0 {
            return Ok(None);
        }
        // SAFETY: a plain call. The result is owned unless it is null.
        let process = unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                entry.th32ParentProcessID,
            )
        };
        if process.is_null() {
            // SAFETY: no arguments. The failed call was the last one.
            return match unsafe { GetLastError() } {
                ERROR_INVALID_PARAMETER => Err(Gone),
                _ => Ok(None),
            };
        }
        // SAFETY: a new handle that nobody else owns or closes.
        let parent = Self(unsafe { OwnedHandle::from_raw_handle(process) });
        // The number may already belong to a later process.
        // SAFETY: this handle means "myself", is always open and is not closed.
        let ours = directory::created(unsafe { BorrowedHandle::borrow_raw(GetCurrentProcess()) });
        match (directory::created(parent.0.as_handle()), ours) {
            (Some(theirs), Some(ours)) if theirs > ours => Err(Gone),
            (Some(_), Some(_)) => Ok(Some(parent)),
            _ => Ok(None),
        }
    }

    /// Returns only when the process has ended.
    pub(super) fn wait(&self) {
        // SAFETY: an owned handle.
        while unsafe { WaitForSingleObject(self.0.as_raw_handle(), INFINITE) } != WAIT_OBJECT_0 {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

/// The process id of the app, for a counter that both can find.
#[cfg(test)]
pub(crate) fn parent_for_test() -> Option<u32> {
    let parent = Parent::find().ok()??;
    // SAFETY: an owned handle.
    match unsafe { windows_sys::Win32::System::Threading::GetProcessId(parent.0.as_raw_handle()) } {
        0 => None,
        id => Some(id),
    }
}

#[cfg(test)]
pub(crate) mod tests;
