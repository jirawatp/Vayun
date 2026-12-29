//! Verify an already focused, standard Unicode edit control. Never attach
//! input queues, restore focus, read editor text, or open the clipboard.
use super::{bounds, BackgroundWindow, Receiver, Result, STALE};
use std::mem::size_of;
use windows_sys::Win32::{
    Foundation::{GetLastError, SetLastError, HWND},
    UI::{
        Input::KeyboardAndMouse::IsWindowEnabled,
        WindowsAndMessaging::{
            GetAncestor, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetLastActivePopup, GetWindow,
            GetWindowLongW, GetWindowThreadProcessId, IsWindowUnicode, IsWindowVisible, RealGetWindowClassW,
            SendMessageTimeoutW, ES_PASSWORD, ES_READONLY, GA_ROOT, GA_ROOTOWNER, GUITHREADINFO, GUI_CARETBLINKING,
            GWL_EXSTYLE, GWL_STYLE, GW_ENABLEDPOPUP, GW_OWNER, SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_ERRORONEXIT,
            WS_CHILD, WS_DISABLED, WS_EX_DLGMODALFRAME, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
        },
    },
};

// User32 declarations in the optional DataExchange and Controls bindings.
#[link(name = "user32")]
unsafe extern "system" {
    fn GetClipboardSequenceNumber() -> u32;
}
const EM_GETPASSWORDCHAR: u32 = 0x00d2;
const MASK_TIMEOUT_MS: u32 = 25;

#[derive(Clone, PartialEq, Eq)]
struct Control {
    hwnd: usize,
    thread: u32,
    clipboard: u32,
    area: [i32; 4],
}

/// What the person's own window has. All zero for a look beside the person,
/// which leaves it out, like the number of the clipboard.
#[derive(Clone, Default, PartialEq, Eq)]
struct Desktop {
    front: usize,
    owner: u32,
    thread: u32,
    focus: usize,
    cursor: [i32; 2],
}

#[derive(Clone, PartialEq, Eq)]
pub(in crate::native_agent::desktop) struct Editor {
    control: Control,
    path: Receiver,
    desktop: Desktop,
}

impl Editor {
    pub(in crate::native_agent::desktop) fn handle(&self) -> usize {
        self.control.hwnd
    }

    /// Its place from the window's top left corner.
    pub(super) fn area(&self) -> [i32; 4] {
        self.control.area
    }

    pub(in crate::native_agent::desktop) fn location(&self) -> String {
        let [x, y, width, height] = self.control.area;
        format!("Text field at ({x}, {y}) from the window's top left, {width} × {height} px")
    }

    // Clicking the permission prompt can move the cursor and foreground.
    // Once delivery starts, compare the entire Editor for each unit.
    pub(in crate::native_agent::desktop) fn same_control(&self, other: &Self) -> bool {
        self.control == other.control && self.path == other.path
    }
}

fn geometry([x, y, r, b]: [i32; 4], [left, top, right, bottom]: [i32; 4]) -> Result<([i32; 4], [i32; 2])> {
    if x < left || y < top || r > right || b > bottom || x >= r || y >= b {
        return Err(STALE);
    }
    let w = r.checked_sub(x).ok_or(STALE)?;
    let h = b.checked_sub(y).ok_or(STALE)?;
    let area = [
        x.checked_sub(left).ok_or(STALE)?,
        y.checked_sub(top).ok_or(STALE)?,
        w,
        h,
    ];
    Ok((area, [x + w / 2, y + h / 2]))
}

fn acceptable(class: &str, actual: &str, style: u32, unicode: bool) -> bool {
    unicode
        && ["Edit", "RichEdit20W", "RichEdit50W"]
            .iter()
            .any(|name| class.eq_ignore_ascii_case(name))
        && class.eq_ignore_ascii_case(actual)
        && style & (WS_CHILD | WS_VISIBLE) == (WS_CHILD | WS_VISIBLE)
        && style & (WS_DISABLED | WS_POPUP | (ES_PASSWORD | ES_READONLY) as u32) == 0
}

fn ordinary_window(hwnd: HWND) -> bool {
    // SAFETY: zero extended style is valid only when the query succeeded.
    unsafe {
        SetLastError(0);
        let flags = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        (flags != 0 || GetLastError() == 0)
            && flags & (WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_DLGMODALFRAME)
                == 0
            && IsWindowVisible(hwnd) != 0
            && IsWindowEnabled(hwnd) != 0
    }
}

fn check_class(hwnd: HWND) -> Result<()> {
    let mut name = [0u16; 64];
    let mut real = [0u16; 64];
    // SAFETY: the HWND is borrowed. Neither class query reads control text.
    unsafe {
        let n = GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32) as usize;
        let m = RealGetWindowClassW(hwnd, real.as_mut_ptr(), real.len() as u32) as usize;
        if n >= name.len() - 1
            || m >= real.len() - 1
            || !acceptable(
                &String::from_utf16(&name[..n]).map_err(|_| STALE)?,
                &String::from_utf16(&real[..m]).map_err(|_| STALE)?,
                GetWindowLongW(hwnd, GWL_STYLE) as u32,
                IsWindowUnicode(hwnd) != 0,
            )
        {
            return Err(STALE);
        }
    }
    Ok(())
}

fn unmasked(hwnd: HWND) -> bool {
    // A control can enable masking independently of its creation style.
    // Query only that property, once, without reentrancy or retries. Failure
    // and a nonzero mask are both refusals. Never retain the mask value.
    let mut mask = usize::MAX;
    // SAFETY: a bounded scalar query, no pointers passed to the other process.
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd,
            EM_GETPASSWORDCHAR,
            0,
            0,
            SMTO_BLOCK | SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
            MASK_TIMEOUT_MS,
            &mut mask,
        )
    };
    known_plain(ok, mask)
}

fn known_plain(reply: isize, mask: usize) -> bool {
    reply != 0 && mask == 0
}

fn quiet(gui: &GUITHREADINFO, active: HWND) -> bool {
    !active.is_null()
        && gui.hwndActive == active
        && !gui.hwndFocus.is_null()
        && gui.hwndCapture.is_null()
        && gui.hwndMenuOwner.is_null()
        && gui.hwndMoveSize.is_null()
        && gui.flags & !GUI_CARETBLINKING == 0
}

fn queue(thread: u32, active: HWND) -> Result<GUITHREADINFO> {
    let mut gui = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: nonzero thread, initialized size, caller-owned output.
    if thread == 0 || unsafe { GetGUIThreadInfo(thread, &mut gui) } == 0 || !quiet(&gui, active) {
        return Err(STALE);
    }
    Ok(gui)
}

fn snapshot(window: &BackgroundWindow, beside: bool) -> Result<(Control, Desktop, [i32; 2])> {
    let root = window.hwnd as HWND;
    let (mut owner, mut pid, mut child) = (0, 0, 0);
    // SAFETY: only borrowed HWNDs and writable local PID outputs. No queue
    // attachment or window activation. Check both threads independently.
    unsafe {
        let front = if beside {
            super::beside::front()
        } else {
            GetForegroundWindow()
        };
        let front_thread = GetWindowThreadProcessId(front, &mut owner);
        let thread = GetWindowThreadProcessId(root, &mut pid);
        let clipboard = if beside { 0 } else { GetClipboardSequenceNumber() };
        let style = GetWindowLongW(root, GWL_STYLE) as u32;
        if owner == 0
            || owner == pid
            || pid == 0
            || pid != window.pid
            || pid == std::process::id()
            || thread == front_thread
            || (clipboard == 0 && !beside)
            || !ordinary_window(root)
            || style & (WS_POPUP | WS_CHILD | WS_VISIBLE) != WS_VISIBLE
            || GetAncestor(root, GA_ROOTOWNER) != root
            || !GetWindow(root, GW_OWNER).is_null()
            || GetWindow(root, GW_ENABLEDPOPUP) != root
            || GetLastActivePopup(root) != root
        {
            return Err(STALE);
        }
        // Recheck the root caption, never the editor's content. The
        // document can change without replacing the control or HWND.
        let mut caption = [0u16; 4096];
        let n = super::GetWindowTextW(root, caption.as_mut_ptr(), caption.len() as i32);
        if n <= 0
            || !caption[..n as usize].iter().copied().eq(window.title.encode_utf16())
            || super::IsIconic(root) != 0
            || !super::uncloaked(root)?
        {
            return Err(STALE);
        }
        let gui = queue(thread, root)?;
        let field = gui.hwndFocus;
        if field == root
            || GetWindowThreadProcessId(field, &mut child) != thread
            || child != pid
            || GetAncestor(field, GA_ROOT) != root
            || !ordinary_window(field)
            || (!gui.hwndCaret.is_null() && gui.hwndCaret != field)
        {
            return Err(STALE);
        }
        check_class(field)?;
        let (area, center) = geometry(bounds(field)?, window.rect)?;
        let control = Control {
            hwnd: field as usize,
            thread,
            clipboard,
            area,
        };
        let desktop = if beside {
            Desktop::default()
        } else {
            Desktop {
                front: front as usize,
                owner,
                thread: front_thread,
                focus: queue(front_thread, front)?.hwndFocus as usize,
                cursor: super::super::cursor()?,
            }
        };
        Ok((control, desktop, center))
    }
}

impl BackgroundWindow {
    /// `beside`: the person goes on working, so only this window has to stay
    /// as it is.
    pub(in crate::native_agent::desktop) fn editor(&self, beside: bool) -> Result<Editor> {
        let before = snapshot(self, beside)?;
        let (control, _, center) = &before;
        let path = self.receiver(*center)?;
        if !path.ends_at(control.hwnd, control.thread) || !unmasked(control.hwnd as HWND) {
            return Err(STALE);
        }
        // The metadata query can run the app's window procedure. Recheck
        // the complete path, both input queues and the clipboard sequence.
        let checked = self.receiver(*center)?;
        if path != checked || !checked.ends_at(control.hwnd, control.thread) || snapshot(self, beside)? != before {
            return Err(STALE);
        }
        let (control, desktop, _) = before;
        Ok(Editor { control, path, desktop })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admit_only_writable_unicode_editors_with_a_positive_mask_query() {
        fn transferable<T: Send + Sync + Eq + Clone>() {}
        transferable::<Editor>();
        let style = WS_VISIBLE | WS_CHILD;
        for class in ["Edit", "RichEdit20W", "RICHEDIT50W"] {
            assert!(acceptable(class, class, style, true));
            assert!(!acceptable(class, class, style, false));
            for bad in [WS_DISABLED, WS_POPUP, ES_READONLY as u32, ES_PASSWORD as u32] {
                assert!(!acceptable(class, class, style | bad, true));
            }
        }
        for class in ["", "RichEdit20A", "RichEdit", "MyEdit", "ComboBox", "Button"] {
            assert!(!acceptable(class, class, style, true));
        }
        assert!(!acceptable("Edit", "Other", style, true));
        assert!(!acceptable("Edit", "Edit", WS_VISIBLE, true));
        assert!(known_plain(1, 0));
        assert!(!known_plain(0, 0));
        assert!(!known_plain(1, 42));
        assert!(!known_plain(1, usize::MAX));
    }

    #[test]
    fn only_the_caret_may_move_or_blink_on_a_quiet_queue() {
        let active = std::ptr::without_provenance_mut(101);
        let focus = std::ptr::without_provenance_mut(102);
        let mut gui = GUITHREADINFO {
            hwndActive: active,
            hwndFocus: focus,
            ..Default::default()
        };
        assert!(quiet(&gui, active));
        gui.flags = GUI_CARETBLINKING;
        gui.rcCaret.left = 25;
        assert!(quiet(&gui, active));
        for busy in [
            GUITHREADINFO {
                hwndActive: focus,
                ..gui
            },
            GUITHREADINFO {
                hwndFocus: std::ptr::null_mut(),
                ..gui
            },
            GUITHREADINFO {
                hwndCapture: focus,
                ..gui
            },
            GUITHREADINFO {
                hwndMoveSize: active,
                ..gui
            },
            GUITHREADINFO {
                hwndMenuOwner: active,
                ..gui
            },
            GUITHREADINFO { flags: 4, ..gui },
        ] {
            assert!(!quiet(&busy, active));
        }
    }

    #[test]
    fn location_uses_the_checked_window_origin_and_rejects_clipped_controls() {
        let root = [-200, 10, 400, 250];
        assert_eq!(
            geometry([-152, 40, 48, 80], root).unwrap(),
            ([48, 30, 200, 40], [-52, 60])
        );
        for area in [
            [-201, 20, 5, 40],
            [0, 0, 50, 40],
            [0, 20, 401, 40],
            [0, 20, 50, 251],
            [0, 20, 0, 25],
        ] {
            assert!(geometry(area, root).is_err());
        }
        let huge = [i32::MIN, 0, i32::MAX, 25];
        assert!(geometry(huge, huge).is_err());
    }
}
