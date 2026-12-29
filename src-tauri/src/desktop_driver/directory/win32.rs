// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/System/Native.cs, Sources/Windowing/NativeWindowDiscovery.cs, Sources/Windowing/NativeWindowApplication.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! The real desktop behind `System`. Every call only reads.
use super::system::{Hwnd, Process, System};
use std::{
    ffi::c_void,
    os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle},
    ptr::without_provenance_mut,
};
use windows::{
    core::{GUID, HSTRING},
    Win32::{
        Foundation::{HWND as Window, PROPERTYKEY},
        System::{
            Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED},
            Variant::VT_LPWSTR,
        },
        UI::Shell::{
            FOLDERID_AppsFolder, IShellItem,
            PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow},
            SHCreateItemInKnownFolder, KF_FLAG_DEFAULT, SIGDN_NORMALDISPLAY,
        },
    },
};
use windows_sys::Win32::{
    Foundation::{GetLastError, SetLastError, FILETIME, HWND, LPARAM},
    Globalization::{CompareStringOrdinal, CSTR_EQUAL},
    Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
    System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE,
    },
    UI::WindowsAndMessaging::{
        EnumWindows, GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowLongPtrW, GetWindowTextW,
        GetWindowThreadProcessId, IsWindow, IsWindowVisible, GA_ROOT, GWL_EXSTYLE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    },
};

impl Hwnd {
    /// For a Windows call. Windows checks the number, nothing reads behind it.
    pub(crate) fn raw(self) -> HWND {
        without_provenance_mut::<c_void>(self.0 as usize)
    }
}

impl From<HWND> for Hwnd {
    fn from(window: HWND) -> Self {
        Self(window.addr() as isize)
    }
}

/// COM for one thread, in the apartment without a message loop.
pub(crate) struct Com(bool);

impl Com {
    pub(crate) fn enter() -> Self {
        // SAFETY: no pointer. The matching uninitialize runs on the same
        // thread, because the guard cannot be sent to another one.
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED | COINIT_DISABLE_OLE1DDE) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful call in `enter`.
            unsafe { CoUninitialize() };
        }
    }
}

/// Stateless. Several threads may use it at once.
pub(crate) struct Live;

struct Handle(OwnedHandle);

/// When a process was created, in raw FILETIME ticks. A process id is reused,
/// this pair is not.
pub(crate) fn created(process: BorrowedHandle<'_>) -> Option<u64> {
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: an open handle and four exclusive, valid buffers.
    let read = unsafe { GetProcessTimes(process.as_raw_handle(), created, exited, kernel, user) } != 0;
    let created = (u64::from(times[0].dwHighDateTime) << 32) | u64::from(times[0].dwLowDateTime);
    (read && created != 0).then_some(created)
}

impl Process for Handle {
    fn created(&self) -> Option<u64> {
        created(self.0.as_handle())
    }

    fn status(&self) -> u32 {
        // SAFETY: an owned handle. A time of zero never waits.
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) }
    }

    fn exit_code(&self) -> Option<u32> {
        let mut code = 0;
        // SAFETY: an owned handle and one exclusive, valid buffer.
        (unsafe { GetExitCodeProcess(self.0.as_raw_handle(), &mut code) } != 0).then_some(code)
    }
}

unsafe extern "system" fn collect(window: HWND, list: LPARAM) -> i32 {
    // SAFETY: `windows` passes its own vector and waits for the enumeration,
    // which calls back on the same thread.
    let list = unsafe { &mut *(list as *mut Vec<Hwnd>) };
    list.push(Hwnd::from(window));
    1
}

impl System for Live {
    fn windows(&self) -> (Vec<Hwnd>, bool) {
        let mut list: Vec<Hwnd> = Vec::with_capacity(256);
        // SAFETY: the vector outlives the synchronous call and nobody else
        // touches it meanwhile.
        let complete = unsafe { EnumWindows(Some(collect), std::ptr::from_mut(&mut list) as LPARAM) } != 0;
        (list, complete)
    }

    fn foreground(&self) -> Option<Hwnd> {
        // SAFETY: no arguments.
        let window = unsafe { GetForegroundWindow() };
        (!window.is_null()).then(|| window.into())
    }

    fn root(&self, window: Hwnd) -> Option<Hwnd> {
        // SAFETY: Windows checks the window number.
        let root = unsafe { GetAncestor(window.raw(), GA_ROOT) };
        (!root.is_null()).then(|| root.into())
    }

    fn exists(&self, window: Hwnd) -> bool {
        // SAFETY: Windows checks the window number.
        window.0 != 0 && unsafe { IsWindow(window.raw()) } != 0
    }

    fn visible(&self, window: Hwnd) -> bool {
        // SAFETY: Windows checks the window number.
        unsafe { IsWindowVisible(window.raw()) != 0 }
    }

    fn shadow(&self, window: Hwnd) -> bool {
        const STYLE: isize = (WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW) as isize;
        let mut class = [0u16; 16];
        // SAFETY: the buffer is valid for the length passed. Windows checks
        // the window number.
        let (length, style) = unsafe {
            (
                GetClassNameW(window.raw(), class.as_mut_ptr(), class.len() as i32),
                GetWindowLongPtrW(window.raw(), GWL_EXSTYLE),
            )
        };
        let class = class.get(..usize::try_from(length).unwrap_or(0)).unwrap_or_default();
        class.iter().copied().eq("SysShadow".encode_utf16()) && style & STYLE == STYLE
    }

    fn cloaked(&self, window: Hwnd) -> Option<bool> {
        let mut cloaked = 0u32;
        // SAFETY: this attribute is one DWORD, and the buffer is one.
        let answer = unsafe {
            DwmGetWindowAttribute(
                window.raw(),
                DWMWA_CLOAKED as u32,
                std::ptr::from_mut(&mut cloaked).cast(),
                size_of::<u32>() as u32,
            )
        };
        // Wine, where the tests run, does not know this attribute and never
        // cloaks a window. Windows always answers.
        #[cfg(test)]
        if answer == windows_sys::Win32::Foundation::E_NOTIMPL {
            return Some(false);
        }
        (answer == 0).then_some(cloaked != 0)
    }

    fn caption(&self, window: Hwnd) -> Option<Vec<u16>> {
        let mut text = vec![0u16; 4096];
        // Reads the stored caption, so a window that hangs does not block us.
        // SAFETY: the buffer is valid for the length passed.
        let (length, error) = unsafe {
            SetLastError(0);
            let length = GetWindowTextW(window.raw(), text.as_mut_ptr(), text.len() as i32);
            (length, GetLastError())
        };
        if length <= 0 && error != 0 {
            return None;
        }
        text.truncate(usize::try_from(length).unwrap_or(0));
        Some(text)
    }

    fn owner(&self, window: Hwnd) -> (u32, u32) {
        let mut process = 0;
        // SAFETY: one exclusive, valid buffer.
        let thread = unsafe { GetWindowThreadProcessId(window.raw(), &mut process) };
        (process, thread)
    }

    fn open(&self, pid: u32, watch: bool) -> Option<Box<dyn Process>> {
        let wait = if watch { PROCESS_SYNCHRONIZE } else { 0 };
        // SAFETY: a plain call. The result is owned below unless it is null.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | wait, 0, pid) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: a new handle that nobody else owns or closes.
        Some(Box::new(Handle(unsafe { OwnedHandle::from_raw_handle(handle) })))
    }

    fn process_name(&self, pid: u32) -> Option<String> {
        crate::native_agent::process_name(pid).ok()
    }

    fn application_id(&self, window: Hwnd) -> Option<String> {
        // System.AppUserModel.ID
        const KEY: PROPERTYKEY = PROPERTYKEY {
            fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
            pid: 5,
        };
        let _com = Com::enter();
        // SAFETY: COM is ready on this thread. The value frees itself, and the
        // text is read only for the type that has one.
        unsafe {
            let store: IPropertyStore = SHGetPropertyStoreForWindow(Window(window.raw())).ok()?;
            let value = store.GetValue(&KEY).ok()?;
            let inner = &value.Anonymous.Anonymous;
            if inner.vt != VT_LPWSTR || inner.Anonymous.pwszVal.is_null() {
                return None;
            }
            inner.Anonymous.pwszVal.to_string().ok()
        }
    }

    fn label(&self, application_id: &str) -> Option<String> {
        let _com = Com::enter();
        // SAFETY: COM is ready on this thread. The text belongs to us until it
        // is freed, and it is copied before that.
        unsafe {
            let item: IShellItem =
                SHCreateItemInKnownFolder(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, &HSTRING::from(application_id))
                    .ok()?;
            let text = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
            let label = text.to_string().ok();
            CoTaskMemFree(Some(text.0.cast()));
            label
        }
    }

    /// Makes the shell load its list of applications and says nothing about
    /// the programs of the person.
    fn first_label(&self) -> Option<&'static str> {
        Some("Vayun.NoSuchApplication")
    }

    fn same_text(&self, left: &[u16], right: &[u16]) -> bool {
        let (Ok(l), Ok(r)) = (i32::try_from(left.len()), i32::try_from(right.len())) else {
            return false;
        };
        // SAFETY: both pointers are valid for the lengths passed with them.
        unsafe { CompareStringOrdinal(left.as_ptr(), l, right.as_ptr(), r, 1) == CSTR_EQUAL }
    }

    fn app_inside(&self, frame: Hwnd) -> Option<Hwnd> {
        crate::store_app::content(frame.0 as usize).map(|app| Hwnd(app.window as isize))
    }

    fn inside(&self, window: Hwnd, child: Hwnd) -> bool {
        crate::store_app::inside(window.0 as usize, child.0 as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::null_mut;
    use windows_sys::{
        core::w,
        Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP},
    };

    #[test]
    fn a_window_of_this_process_is_read_as_it_is() {
        // SAFETY: a system class with static text, destroyed on this thread.
        let window = unsafe {
            CreateWindowExW(
                0,
                w!("STATIC"),
                w!("Reçu – ฉบับร่าง"),
                WS_POPUP,
                0,
                0,
                20,
                20,
                null_mut(),
                null_mut(),
                null_mut(),
                std::ptr::null(),
            )
        };
        let hwnd = Hwnd::from(window);
        assert!(Live.exists(hwnd) && !Live.visible(hwnd) && !Live.shadow(hwnd));
        assert_eq!(Live.root(hwnd), Some(hwnd));
        let caption: Vec<u16> = "Reçu – ฉบับร่าง".encode_utf16().collect();
        assert_eq!(Live.caption(hwnd), Some(caption));
        let (list, complete) = Live.windows();
        assert!(complete && list.contains(&hwnd));
        let (pid, thread) = Live.owner(hwnd);
        assert_eq!(pid, std::process::id());
        assert_ne!(thread, 0);
        // SAFETY: created above on this thread.
        unsafe { DestroyWindow(window) };
        assert!(!Live.exists(hwnd));
        assert_eq!(Live.caption(hwnd), None);
        assert_eq!(Live.owner(hwnd).1, 0);
    }

    #[test]
    fn this_process_is_alive_with_one_creation_time() {
        let pid = std::process::id();
        for watch in [true, false] {
            let process = Live.open(pid, watch).unwrap();
            assert_eq!(process.created(), Live.open(pid, false).unwrap().created());
            assert!(process.created().is_some());
            assert_eq!(process.exit_code(), Some(super::super::system::STILL_ACTIVE));
        }
        assert_eq!(Live.open(pid, true).unwrap().status(), super::super::system::RUNNING);
        assert!(Live.open(0, false).is_none());
        let own = std::env::current_exe().unwrap();
        assert_eq!(
            Live.process_name(pid).as_deref(),
            own.file_stem().and_then(|stem| stem.to_str())
        );
    }

    #[test]
    fn text_is_compared_like_windows_does() {
        let units = |text: &str| text.encode_utf16().collect::<Vec<_>>();
        assert!(Live.same_text(&units("Übersicht"), &units("ÜBERSICHT")));
        assert!(!Live.same_text(&units("straße"), &units("STRASSE")));
        assert!(!Live.same_text(&units("a"), &units("ab")));
        assert!(Live.same_text(&[], &[]));
    }

    #[test]
    fn an_unknown_application_has_no_label() {
        assert_eq!(Live.label("Vayun.Test.NoSuchApplication"), None);
    }
}
