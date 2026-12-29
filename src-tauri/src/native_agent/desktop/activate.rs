//! Bring one named window forward. No key or click is sent and no app is
//! started here. The rules come from pick_window and WindowsShow in the
//! bridge's foreground.py, except that a tie is never settled by a guess.
use super::Result;

pub(super) const NAME: &str =
    "Give the app's name as Windows shows it, not a path, address or command. No action was sent.";
#[cfg(windows)]
const REFUSED: &str = "Windows did not let Vayun bring the window forward. Click the window, then read again.";
const GONE: &str = "The window changed before it could be brought forward. Read again.";

/// A name to look up. Anything that Windows could take as a path, address or
/// option is refused before a search.
pub(in crate::native_agent) fn app_name(name: &str) -> bool {
    super::super::private_drive::valid_name(name) && !name.contains(['/', '\\', ':', '"', '<', '>', '|', '*', '?', '%'])
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Window {
    pub(super) hwnd: usize,
    pub(super) pid: u32,
    pub(super) title: String,
    /// The program's file name without .exe.
    pub(super) program: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Pick {
    One(Window),
    Missing,
    /// Program names only. A title can hold private text.
    Several(Vec<String>),
}

fn same(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

// Hosts whose name says nothing about the app inside.
fn host(program: &str) -> bool {
    same(program, "ApplicationFrameHost")
}

/// `windows` is front-most first. `titles` are the captions the driver lists
/// for this app, so a display name also finds its window. A title that merely
/// contains the name never matches (Notes - Google Docs).
pub(super) fn pick(windows: &[Window], name: &str, titles: &[String], private: bool) -> Pick {
    let shown = |w: &Window| titles.iter().any(|title| same(title, &w.title));
    // Of one program, the front-most window is the one the person used last.
    let program = |w: &&Window| same(&w.program, name) && !host(&w.program);
    if let Some(found) = windows
        .iter()
        .filter(program)
        .find(|w| shown(w))
        .or_else(|| windows.iter().find(program).filter(|_| !private))
    {
        return Pick::One(found.clone());
    }
    let by_title = |matches: &dyn Fn(&Window) -> bool| {
        let found: Vec<&Window> = windows.iter().filter(|w| matches(w)).collect();
        match found.as_slice() {
            [] => None,
            [one] => Some(Pick::One((*one).clone())),
            // Two windows of one ordinary program are still that program.
            [first, rest @ ..] if !host(&first.program) && rest.iter().all(|w| same(&w.program, &first.program)) => {
                Some(Pick::One((*first).clone()))
            }
            many => {
                let mut names: Vec<String> = Vec::new();
                for w in many {
                    if !names.contains(&w.program) && names.len() < super::apps::CANDIDATES {
                        names.push(w.program.clone());
                    }
                }
                Some(Pick::Several(names))
            }
        }
    };
    by_title(&shown)
        // A Store app's window belongs to a shared host and is titled just the name.
        .or_else(|| by_title(&|w| !private && same(&w.title, name)))
        .unwrap_or(Pick::Missing)
}

/// The few window calls, so that the order of them is tested without Windows.
pub(super) trait Screen {
    fn unchanged(&self, window: &Window) -> bool;
    /// The program behind the window no longer takes messages.
    fn hung(&self, hwnd: usize) -> bool;
    fn restore(&self, hwnd: usize);
    /// Ask Windows for the foreground. `joined` first joins this thread's
    /// input to the window in front, for that one call.
    fn raise(&self, hwnd: usize, joined: bool);
    fn front(&self) -> usize;
}

pub(super) fn show(screen: &impl Screen, window: &Window, mut check: impl FnMut() -> Result<()>) -> Result<bool> {
    for joined in [false, true] {
        // A handle can be reused. Check it and the person's stop before each try.
        check()?;
        if !screen.unchanged(window) {
            return Err(GONE);
        }
        // Raising a window waits for its program, and a joined input queue
        // also for the program in front. Neither wait has a limit.
        if screen.hung(window.hwnd) || (joined && screen.hung(screen.front())) {
            return Ok(false);
        }
        screen.restore(window.hwnd);
        screen.raise(window.hwnd, joined);
        if screen.front() == window.hwnd {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(windows)]
mod system {
    use super::{Screen, Window};
    use crate::native_agent::desktop::win32::process_name;
    use windows_sys::{
        core::BOOL,
        Win32::{
            Foundation::{HWND, LPARAM},
            System::Threading::{AttachThreadInput, GetCurrentThreadId},
            UI::WindowsAndMessaging::{
                BringWindowToTop, EnumWindows, GetForegroundWindow, GetWindow, GetWindowTextW,
                GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindowAsync, GW_OWNER,
                SW_RESTORE,
            },
        },
    };

    const LIMIT: usize = 1024;

    fn title(hwnd: HWND) -> Option<String> {
        let mut buf = [0u16; 1024];
        // SAFETY: Windows writes at most the buffer's length and returns it.
        let length = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        let text = String::from_utf16(buf.get(..usize::try_from(length).ok()?)?).ok()?;
        (!text.is_empty()).then_some(text)
    }

    fn describe(hwnd: HWND) -> Option<Window> {
        let mut pid = 0;
        // SAFETY: these only read a borrowed window identifier. The process
        // identifier goes to a local of the right type.
        let shown = unsafe {
            IsWindowVisible(hwnd) != 0
                && GetWindow(hwnd, GW_OWNER).is_null()
                && GetWindowThreadProcessId(hwnd, &mut pid) != 0
        };
        if !shown || pid == std::process::id() {
            return None;
        }
        Some(Window {
            hwnd: hwnd as usize,
            pid,
            title: title(hwnd)?,
            program: process_name(pid).ok()?,
        })
    }

    /// The titled top-level windows of other processes, front-most first.
    pub(in crate::native_agent::desktop) fn windows() -> Vec<Window> {
        unsafe extern "system" fn each(hwnd: HWND, found: LPARAM) -> BOOL {
            // SAFETY: EnumWindows passes back the pointer from the call below,
            // on the same thread, while the vector is alive.
            let found = unsafe { &mut *(found as *mut Vec<usize>) };
            found.push(hwnd as usize);
            BOOL::from(found.len() < LIMIT)
        }
        let mut found: Vec<usize> = Vec::new();
        // SAFETY: the callback only runs during this call and only pushes to
        // the local vector.
        unsafe { EnumWindows(Some(each), std::ptr::from_mut(&mut found) as LPARAM) };
        found.into_iter().filter_map(|hwnd| describe(hwnd as HWND)).collect()
    }

    pub(in crate::native_agent::desktop) struct Desktop;

    pub(in crate::native_agent::desktop) fn front() -> usize {
        // SAFETY: reads one window identifier.
        unsafe { GetForegroundWindow() as usize }
    }

    impl Screen for Desktop {
        fn unchanged(&self, window: &Window) -> bool {
            describe(window.hwnd as HWND).is_some_and(|now| now.pid == window.pid && now.program == window.program)
        }

        fn hung(&self, hwnd: usize) -> bool {
            // SAFETY: a value-only query. No window counts as one that answers.
            unsafe { IsHungAppWindow(hwnd as HWND) != 0 }
        }

        fn restore(&self, hwnd: usize) {
            // SAFETY: a stale handle only makes these calls fail. The async
            // form cannot block on a window that does not answer.
            unsafe {
                if IsIconic(hwnd as HWND) != 0 {
                    ShowWindowAsync(hwnd as HWND, SW_RESTORE);
                    for _ in 0..20 {
                        std::thread::sleep(std::time::Duration::from_millis(15));
                        if IsIconic(hwnd as HWND) == 0 {
                            break;
                        }
                    }
                }
            }
        }

        fn raise(&self, hwnd: usize, joined: bool) {
            let hwnd = hwnd as HWND;
            // SAFETY: value-only calls on borrowed handles. A join is parted
            // again before this returns.
            unsafe {
                if !joined {
                    SetForegroundWindow(hwnd);
                    return;
                }
                let front = GetForegroundWindow();
                let mine = GetCurrentThreadId();
                let theirs = if front.is_null() {
                    0
                } else {
                    GetWindowThreadProcessId(front, std::ptr::null_mut())
                };
                let attached = theirs != 0 && theirs != mine && AttachThreadInput(mine, theirs, 1) != 0;
                BringWindowToTop(hwnd);
                SetForegroundWindow(hwnd);
                if attached {
                    AttachThreadInput(mine, theirs, 0);
                }
            }
        }

        fn front(&self) -> usize {
            front()
        }
    }
}

#[cfg(windows)]
pub(super) use system::{front, windows, Desktop as Live};

#[cfg(windows)]
pub(super) fn bring_forward(window: &Window, check: impl FnMut() -> Result<()>) -> Result<()> {
    if show(&system::Desktop, window, check)? {
        Ok(())
    } else {
        Err(REFUSED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn window(hwnd: usize, title: &str, program: &str) -> Window {
        Window {
            hwnd,
            pid: hwnd as u32 + 100,
            title: title.into(),
            program: program.into(),
        }
    }

    fn picked(windows: &[Window], name: &str, titles: &[&str]) -> Pick {
        let titles: Vec<String> = titles.iter().map(|s| s.to_string()).collect();
        pick(windows, name, &titles, false)
    }

    #[test]
    fn a_name_is_never_a_path_an_address_or_an_option() {
        for name in [
            "Paint",
            "สมุดจด",
            "Visual Studio Code",
            "7-Zip File Manager",
            "notepad.exe",
        ] {
            assert!(app_name(name));
        }
        for name in [
            "",
            " Paint",
            "-x",
            "C:\\a.exe",
            "\\\\host\\a",
            "https://a",
            "ms-settings:",
            "a|b",
            "%TEMP%",
            "a\nb",
            "a\u{202e}b",
            "shell:startup",
            "\"a\"",
        ] {
            assert!(!app_name(name), "{name:?}");
        }
    }

    #[test]
    fn the_program_wins_then_a_listed_title_then_a_title_that_is_the_name() {
        let windows = [
            window(1, "Notes - Google Docs", "chrome"),
            window(2, "b.txt", "notepad"),
            window(3, "a.txt", "notepad"),
            window(4, "Calculator", "ApplicationFrameHost"),
            window(5, "Inbox", "olk"),
        ];
        let one = |at: usize| Pick::One(windows[at].clone());
        assert_eq!(picked(&windows, "Notepad", &[]), one(1));
        assert_eq!(picked(&windows, "NOTEPAD", &["a.txt"]), one(2));
        assert_eq!(picked(&windows, "Outlook", &["Inbox"]), one(4));
        assert_eq!(picked(&windows, "calculator", &[]), one(3));
        // A page about notes is not the Notes app, and a host is not an app.
        assert_eq!(picked(&windows, "Notes", &[]), Pick::Missing);
        assert_eq!(picked(&windows, "ApplicationFrameHost", &[]), Pick::Missing);
        assert_eq!(picked(&[], "Notepad", &["a.txt"]), Pick::Missing);
    }

    #[test]
    fn a_tie_between_apps_returns_program_names_and_no_titles() {
        let windows = [
            window(1, "Report", "excel"),
            window(2, "Report", "winword"),
            window(3, "report", "excel"),
        ];
        assert_eq!(
            picked(&windows, "Office", &["Report"]),
            Pick::Several(vec!["excel".into(), "winword".into()])
        );
        let hosted = [
            window(1, "Player", "ApplicationFrameHost"),
            window(2, "Player", "ApplicationFrameHost"),
        ];
        assert_eq!(
            picked(&hosted, "Player", &[]),
            Pick::Several(vec!["ApplicationFrameHost".into()])
        );
        let twins = [window(1, "Inbox", "olk"), window(2, "Inbox", "olk")];
        assert_eq!(picked(&twins, "Outlook", &["Inbox"]), Pick::One(twins[0].clone()));
    }

    #[test]
    fn private_mode_only_uses_captions_listed_for_the_selected_app() {
        let windows = [window(1, "a.txt", "notepad"), window(2, "Notepad", "chrome")];
        assert_eq!(pick(&windows, "Notepad", &[], true), Pick::Missing);
        assert_eq!(
            pick(&windows, "Notepad", &["a.txt".into()], true),
            Pick::One(windows[0].clone())
        );
    }

    struct Fake {
        calls: RefCell<Vec<String>>,
        alive: bool,
        // Which try Windows lets through, if any.
        granted: Option<bool>,
        front: RefCell<usize>,
        hung: usize,
    }

    impl Screen for Fake {
        fn hung(&self, hwnd: usize) -> bool {
            self.hung == hwnd
        }
        fn unchanged(&self, _: &Window) -> bool {
            self.alive
        }
        fn restore(&self, hwnd: usize) {
            self.calls.borrow_mut().push(format!("restore {hwnd}"));
        }
        fn raise(&self, hwnd: usize, joined: bool) {
            self.calls.borrow_mut().push(format!("raise {hwnd} {joined}"));
            if self.granted == Some(joined) {
                *self.front.borrow_mut() = hwnd;
            }
        }
        fn front(&self) -> usize {
            *self.front.borrow()
        }
    }

    fn fake(alive: bool, granted: Option<bool>) -> Fake {
        Fake {
            calls: RefCell::default(),
            alive,
            granted,
            front: RefCell::new(9),
            hung: 0,
        }
    }

    #[test]
    fn a_program_that_hangs_is_never_waited_for() {
        let target = window(1, "a", "b");
        let mut screen = fake(true, Some(false));
        screen.hung = 1;
        assert_eq!(show(&screen, &target, || Ok(())), Ok(false));
        assert!(screen.calls.borrow().is_empty());
        // The one in front hangs, so its input queue is not joined.
        let mut screen = fake(true, Some(true));
        screen.hung = 9;
        assert_eq!(show(&screen, &target, || Ok(())), Ok(false));
        assert_eq!(*screen.calls.borrow(), ["restore 1", "raise 1 false"]);
    }

    #[test]
    fn the_second_try_joins_input_and_a_refusal_is_reported() {
        let target = window(1, "a", "b");
        let first = fake(true, Some(false));
        assert_eq!(show(&first, &target, || Ok(())), Ok(true));
        assert_eq!(*first.calls.borrow(), ["restore 1", "raise 1 false"]);
        let second = fake(true, Some(true));
        assert_eq!(show(&second, &target, || Ok(())), Ok(true));
        assert_eq!(second.calls.borrow().len(), 4);
        assert_eq!(show(&fake(true, None), &target, || Ok(())), Ok(false));
    }

    #[test]
    fn a_stop_or_a_replaced_window_ends_it_before_any_window_call() {
        let target = window(1, "a", "b");
        let screen = fake(false, Some(false));
        assert_eq!(show(&screen, &target, || Ok(())), Err(GONE));
        let stopped = fake(true, Some(false));
        assert_eq!(show(&stopped, &target, || Err("stop")), Err("stop"));
        assert!(screen.calls.borrow().is_empty() && stopped.calls.borrow().is_empty());
        // A stop between the two tries also ends it.
        let slow = fake(true, Some(true));
        let mut tries = 0;
        let check = || {
            tries += 1;
            if tries == 1 {
                Ok(())
            } else {
                Err("stop")
            }
        };
        assert_eq!(show(&slow, &target, check), Err("stop"));
        assert_eq!(slow.calls.borrow().len(), 2);
    }
}
