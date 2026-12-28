//! One read of the main display, for a sentence said while no task runs and only with that switch on. The computer-use
//! driver reads windows alone, on purpose, so this app copies the display itself.
//!
//! * Nothing is read unless Windows says for certain that this person's desktop is unlocked and the display is on.
//! * Windows leaves protected windows black in such a copy, this app's own among them.
//! * Nothing is stored or logged. The pixels are overwritten once they are a small JPEG.
use crate::picture::{self, Order, Recipe, Source};
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;
use windows_sys::core::GUID;
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC, GetDeviceCaps, ReleaseDC,
    SelectObject, SetBrushOrgEx, SetStretchBltMode, StretchBlt, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DESKTOPHORZRES,
    DESKTOPVERTRES, DIB_RGB_COLORS, HALFTONE, HBITMAP, HDC, HGDIOBJ, SRCCOPY,
};
use windows_sys::Win32::System::Power::{
    PowerSettingRegisterNotification, DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, POWERBROADCAST_SETTING,
};
use windows_sys::Win32::System::StationsAndDesktops::{
    CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, DESKTOP_READOBJECTS, UOI_NAME,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{DEVICE_NOTIFY_CALLBACK, PBT_POWERSETTINGCHANGE};

/// "This session's display changed its state". Its module of `windows-sys` is large, and nothing else here needs it.
const GUID_SESSION_DISPLAY_STATUS: GUID = GUID::from_u128(0x2b84c20e_ad23_4ddf_93db_05ffbd7efca5);
/// The limits of a picture's source, known before anything is allocated.
const MAX_SIDE: i32 = 8192;
const MAX_PIXELS: usize = 16 * 1024 * 1024;
/// How long the first question about the display waits for its answer.
const FIRST_ANSWER: Duration = Duration::from_millis(250);

/// The main display as a small JPEG, or None. `stop` is asked again after the copy.
pub(super) fn main_display(stop: &dyn Fn() -> bool) -> Option<Vec<u8>> {
    // The desktop may be locked while it is copied, so the question comes twice.
    let may = || !stop() && person_sees_it();
    if !may() {
        return None;
    }
    let (mut pixels, width, height) = copy()?;
    let jpeg = may().then(|| {
        let source = Source::Pixels {
            data: &pixels,
            width,
            height,
            order: Order::Bgra,
        };
        picture::encode(source, &Recipe::VOICE_SCREEN, stop).ok()
    });
    pixels.fill(0);
    std::hint::black_box(&pixels);
    Some(jpeg??.into_bytes())
}

/// Whether the person has their unlocked desktop in front of them. Only a certain yes to both questions counts. The
/// driver's own check (`desktop_driver/screen`) is to replace this one.
fn person_sees_it() -> bool {
    input_desktop().as_deref() == Some("Default") && display_is_on()
}

/// The desktop that gets the person's input now. A locked session, a UAC prompt and the screen saver have another one, or
/// one that this process may not open.
fn input_desktop() -> Option<String> {
    let mut name = [0u16; 64];
    let mut needed = 0;
    // SAFETY: plain integers. A null handle is checked below, any other is closed once.
    let desktop = unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS) };
    if desktop.is_null() {
        return None;
    }
    // SAFETY: an open desktop handle, and a live buffer of the size given in bytes.
    let told = unsafe {
        GetUserObjectInformationW(
            desktop.cast(),
            UOI_NAME,
            name.as_mut_ptr().cast(),
            std::mem::size_of_val(&name) as u32,
            &mut needed,
        )
    };
    // SAFETY: the handle opened above, which nothing uses any more.
    unsafe { CloseDesktop(desktop) };
    let length = name.iter().position(|&unit| unit == 0)?;
    (told != 0).then(|| String::from_utf16(&name[..length]).ok()).flatten()
}

/// What Windows last said about this session's display: 0 is off, 1 on, 2 dimmed. None before it said anything.
struct Display {
    said: Mutex<Option<u32>>,
    news: Condvar,
}

// It lives as long as the process, as Windows may call at any time from now on.
static DISPLAY: Display = Display {
    said: Mutex::new(None),
    news: Condvar::new(),
};

impl Display {
    fn lock(&self) -> MutexGuard<'_, Option<u32>> {
        self.said.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn told(&self, state: u32) {
        *self.lock() = Some(state);
        self.news.notify_all();
    }

    /// Only "on" is a yes. No answer in time, off and dimmed are not.
    fn is_on(&self, wait: Duration) -> bool {
        let said = self
            .news
            .wait_timeout_while(self.lock(), wait, |said| said.is_none())
            .unwrap_or_else(|e| e.into_inner());
        *said.0 == Some(1)
    }
}

/// Windows calls it on a thread of its own, first with the state now.
unsafe extern "system" fn display_changed(_: *const c_void, kind: u32, setting: *const c_void) -> u32 {
    if kind == PBT_POWERSETTINGCHANGE && !setting.is_null() {
        // SAFETY: with this kind Windows passes a POWERBROADCAST_SETTING that is valid for the call, and `DataLength`
        // says how many bytes follow its header. They are read without assuming their alignment.
        unsafe {
            let setting = setting.cast::<POWERBROADCAST_SETTING>();
            let known = std::ptr::addr_of!((*setting).PowerSetting).read_unaligned();
            let length = std::ptr::addr_of!((*setting).DataLength).read_unaligned();
            if same(&known, &GUID_SESSION_DISPLAY_STATUS) && length == 4 {
                DISPLAY.told(std::ptr::addr_of!((*setting).Data).cast::<u32>().read_unaligned());
            }
        }
    }
    0
}

fn same(a: &windows_sys::core::GUID, b: &windows_sys::core::GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

fn display_is_on() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    let asked = *ASKED.get_or_init(|| {
        let mut subscription = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(display_changed),
            Context: null_mut(),
        };
        let mut handle = null_mut();
        // SAFETY: the callback has the documented signature and uses only a static. Windows copies the parameters, which
        // live through the call. The registration is kept for the life of the process.
        let error = unsafe {
            PowerSettingRegisterNotification(
                &GUID_SESSION_DISPLAY_STATUS,
                DEVICE_NOTIFY_CALLBACK,
                (&raw mut subscription).cast(),
                &mut handle,
            )
        };
        error == 0 && !handle.is_null()
    });
    asked && DISPLAY.is_on(FIRST_ANSWER)
}

/// The size of a copy within the limits: that of the display, or half of it, as for an 8K one. The picture that leaves
/// is smaller than either.
fn size(width: i32, height: i32) -> Option<(i32, i32)> {
    [1, 2].map(|by| (width / by, height / by)).into_iter().find(|(w, h)| {
        let sides = 1..=MAX_SIDE;
        sides.contains(w) && sides.contains(h) && *w as usize * *h as usize <= MAX_PIXELS
    })
}

struct Screen(HDC);
impl Drop for Screen {
    fn drop(&mut self) {
        // SAFETY: the context of the whole screen that `GetDC` gave, released once on the thread that took it.
        unsafe { ReleaseDC(null_mut(), self.0) };
    }
}

struct Memory(HDC);
impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: a memory context made here and deleted once.
        unsafe { DeleteDC(self.0) };
    }
}

struct Bitmap(HBITMAP);
impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: a bitmap made here, no longer selected anywhere, and deleted once.
        unsafe { DeleteObject(self.0) };
    }
}

/// The main display in 32 bits a pixel, from the top. The point (0, 0) is always its corner.
fn copy() -> Option<(Vec<u8>, u32, u32)> {
    // SAFETY: a null window asks for the whole screen.
    let screen = Screen(Some(unsafe { GetDC(null_mut()) }).filter(|dc| !dc.is_null())?);
    // Physical pixels, whatever scaling this thread is told.
    // SAFETY: an open context and plain integers.
    let caps = unsafe {
        (
            GetDeviceCaps(screen.0, DESKTOPHORZRES as i32),
            GetDeviceCaps(screen.0, DESKTOPVERTRES as i32),
        )
    };
    let (width, height) = size(caps.0, caps.1)?;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // from the top
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = null_mut();
    // SAFETY: an open context.
    let memory = Memory(Some(unsafe { CreateCompatibleDC(screen.0) }).filter(|dc| !dc.is_null())?);
    // SAFETY: a filled header and a live place for the address of the pixels, which belong to the bitmap.
    let bitmap = unsafe { CreateDIBSection(screen.0, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0) };
    let bitmap = Bitmap(Some(bitmap).filter(|b| !b.is_null())?);
    if bits.is_null() {
        return None;
    }
    // SAFETY: both contexts are open and the bitmap is of the size that is drawn. It is taken out again before it is
    // deleted.
    let copied = unsafe {
        let before: HGDIOBJ = SelectObject(memory.0, bitmap.0);
        if before.is_null() {
            return None;
        }
        let copied = if (width, height) == caps {
            BitBlt(memory.0, 0, 0, width, height, screen.0, 0, 0, SRCCOPY)
        } else {
            SetStretchBltMode(memory.0, HALFTONE);
            SetBrushOrgEx(memory.0, 0, 0, null_mut()); // asked for after HALFTONE
            StretchBlt(memory.0, 0, 0, width, height, screen.0, 0, 0, caps.0, caps.1, SRCCOPY)
        };
        GdiFlush();
        SelectObject(memory.0, before);
        copied != 0
    };
    // SAFETY: the bitmap lives and has exactly this many bytes at this address: 32 bits a pixel need no padding. Nothing
    // draws into it any more.
    let pixels = unsafe { std::slice::from_raw_parts_mut(bits.cast::<u8>(), width as usize * height as usize * 4) };
    let taken = copied.then(|| pixels.to_vec());
    pixels.fill(0);
    std::hint::black_box(&pixels);
    Some((taken?, width as u32, height as u32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_display_past_the_limits_is_halved_or_refused_before_anything_is_allocated() {
        for (display, copy) in [
            ((3840, 2160), Some((3840, 2160))),
            ((7680, 2160), Some((7680, 2160))),
            ((6016, 3384), Some((3008, 1692))),
            ((7680, 4320), Some((3840, 2160))),
            ((0, 1080), None),
            ((1920, 0), None),
            ((-1920, 1080), None),
            ((16_386, 2), None),
            ((1, 8193), None),
            ((16_384, 8192), None),
            ((i32::MAX, i32::MAX), None),
        ] {
            assert_eq!(size(display.0, display.1), copy, "{display:?}");
        }
    }

    fn display() -> Display {
        Display {
            said: Mutex::new(None),
            news: Condvar::new(),
        }
    }

    #[test]
    fn only_a_display_that_is_on_for_certain_is_read() {
        let shown = display();
        assert!(!shown.is_on(Duration::from_millis(1)), "Windows said nothing");
        for (state, on) in [(0, false), (1, true), (2, false), (7, false)] {
            shown.told(state);
            assert_eq!(shown.is_on(Duration::ZERO), on, "{state}");
        }
    }

    #[test]
    fn the_first_answer_is_waited_for() {
        let shown = std::sync::Arc::new(display());
        let late = shown.clone();
        let windows = std::thread::spawn(move || late.told(1));
        assert!(shown.is_on(Duration::from_secs(5)));
        windows.join().unwrap();
    }

    #[test]
    fn nothing_is_read_once_it_is_stopped() {
        let asked = Cell::new(0);
        let stop = || {
            asked.set(asked.get() + 1);
            true
        };
        assert!(main_display(&stop).is_none());
        assert_eq!(asked.get(), 1, "it was stopped before the first question to Windows");
    }

    // Wine has a desktop of this name too, so the call itself is known to work.
    #[test]
    fn the_input_desktop_has_a_name() {
        assert_eq!(input_desktop().as_deref(), Some("Default"));
    }
}
