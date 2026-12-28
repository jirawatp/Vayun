//! Find an installed app in the Start menu by its name and let the Windows
//! Shell open it. The name is only compared with what Windows lists. It never
//! becomes a path, an address, an argument or a search on the web.
use super::{activate::Window, Result};

/// The most names one answer can hold.
pub(super) const CANDIDATES: usize = 8;
#[cfg(windows)]
const UNAVAILABLE: &str = "Windows did not list the installed apps. Nothing was opened.";
#[cfg(windows)]
const CHANGED: &str = "The Start menu entry changed. Nothing was opened.";
pub(super) const UNKNOWN: &str = "The app may still be opening. Do not open it again. Read it after its window shows.";
const NO_WINDOW: &str = "The app was opened but no window showed in time. Read it again after its window shows.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub(super) name: String,
    /// The Shell's own name for the entry inside its app folder.
    pub(super) id: String,
    /// The file name without .exe, for an entry that starts a program.
    pub(super) program: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Found {
    One(Entry),
    /// Names that contain the request, or none at all.
    Missing(Vec<String>),
    Several(Vec<String>),
}

// The folder also holds documents, web links and folders. Only a packaged app
// or a program can be opened. A link to a page would leave the computer.
fn openable(entry: &Entry) -> bool {
    let packaged = entry.id.split_once('!').is_some_and(|(family, app)| {
        let word = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        };
        family.contains('_') && word(family) && word(app)
    });
    !entry.name.trim().is_empty() && (packaged || entry.program.is_some())
}

fn names<'a>(entries: impl Iterator<Item = &'a Entry>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for entry in entries {
        if out.len() == CANDIDATES {
            break;
        }
        if super::activate::app_name(&entry.name) && !out.contains(&entry.name) {
            out.push(entry.name.clone());
        }
    }
    out
}

/// The exact Start menu name first, then the program's file name. A part of a
/// name never opens anything. It only gives names to choose from.
pub(super) fn find(entries: &[Entry], name: &str) -> Found {
    let wanted = name.to_lowercase();
    let stem = wanted.strip_suffix(".exe").unwrap_or(&wanted);
    let mut usable: Vec<&Entry> = Vec::new();
    for entry in entries.iter().filter(|entry| openable(entry)) {
        if !usable.iter().any(|seen| seen.id.eq_ignore_ascii_case(&entry.id)) {
            usable.push(entry);
        }
    }
    let shown = |e: &&&Entry| e.name.to_lowercase() == wanted;
    let program = |e: &&&Entry| e.program.as_ref().is_some_and(|p| p.to_lowercase() == stem);
    for found in [
        usable.iter().filter(shown).collect::<Vec<_>>(),
        usable.iter().filter(program).collect(),
    ] {
        match found.as_slice() {
            [] => {}
            [one] => return Found::One((**one).clone()),
            many => return Found::Several(names(many.iter().map(|e| **e))),
        }
    }
    Found::Missing(names(
        usable
            .iter()
            .copied()
            .filter(|e| e.name.to_lowercase().contains(&wanted)),
    ))
}

pub(super) trait Shell {
    fn entries(&self) -> Result<Vec<Entry>>;
    /// Opens the entry once, without arguments. An error in `UNKNOWN` means
    /// that Windows may still do it.
    fn open(&self, entry: &Entry) -> Result<()>;
    fn windows(&self) -> Vec<Window>;
    fn front(&self) -> usize;
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Opened {
    Window(Window),
    Not(Found),
}

/// `check` stops on the person's input or a stop. `pause` returns false when
/// the time for a new window is over.
pub(super) fn open(
    shell: &impl Shell,
    name: &str,
    mut check: impl FnMut() -> Result<()>,
    mut pause: impl FnMut() -> bool,
) -> Result<Opened> {
    check()?;
    let entry = match find(&shell.entries()?, name) {
        Found::One(entry) => entry,
        other => return Ok(Opened::Not(other)),
    };
    let before: Vec<usize> = shell.windows().iter().map(|w| w.hwnd).collect();
    let was_front = shell.front();
    check()?;
    shell.open(&entry)?;
    // From here on the app may be opening, so no error says it is not.
    loop {
        check().map_err(|_| UNKNOWN)?;
        let windows = shell.windows();
        let fresh = || windows.iter().filter(|w| !before.contains(&w.hwnd));
        let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
        let front = shell.front();
        let belongs = |w: &&Window| {
            entry.program.as_ref().is_some_and(|p| same(p, &w.program))
                || same(&w.title, &entry.name)
                || same(&w.title, name)
        };
        if let Some(found) = fresh()
            .find(belongs)
            // A launcher can start another program. The read that follows
            // still checks the name of this window.
            .or_else(|| fresh().find(|w| w.hwnd == front))
            // An app that runs only once shows the window it already has.
            .or_else(|| {
                windows
                    .iter()
                    .filter(|w| w.hwnd == front && front != was_front)
                    .find(belongs)
            })
        {
            return Ok(Opened::Window(found.clone()));
        }
        if !pause() {
            return Err(NO_WINDOW);
        }
    }
}

#[cfg(windows)]
mod system {
    use super::{super::activate, Entry, Result, Shell, Window, CHANGED, UNAVAILABLE, UNKNOWN};
    use std::{
        path::Path,
        sync::{
            atomic::{AtomicU8, Ordering},
            mpsc, Arc,
        },
        time::{Duration, Instant},
    };
    use windows::{
        core::{Interface, HSTRING, PCWSTR, PWSTR},
        Win32::{
            Foundation::PROPERTYKEY,
            System::{
                Com::{
                    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IDispatch, IServiceProvider,
                    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED,
                },
                Variant::VARIANT,
            },
            UI::Shell::{
                BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellBrowser, IShellDispatch2,
                IShellFolderViewDual, IShellItem, IShellItem2, IShellWindows, SHCreateItemFromParsingName,
                SHGetKnownFolderItem, SID_STopLevelBrowser, ShellWindows, KF_FLAG_DEFAULT, SIGDN, SIGDN_NORMALDISPLAY,
                SIGDN_PARENTRELATIVEPARSING, SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH,
            },
        },
    };

    const LIMIT: usize = 4096;
    const TIMEOUT: Duration = Duration::from_secs(6);
    // System.Link.TargetParsingPath, the program behind a Start menu link.
    const TARGET: PROPERTYKEY = PROPERTYKEY {
        fmtid: windows::core::GUID::from_u128(0xb9b4b3fc_2b51_4a42_b5d8_324146afcf25),
        pid: 2,
    };
    const PREPARING: u8 = 0;
    const SENT: u8 = 1;
    const ABANDONED: u8 = 2;

    struct Apartment;

    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: pairs with the CoInitializeEx on this thread. Every COM
            // object of the call is a local that is gone by now.
            unsafe { CoUninitialize() }
        }
    }

    // The Shell needs its own kind of thread and has no time limit. The worker
    // stops waiting after a bound, and the thread then gives up on its own.
    fn shell_thread<T: Send + 'static>(run: impl FnOnce(&AtomicU8) -> Result<T> + Send + 'static) -> Result<T> {
        let state = Arc::new(AtomicU8::new(PREPARING));
        let shared = state.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("vayun-apps".into())
            .spawn(move || {
                // SAFETY: first COM call on a new thread. Apartment undoes it.
                let ready = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
                let result = if ready {
                    let _apartment = Apartment;
                    run(&shared)
                } else {
                    Err(UNAVAILABLE)
                };
                let _ = tx.send(result);
            })
            .map_err(|_| UNAVAILABLE)?;
        rx.recv_timeout(TIMEOUT).unwrap_or_else(|_| {
            // Only one of the two sides wins. After ABANDONED the thread
            // cannot open anything any more.
            Err(
                if state
                    .compare_exchange(PREPARING, ABANDONED, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    UNAVAILABLE
                } else {
                    UNKNOWN
                },
            )
        })
    }

    fn owned(text: PWSTR) -> Option<String> {
        // SAFETY: the Shell returned this null-terminated string for the
        // caller to free. It is read once and freed here.
        unsafe {
            let copy = text.to_string().ok();
            CoTaskMemFree(Some(text.0.cast_const().cast()));
            copy
        }
    }

    fn name(item: &IShellItem, form: SIGDN) -> Option<String> {
        // SAFETY: a call on a live interface. owned() frees the string.
        owned(unsafe { item.GetDisplayName(form) }.ok()?)
    }

    fn entry(item: &IShellItem) -> Option<Entry> {
        let target = item.cast::<IShellItem2>().ok().and_then(|item| {
            // SAFETY: the key is a constant and the string is freed by owned().
            owned(unsafe { item.GetString(&TARGET) }.ok()?)
        });
        let program = target.as_deref().map(Path::new).and_then(|path| {
            (path.is_absolute() && path.extension()?.eq_ignore_ascii_case("exe"))
                .then(|| path.file_stem()?.to_str().map(str::to_owned))
                .flatten()
        });
        Some(Entry {
            name: name(item, SIGDN_NORMALDISPLAY)?,
            id: name(item, SIGDN_PARENTRELATIVEPARSING)?,
            program,
        })
    }

    fn list(state: &AtomicU8) -> windows::core::Result<Vec<Entry>> {
        let mut found = Vec::new();
        // SAFETY: calls on interfaces owned by this function. Next fills one
        // slot of the array it gets.
        unsafe {
            let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
            let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
            while found.len() < LIMIT && state.load(Ordering::Acquire) != ABANDONED {
                let mut slot = [None];
                if items.Next(&mut slot, None).is_err() {
                    break;
                }
                let [Some(item)] = slot else { break };
                found.extend(entry(&item));
            }
        }
        Ok(found)
    }

    // The desktop's own Shell starts the app. So the app gets neither this
    // process's environment nor its job, and it has the person's normal rights.
    fn launch(wanted: &Entry, state: &AtomicU8) -> windows::core::Result<Result<()>> {
        let path = HSTRING::from(format!("shell:AppsFolder\\{}", wanted.id));
        // SAFETY: every pointer is a live local or a constant. No window
        // handle or string is kept after its call.
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None)?;
            if entry(&item).as_ref() != Some(wanted) {
                return Ok(Err(CHANGED));
            }
            let shells: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
            let mut hwnd = 0;
            let empty = VARIANT::default();
            let desktop = shells.FindWindowSW(&empty, &empty, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)?;
            let browser: IShellBrowser = desktop
                .cast::<IServiceProvider>()?
                .QueryService(&SID_STopLevelBrowser)?;
            let view: IDispatch = browser.QueryActiveShellView()?.GetItemObject(SVGIO_BACKGROUND)?;
            let shell: IShellDispatch2 = view.cast::<IShellFolderViewDual>()?.Application()?.cast()?;
            let show = VARIANT::from(1);
            if state
                .compare_exchange(PREPARING, SENT, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return Ok(Err(UNAVAILABLE));
            }
            // No arguments and no folder. The verb is always plain "open".
            Ok(shell
                .ShellExecute(
                    &windows::core::BSTR::from(path.to_string_lossy()),
                    &VARIANT::from(""),
                    &VARIANT::from(""),
                    &VARIANT::from("open"),
                    &show,
                )
                .map_err(|_| UNKNOWN))
        }
    }

    pub(in crate::native_agent::desktop) struct StartMenu;

    impl Shell for StartMenu {
        fn entries(&self) -> Result<Vec<Entry>> {
            shell_thread(|state| list(state).map_err(|_| UNAVAILABLE))
        }

        fn open(&self, entry: &Entry) -> Result<()> {
            let entry = entry.clone();
            shell_thread(move |state| launch(&entry, state).unwrap_or(Err(UNAVAILABLE)))
        }

        fn windows(&self) -> Vec<Window> {
            activate::windows()
        }

        fn front(&self) -> usize {
            activate::front()
        }
    }

    pub(in crate::native_agent::desktop) fn open(
        name: &str,
        check: impl FnMut() -> Result<()>,
    ) -> Result<super::Opened> {
        let mut started = None;
        super::open(&StartMenu, name, check, || {
            std::thread::sleep(Duration::from_millis(150));
            started.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(10)
        })
    }
}

#[cfg(windows)]
pub(super) use system::open as open_app;

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn entry(name: &str, id: &str, program: Option<&str>) -> Entry {
        Entry {
            name: name.into(),
            id: id.into(),
            program: program.map(str::to_owned),
        }
    }

    fn menu() -> Vec<Entry> {
        vec![
            entry("Calculator", "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", None),
            entry("Google Chrome", "Chrome", Some("chrome")),
            entry("Mail App", "Chrome._crx_1", Some("chrome_proxy")),
            entry("Chat App", "Chrome._crx_2", Some("chrome_proxy")),
            entry("Paint", "Microsoft.Paint_8wekyb3d8bbwe!App", None),
            entry("Paint 3D", "Microsoft.MSPaint_8wekyb3d8bbwe!Microsoft.MSPaint", None),
            entry("App Website", "https://example.test/", None),
            entry("Read Me", "{6D809377}\\App\\readme.txt", None),
        ]
    }

    #[test]
    fn a_name_opens_only_the_one_app_that_has_it() {
        let menu = menu();
        let one = |at: usize| Found::One(menu[at].clone());
        assert_eq!(find(&menu, "calculator"), one(0));
        assert_eq!(find(&menu, "Google Chrome"), one(1));
        assert_eq!(find(&menu, "chrome"), one(1));
        assert_eq!(find(&menu, "CHROME.EXE"), one(1));
        // An exact name wins over longer names that contain it.
        assert_eq!(find(&menu, "Paint"), one(4));
        assert_eq!(
            find(&menu, "chrome_proxy"),
            Found::Several(vec!["Mail App".into(), "Chat App".into()])
        );
        assert_eq!(
            find(&menu, "App"),
            Found::Missing(vec!["Mail App".into(), "Chat App".into()])
        );
        assert_eq!(find(&menu, "Editor"), Found::Missing(vec![]));
    }

    #[test]
    fn a_link_a_document_or_an_unnamed_entry_never_opens() {
        let menu = menu();
        for name in ["App Website", "Read Me", "readme"] {
            assert_eq!(find(&menu, name), Found::Missing(vec![]));
        }
        for bad in [
            entry("X", "https://a_b!c/d", None),
            entry("X", "a!b", None),
            entry("X", "a_b!", None),
            entry(" ", "a_b!c", None),
        ] {
            assert!(!openable(&bad));
        }
    }

    #[test]
    fn candidates_are_bounded_distinct_names() {
        let mut many: Vec<_> = (0..20)
            .map(|i| entry(&format!("Tool {i}"), &format!("t{i}"), Some("tool")))
            .collect();
        many.push(entry("Tool 0", "other", Some("tool")));
        many.insert(0, entry("Tool\u{202e}", "x", Some("tool")));
        let Found::Several(names) = find(&many, "tool") else {
            panic!("expected candidates")
        };
        assert_eq!(names.len(), CANDIDATES);
        assert_eq!(names[0], "Tool 0");
    }

    fn window(hwnd: usize, title: &str, program: &str) -> Window {
        Window {
            hwnd,
            pid: 1,
            title: title.into(),
            program: program.into(),
        }
    }

    struct Fake {
        opened: RefCell<Vec<String>>,
        answer: Result<()>,
        polls: Cell<usize>,
        // What shows after the app was opened, and after how many polls.
        shows: (usize, Window),
        front: usize,
        front_before: usize,
    }

    impl Shell for Fake {
        fn entries(&self) -> Result<Vec<Entry>> {
            Ok(menu())
        }
        fn open(&self, entry: &Entry) -> Result<()> {
            self.opened.borrow_mut().push(entry.id.clone());
            self.answer
        }
        fn windows(&self) -> Vec<Window> {
            let mut all = vec![window(1, "Old", "chrome")];
            if !self.opened.borrow().is_empty() {
                self.polls.set(self.polls.get() + 1);
                if self.polls.get() > self.shows.0 {
                    all.insert(0, self.shows.1.clone());
                }
            }
            all
        }
        fn front(&self) -> usize {
            if self.opened.borrow().is_empty() {
                self.front_before
            } else {
                self.front
            }
        }
    }

    fn fake(after: usize, shows: Window) -> Fake {
        Fake {
            opened: RefCell::default(),
            answer: Ok(()),
            polls: Cell::new(0),
            shows: (after, shows),
            front: 0,
            front_before: 0,
        }
    }

    #[test]
    fn an_app_that_runs_only_once_may_show_the_window_it_already_has() {
        let mut shell = fake(usize::MAX, window(7, "x", "chrome"));
        shell.front = 1;
        assert!(matches!(open(&shell, "chrome", || Ok(()), || false), Ok(Opened::Window(w)) if w.hwnd == 1));
        // It was in front all the time, so that says nothing.
        let mut same = fake(usize::MAX, window(7, "x", "chrome"));
        (same.front, same.front_before) = (1, 1);
        assert_eq!(open(&same, "chrome", || Ok(()), || false), Err(NO_WINDOW));
        // The window of another app came forward.
        let mut other = fake(usize::MAX, window(7, "x", "chrome"));
        other.front = 1;
        assert_eq!(open(&other, "Paint", || Ok(()), || false), Err(NO_WINDOW));
    }

    #[test]
    fn opening_waits_for_a_new_window_and_happens_once() {
        let shell = fake(3, window(7, "New Tab", "chrome"));
        let result = open(&shell, "chrome", || Ok(()), || true).unwrap();
        // The window that was there before is not the answer.
        assert_eq!(result, Opened::Window(shell.shows.1.clone()));
        assert_eq!(*shell.opened.borrow(), ["Chrome"]);

        let hosted = fake(0, window(8, "Calculator", "ApplicationFrameHost"));
        let result = open(&hosted, "calculator", || Ok(()), || true).unwrap();
        assert_eq!(result, Opened::Window(hosted.shows.1.clone()));

        // Another program's window counts only once it is in front.
        let mut other = fake(0, window(9, "Loading", "launcher"));
        assert_eq!(open(&other, "chrome", || Ok(()), || false), Err(NO_WINDOW));
        other.opened.borrow_mut().clear();
        other.front = 9;
        assert!(matches!(open(&other, "chrome", || Ok(()), || false), Ok(Opened::Window(w)) if w.hwnd == 9));
    }

    #[test]
    fn nothing_opens_after_a_stop_or_without_one_exact_match() {
        let shell = fake(0, window(7, "x", "chrome"));
        assert_eq!(open(&shell, "chrome", || Err("stop"), || true), Err("stop"));
        assert!(matches!(
            open(&shell, "App", || Ok(()), || true),
            Ok(Opened::Not(Found::Missing(_)))
        ));
        assert!(matches!(
            open(&shell, "chrome_proxy", || Ok(()), || true),
            Ok(Opened::Not(Found::Several(_)))
        ));
        // A stop between the lookup and the Shell call.
        let mut checks = 0;
        let late = || {
            checks += 1;
            if checks == 1 {
                Ok(())
            } else {
                Err("stop")
            }
        };
        assert_eq!(open(&shell, "chrome", late, || true), Err("stop"));
        assert!(shell.opened.borrow().is_empty());
    }

    #[test]
    fn after_the_shell_call_no_error_claims_that_nothing_opened() {
        let shell = fake(usize::MAX, window(7, "x", "chrome"));
        let mut checks = 0;
        let stop = || {
            checks += 1;
            if checks < 4 {
                Ok(())
            } else {
                Err("stop")
            }
        };
        assert_eq!(open(&shell, "chrome", stop, || true), Err(UNKNOWN));
        assert_eq!(shell.opened.borrow().len(), 1);
        let mut failed = fake(0, window(7, "x", "chrome"));
        failed.answer = Err(UNKNOWN);
        assert_eq!(open(&failed, "chrome", || Ok(()), || true), Err(UNKNOWN));
        assert_eq!(failed.opened.borrow().len(), 1);
    }
}
