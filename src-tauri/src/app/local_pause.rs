//! One tray gesture and a physical key in a visible, short-lived native
//! dialog. No global shortcut, keyboard hook, automatic mic or WebView API.
use super::{demo_from_env, window, AppHandle, Core, Manager, SettingsStore, BAR};
use std::ptr::null;
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::{
            GetCurrentInputMessageSource, KeyboardAndMouse::VK_F8, IMDT_KEYBOARD, IMO_HARDWARE, INPUT_MESSAGE_SOURCE,
        },
        WindowsAndMessaging::{
            DialogBoxIndirectParamW, EndDialog, GetForegroundWindow, MessageBoxW, SetTimer, DS_CENTER, DS_MODALFRAME,
            MB_ICONINFORMATION, MB_OK, WA_INACTIVE, WM_ACTIVATE, WM_CLOSE, WM_COMMAND, WM_INITDIALOG, WM_KEYDOWN,
            WM_TIMER, WS_CAPTION, WS_CHILD, WS_POPUP, WS_SYSMENU, WS_VISIBLE,
        },
    },
};

const ALLOW: isize = 0x564159;
const TITLE: &str = "Vayun - Local pause words";
const PROMPT: &str = "Use the microphone for this task only?\r\n\r\n\
    Press F8 on your keyboard within 20 seconds to allow. Press Esc to cancel.\r\n\r\n\
    Say \"pause\", \"stop\" or \"wait\" to pause. Audio stays on this computer. \
    Listening ends on pause or task end. Select this tray item again to turn it off.";

pub(super) fn enabled() -> bool {
    std::env::var_os("VAYUN_LOCAL_PAUSE").is_some_and(|value| value == "1") && !demo_from_env()
}

fn physical(source: INPUT_MESSAGE_SOURCE, key: WPARAM, flags: LPARAM, foreground: bool) -> bool {
    foreground
        && key == usize::from(VK_F8)
        && flags & (1 << 30) == 0
        && source.deviceType == IMDT_KEYBOARD
        && source.originId == IMO_HARDWARE
}

unsafe extern "system" fn dialog(hwnd: HWND, msg: u32, key: WPARAM, flags: LPARAM) -> isize {
    // SAFETY: Windows supplies a live dialog for this synchronous callback.
    // Only a fresh physical F8 in the foreground can yield ALLOW. Clicking,
    // sending WM_COMMAND, a failed origin query or losing focus never can.
    unsafe {
        let result = match msg {
            WM_INITDIALOG => {
                if SetTimer(hwnd, 1, 20_000, None) != 0 {
                    return 1;
                }
                0
            }
            WM_KEYDOWN if key == usize::from(VK_F8) => {
                let mut source = INPUT_MESSAGE_SOURCE::default();
                if GetCurrentInputMessageSource(&mut source) != 0
                    && physical(source, key, flags, GetForegroundWindow() == hwnd)
                {
                    ALLOW
                } else {
                    0
                }
            }
            WM_ACTIVATE if (key & 0xffff) as u32 == WA_INACTIVE => 0,
            WM_CLOSE | WM_COMMAND | WM_TIMER => 0,
            _ => return 0,
        };
        EndDialog(hwnd, result);
        1
    }
}

// A standard DLGTEMPLATE and one noninteractive STATIC control. Windows
// requires DWORD alignment even though the variable fields are UTF-16.
fn template() -> Vec<u32> {
    let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | (DS_CENTER | DS_MODALFRAME) as u32;
    let mut words = vec![style as u16, (style >> 16) as u16, 0, 0, 1, 0, 0, 256, 120, 0, 0];
    words.extend(TITLE.encode_utf16().chain([0]));
    words.resize(words.len().next_multiple_of(2), 0);
    let text = WS_CHILD | WS_VISIBLE;
    words.extend([
        text as u16,
        (text >> 16) as u16,
        0,
        0,
        10,
        8,
        236,
        104,
        0xffff,
        0xffff,
        0x82,
    ]);
    words.extend(PROMPT.encode_utf16().chain([0, 0]));
    words.resize(words.len().next_multiple_of(2), 0);
    words
        .as_chunks::<2>()
        .0
        .iter()
        .map(|w| u32::from(w[0]) | (u32::from(w[1]) << 16))
        .collect()
}

fn confirm(owner: HWND) -> bool {
    let data = template();
    // SAFETY: aligned complete template stays live for the modal call.
    // No callback data or pointers survive the dialog's destruction.
    unsafe {
        let module = GetModuleHandleW(null());
        !module.is_null() && DialogBoxIndirectParamW(module, data.as_ptr().cast(), owner, Some(dialog), 0) == ALLOW
    }
}

pub(super) fn choose(app: &AppHandle) {
    static SHOWING: AtomicBool = AtomicBool::new(false);
    if !enabled() || SHOWING.swap(true, Ordering::AcqRel) {
        return;
    }
    let core = app.state::<Core>();
    let allowed = || {
        let profile = core.store.load();
        enabled()
            && !profile.private_mode
            && !profile.mic_on
            && profile.voice_on != Some(true)
            && !profile.voice_approvals
            && profile.pause_on_input
            && !core.agent_keys.load(Ordering::Acquire)
    };
    let result = core.agent.toggle_local_pause(|| {
        let Some(bar) = window(app, BAR).filter(|bar| bar.is_visible().unwrap_or(false)) else {
            return false;
        };
        let Ok(handle) = bar.hwnd() else { return false };
        allowed() && confirm(handle.0) && allowed() && bar.is_visible().unwrap_or(false)
    });
    if let Err(reason) = result {
        let message: Vec<_> = reason.encode_utf16().chain([0]).collect();
        let title: Vec<_> = TITLE.encode_utf16().chain([0]).collect();
        // SAFETY: fixed, NUL-terminated diagnostics. No permission button.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                message.as_ptr(),
                title.as_ptr(),
                MB_ICONINFORMATION | MB_OK,
            );
        }
    }
    SHOWING.store(false, Ordering::Release);
}

#[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::Input::{IMDT_MOUSE, IMO_INJECTED, IMO_SYSTEM, IMO_UNAVAILABLE};

    #[test]
    fn consent_requires_a_real_fresh_f8_in_the_visible_prompt() {
        let key = usize::from(VK_F8);
        let mut source = INPUT_MESSAGE_SOURCE {
            deviceType: IMDT_KEYBOARD,
            originId: IMO_HARDWARE,
        };
        assert!(physical(source, key, 0, true));
        assert!(!physical(source, key, 1 << 30, true));
        assert!(!physical(source, key, 0, false));
        assert!(!physical(source, 13, 0, true));
        source.deviceType = IMDT_MOUSE;
        assert!(!physical(source, key, 0, true));
        source.deviceType = IMDT_KEYBOARD;
        for origin in [IMO_INJECTED, IMO_SYSTEM, IMO_UNAVAILABLE] {
            source.originId = origin;
            assert!(!physical(source, key, 0, true));
        }
    }

    #[test]
    fn confirmation_has_one_static_control_and_no_default_approval_button() {
        let bytes: Vec<u8> = template().into_iter().flat_map(u32::to_le_bytes).collect();
        let offset = (22 + (TITLE.encode_utf16().count() + 1) * 2).next_multiple_of(4);
        assert_eq!(bytes[8..10], [1, 0]);
        assert_eq!(bytes[offset + 18..offset + 22], [255, 255, 0x82, 0]);
        assert_eq!(&bytes[bytes.len() - 4..], &[0; 4]);
    }
}
