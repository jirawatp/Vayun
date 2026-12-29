//! A store app such as Calculator is two windows. The frame with the title
//! belongs to one program of Windows, the same for all of these apps. In it is
//! the window of the app itself, which belongs to the app's own program. Both
//! sides of the desktop driver treat the two as one window. Nothing else with
//! two programs counts as one.
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use windows_sys::Win32::{
    Foundation::HWND,
    System::{
        SystemInformation::GetSystemDirectoryW,
        Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION},
    },
    UI::WindowsAndMessaging::{
        GetClassNameW, GetWindow, GetWindowThreadProcessId, IsChild, IsWindowVisible, GW_CHILD, GW_HWNDNEXT,
    },
};

const FRAME: &str = "ApplicationFrameWindow";
const APP: &str = "Windows.UI.Core.CoreWindow";
const HOST: &str = "ApplicationFrameHost.exe";
/// A frame has a handful of windows in it.
const MOST: usize = 64;

/// The app's own window in its frame. Borrowed numbers: ask again before use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Content {
    pub(crate) window: usize,
    pub(crate) pid: u32,
}

impl Content {
    /// Whether this window of this program is the app's own, or inside it.
    pub(crate) fn holds(&self, window: usize, pid: u32) -> bool {
        pid == self.pid && (window == self.window || inside(self.window, window))
    }
}

/// What the search asks Windows. It only reads.
trait Look {
    fn class(&self, window: usize) -> String;
    /// Zero when unknown.
    fn owner(&self, window: usize) -> u32;
    fn visible(&self, window: usize) -> bool;
    /// Every direct child. `None` if there are too many to be a frame.
    fn children(&self, window: usize) -> Option<Vec<usize>>;
    /// This process is the program of Windows that owns the frames.
    fn host(&self, pid: u32) -> bool;
}

/// The app inside this window, if it is the frame of a store app. `None` for
/// every other window, and if it is not certain which one in it is the app.
pub(crate) fn content(frame: usize) -> Option<Content> {
    find(&Live, frame)
}

fn find(look: &impl Look, frame: usize) -> Option<Content> {
    let host = look.owner(frame);
    if look.class(frame) != FRAME || !look.host(host) {
        return None;
    }
    let mut apps = look.children(frame)?;
    apps.retain(|child| look.visible(*child) && look.class(*child) == APP);
    match apps[..] {
        [window] => {
            let pid = look.owner(window);
            (pid != 0 && pid != host).then_some(Content { window, pid })
        }
        _ => None,
    }
}

/// Whether `child` is somewhere in `window`.
pub(crate) fn inside(window: usize, child: usize) -> bool {
    // SAFETY: two borrowed window numbers, which Windows checks.
    unsafe { IsChild(window as HWND, child as HWND) != 0 }
}

struct Live;

impl Look for Live {
    fn class(&self, window: usize) -> String {
        let mut name = [0u16; 64];
        // SAFETY: a borrowed window number and a buffer of the given length.
        let length = unsafe { GetClassNameW(window as HWND, name.as_mut_ptr(), name.len() as i32) };
        String::from_utf16_lossy(&name[..usize::try_from(length).unwrap_or(0).min(name.len())])
    }

    fn owner(&self, window: usize) -> u32 {
        let mut pid = 0;
        // SAFETY: a borrowed window number and one exclusive buffer.
        unsafe { GetWindowThreadProcessId(window as HWND, &mut pid) };
        pid
    }

    fn visible(&self, window: usize) -> bool {
        // SAFETY: a borrowed window number.
        unsafe { IsWindowVisible(window as HWND) != 0 }
    }

    fn children(&self, window: usize) -> Option<Vec<usize>> {
        let mut found = Vec::new();
        // SAFETY: borrowed window numbers. Null ends the row.
        let mut next = unsafe { GetWindow(window as HWND, GW_CHILD) };
        while !next.is_null() {
            if found.len() == MOST {
                return None;
            }
            found.push(next as usize);
            // SAFETY: as above.
            next = unsafe { GetWindow(next, GW_HWNDNEXT) };
        }
        Some(found)
    }

    fn host(&self, pid: u32) -> bool {
        let Some(program) = program(pid) else { return false };
        // The tests have no such program and play it.
        #[cfg(test)]
        if tests::plays_the_host(&program) {
            return true;
        }
        system_folder().is_some_and(|folder| program.eq_ignore_ascii_case(&format!("{folder}\\{HOST}")))
    }
}

fn program(pid: u32) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: a query-only handle that is closed on every path. The buffer
    // lives through the call, and `length` is its size in units.
    let read = unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let _process = OwnedHandle::from_raw_handle(process);
        QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length) != 0
    };
    String::from_utf16(path.get(..length as usize).filter(|_| read)?).ok()
}

fn system_folder() -> Option<String> {
    let mut path = [0u16; 512];
    // SAFETY: an exclusive buffer and its size in units.
    let length = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
    String::from_utf16(path.get(..length).filter(|path| !path.is_empty())?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::HashMap, path::Path};

    /// A test program started under a name of its own, see `testbed.rs`.
    pub(super) fn plays_the_host(program: &str) -> bool {
        let (program, own) = (Path::new(program), std::env::current_exe().unwrap());
        let name = program.file_name().and_then(|name| name.to_str());
        program.parent() == own.parent() && name.is_some_and(|name| name.starts_with("driver-test-"))
    }

    /// Windows by number: class, process and whether it is visible.
    struct Fake {
        windows: HashMap<usize, (&'static str, u32, bool)>,
        host: u32,
        children: Vec<usize>,
    }

    impl Look for Fake {
        fn class(&self, window: usize) -> String {
            self.windows.get(&window).map_or("", |(class, ..)| class).to_owned()
        }
        fn owner(&self, window: usize) -> u32 {
            self.windows.get(&window).map_or(0, |(_, pid, _)| *pid)
        }
        fn visible(&self, window: usize) -> bool {
            self.windows.get(&window).is_some_and(|(.., visible)| *visible)
        }
        fn children(&self, window: usize) -> Option<Vec<usize>> {
            Some(if window == 1 { self.children.clone() } else { Vec::new() })
        }
        fn host(&self, pid: u32) -> bool {
            pid != 0 && pid == self.host
        }
    }

    fn calculator() -> Fake {
        let windows = [
            (1, (FRAME, 10, true)),
            (2, ("ApplicationFrameTitleBarWindow", 10, true)),
            (3, (APP, 20, true)),
            (4, ("ApplicationFrameInputSinkWindow", 10, true)),
        ];
        Fake {
            windows: windows.into(),
            host: 10,
            children: vec![2, 3, 4],
        }
    }

    #[test]
    fn a_frame_of_windows_and_the_one_app_in_it_belong_together() {
        assert_eq!(find(&calculator(), 1), Some(Content { window: 3, pid: 20 }));
        // Nothing else that two programs share does.
        type Change = fn(&mut Fake);
        let others: [(&str, Change); 8] = [
            ("another kind of window", |desk| {
                desk.windows.insert(1, ("Chrome_WidgetWin_1", 10, true));
            }),
            ("a program that only copies the class", |desk| desk.host = 11),
            ("a child of another kind", |desk| {
                desk.windows.insert(3, ("Edit", 20, true));
            }),
            ("no app yet", |desk| desk.children = vec![2, 4]),
            ("an app that is not shown", |desk| {
                desk.windows.insert(3, (APP, 20, false));
            }),
            ("two apps", |desk| {
                desk.windows.insert(5, (APP, 30, true));
                desk.children.push(5);
            }),
            ("an app without a program", |desk| {
                desk.windows.insert(3, (APP, 0, true));
            }),
            ("a frame around itself", |desk| {
                desk.windows.insert(3, (APP, 10, true));
            }),
        ];
        for (name, change) in others {
            let mut desk = calculator();
            change(&mut desk);
            assert_eq!(find(&desk, 1), None, "{name}");
        }
        assert_eq!(find(&calculator(), 3), None, "the app alone is no frame");
    }

    #[test]
    fn only_the_program_in_the_system_folder_is_the_host() {
        // This test itself runs under another name.
        assert!(!Live.host(std::process::id()));
        assert!(!Live.host(0));
        assert!(system_folder().unwrap().to_ascii_lowercase().ends_with("\\system32"));
        let own = std::env::current_exe().unwrap();
        assert_eq!(Path::new(&program(std::process::id()).unwrap()), own);
    }
}
