//! Lend the clipboard to one approved paste and give back what was there.
//! Nothing is replaced when a saved format could not be put back.
use super::Result;

pub(super) const KEPT: &str =
    "The clipboard holds something that could not be put back, so it was not used. Type the text instead. No input was sent.";
pub(super) const BUSY: &str = "Another program is using the clipboard. No input was sent.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Returned {
    Restored,
    /// Something else was copied in the meantime. It stays.
    Newer,
    Failed,
}

impl Returned {
    pub(super) fn note(self) -> &'static str {
        match self {
            Self::Restored => "The clipboard has its earlier content again.",
            Self::Newer => "Another program changed the clipboard, so that was kept.",
            Self::Failed => "The earlier clipboard content could not be put back.",
        }
    }
}

/// The clipboard calls. Every method opens and closes the clipboard itself.
pub(super) trait Board {
    type Saved;
    fn save(&mut self) -> Result<Self::Saved>;
    /// Replaces the content only if nothing changed since `save`.
    fn lend(&mut self, text: &str, saved: &Self::Saved) -> Result<()>;
    /// The content is still the text from `lend`.
    fn ours(&mut self) -> bool;
    fn put_back(&mut self, saved: Self::Saved) -> bool;
}

/// Save, lend, wait until `done`, then give it back. `alive` is false when the
/// worker no longer waits, and then nothing is replaced.
pub(super) fn lend<B: Board>(
    board: &mut B,
    text: &str,
    alive: impl Fn() -> bool,
    ready: impl FnOnce(Result<()>) -> bool,
    done: impl FnOnce(),
) -> Option<Returned> {
    let saved = match board.save() {
        Ok(saved) if alive() => saved,
        Ok(_) => return None,
        Err(reason) => {
            ready(Err(reason));
            return None;
        }
    };
    if let Err(reason) = board.lend(text, &saved) {
        // lend can fail after it emptied the clipboard.
        board.put_back(saved);
        ready(Err(reason));
        return None;
    }
    if ready(Ok(())) {
        done();
    }
    Some(if !board.ours() {
        Returned::Newer
    } else if board.put_back(saved) {
        Returned::Restored
    } else {
        Returned::Failed
    })
}

#[cfg(windows)]
mod system {
    use super::{Board, Result, Returned, BUSY, KEPT};
    use std::{
        ptr::null_mut,
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc, Arc,
        },
        time::{Duration, Instant},
    };
    use windows_sys::{
        w,
        Win32::{
            Foundation::{GlobalFree, HANDLE, HWND},
            Graphics::Gdi::{CopyEnhMetaFileW, DeleteEnhMetaFile, DeleteObject},
            System::{
                DataExchange::{
                    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardOwner,
                    GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
                },
                Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE},
                Ole::OleDuplicateData,
            },
            UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, DispatchMessageW, PeekMessageW, HWND_MESSAGE, MSG, PM_REMOVE,
            },
        },
    };

    const TEXT: u32 = 13; // CF_UNICODETEXT
    const FORMATS: usize = 128;
    const BYTES: usize = 256 * 1024 * 1024;
    const READY: Duration = Duration::from_secs(2);
    /// The paste itself is over long before this. It only ends a lost loan.
    const LOAN: Duration = Duration::from_secs(10);

    struct Copy(u32, HANDLE);

    // The kind of a format, without the marks for the display versions.
    fn kind(format: u32) -> u32 {
        if matches!(format, 0x82 | 0x83 | 0x8e) {
            format - 0x80
        } else {
            format
        }
    }

    impl Copy {
        fn take(format: u32) -> Option<Self> {
            // Formats drawn by their owner, private ones, pictures made of
            // several handles and palettes have no safe copy.
            if format == 0x80 || (0x200..=0x3ff).contains(&format) || matches!(kind(format), 3 | 9) {
                return None;
            }
            // SAFETY: the clipboard is open on this thread. The handle it
            // returns stays borrowed and only the copy is kept.
            let copy = unsafe {
                let data = GetClipboardData(format);
                if data.is_null() {
                    return None;
                }
                match kind(format) {
                    14 => CopyEnhMetaFileW(data, std::ptr::null()),
                    2 => OleDuplicateData(data, 2, GMEM_MOVEABLE),
                    other => OleDuplicateData(data, u16::try_from(other).ok()?, GMEM_MOVEABLE),
                }
            };
            (!copy.is_null()).then_some(Self(format, copy))
        }

        fn size(&self) -> usize {
            if matches!(kind(self.0), 2 | 14) {
                0
            } else {
                // SAFETY: a live global memory handle that this value owns.
                unsafe { GlobalSize(self.1) }
            }
        }

        /// The system owns the handle after a success.
        fn give(mut self) -> bool {
            // SAFETY: the clipboard is open and owned by this thread's window.
            let given = unsafe { !SetClipboardData(self.0, self.1).is_null() };
            if given {
                self.1 = null_mut();
            }
            given
        }
    }

    impl Drop for Copy {
        fn drop(&mut self) {
            if self.1.is_null() {
                return;
            }
            // SAFETY: this value owns the handle and frees it once, with the
            // call for its kind.
            unsafe {
                match kind(self.0) {
                    2 => {
                        DeleteObject(self.1);
                    }
                    14 => {
                        DeleteEnhMetaFile(self.1);
                    }
                    _ => {
                        GlobalFree(self.1);
                    }
                }
            }
        }
    }

    struct Open;

    impl Open {
        fn new(owner: HWND) -> Option<Self> {
            for _ in 0..30 {
                // SAFETY: owner is this thread's own window.
                if unsafe { OpenClipboard(owner) } != 0 {
                    return Some(Self);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            None
        }
    }

    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: pairs with the successful OpenClipboard on this thread.
            unsafe { CloseClipboard() };
        }
    }

    fn sequence() -> u32 {
        // SAFETY: a value-only query.
        unsafe { GetClipboardSequenceNumber() }
    }

    /// A hidden window that owns the clipboard while it is lent.
    struct Owner {
        window: HWND,
    }

    impl Owner {
        fn new() -> Option<Self> {
            // SAFETY: a message-only window of a system class. No parameters
            // are kept and Drop destroys it on this same thread.
            let window = unsafe {
                CreateWindowExW(
                    0,
                    w!("STATIC"),
                    w!(""),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    null_mut(),
                    null_mut(),
                    std::ptr::null(),
                )
            };
            (!window.is_null()).then_some(Self { window })
        }

        fn global(&self, bytes: &[u8]) -> Option<HANDLE> {
            // SAFETY: the new block has exactly the length that is copied. It
            // is unlocked before its handle leaves this function.
            unsafe {
                let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
                if memory.is_null() {
                    return None;
                }
                let target = GlobalLock(memory);
                if target.is_null() {
                    GlobalFree(memory);
                    return None;
                }
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast(), bytes.len());
                GlobalUnlock(memory);
                Some(memory)
            }
        }
    }

    impl Drop for Owner {
        fn drop(&mut self) {
            // SAFETY: created on this thread and destroyed once.
            unsafe { DestroyWindow(self.window) };
        }
    }

    impl Board for Owner {
        type Saved = (u32, Vec<Copy>);

        fn save(&mut self) -> Result<Self::Saved> {
            let _open = Open::new(self.window).ok_or(BUSY)?;
            let (mut formats, mut size, mut format) = (Vec::new(), 0usize, 0);
            loop {
                // SAFETY: the clipboard stays open on this thread.
                format = unsafe { EnumClipboardFormats(format) };
                if format == 0 {
                    break;
                }
                let copy = Copy::take(format).ok_or(KEPT)?;
                size = size.saturating_add(copy.size());
                formats.push(copy);
                if formats.len() > FORMATS || size > BYTES {
                    return Err(KEPT);
                }
            }
            // Nobody else can write while it is open here. Rendering a format
            // can change the number, so read it after the last one.
            Ok((sequence(), formats))
        }

        fn lend(&mut self, text: &str, (before, _): &Self::Saved) -> Result<()> {
            let _open = Open::new(self.window).ok_or(BUSY)?;
            // SAFETY: the clipboard is open on this thread.
            if sequence() != *before || unsafe { EmptyClipboard() } == 0 {
                return Err(BUSY);
            }
            let mut wide: Vec<u8> = text
                .replace('\n', "\r\n")
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            wide.extend([0, 0]);
            // Clipboard history, cloud sync and monitors skip this content.
            // SAFETY: each name is a constant, null-terminated string.
            let marks = unsafe {
                [
                    RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")),
                    RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")),
                    RegisterClipboardFormatW(w!("CanUploadToCloudClipboard")),
                ]
            };
            // The marks go first, so the text never shows without them.
            for (format, data) in marks
                .into_iter()
                .map(|mark| (mark, &[0u8; 4][..]))
                .chain([(TEXT, wide.as_slice())])
            {
                let given = format != 0 && self.global(data).is_some_and(|memory| Copy(format, memory).give());
                if !given {
                    return Err(BUSY);
                }
            }
            Ok(())
        }

        fn ours(&mut self) -> bool {
            // Whoever replaces the content becomes its owner.
            // SAFETY: a value-only query.
            unsafe { GetClipboardOwner() == self.window }
        }

        fn put_back(&mut self, (_, formats): Self::Saved) -> bool {
            let Some(_open) = Open::new(self.window) else {
                return false;
            };
            // SAFETY: the clipboard is open on this thread. The owner check
            // repeats under the lock, so a newer copy is never emptied.
            unsafe {
                if GetClipboardOwner() != self.window || EmptyClipboard() == 0 {
                    return false;
                }
            }
            let mut complete = true;
            for copy in formats {
                complete &= copy.give();
            }
            complete
        }
    }

    // A clipboard owner has to answer messages, or other programs wait for it.
    fn pump() {
        let mut message = MSG::default();
        // SAFETY: only takes messages of this thread's own window.
        unsafe {
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&message);
            }
        }
    }

    pub(in crate::native_agent::desktop) struct Loan {
        finish: mpsc::Sender<()>,
        result: mpsc::Receiver<Option<Returned>>,
    }

    impl Loan {
        /// Another program can take long to hand over its content. So a thread
        /// does the work and the caller waits only a bounded time.
        pub(in crate::native_agent::desktop) fn take(text: &str, stopped: impl Fn() -> bool) -> Result<Self> {
            let (finish, finished) = mpsc::channel::<()>();
            let (tx, ready) = mpsc::sync_channel(1);
            let (report, result) = mpsc::sync_channel(1);
            let alive = Arc::new(AtomicBool::new(true));
            let shared = alive.clone();
            let text = text.to_owned();
            std::thread::Builder::new()
                .name("vayun-clipboard".into())
                .spawn(move || {
                    let returned = Owner::new().and_then(|mut owner| {
                        super::lend(
                            &mut owner,
                            &text,
                            || shared.load(Ordering::Acquire),
                            |state| tx.send(state).is_ok(),
                            || {
                                let until = Instant::now() + LOAN;
                                while Instant::now() < until {
                                    pump();
                                    match finished.recv_timeout(Duration::from_millis(5)) {
                                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                                        _ => break,
                                    }
                                }
                            },
                        )
                    });
                    let _ = report.send(returned);
                })
                .map_err(|_| BUSY)?;
            let until = Instant::now() + READY;
            loop {
                match ready.recv_timeout(Duration::from_millis(15)) {
                    Ok(state) => {
                        return state.map(|()| Self { finish, result });
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < until && !stopped() => {}
                    Err(_) => {
                        // Dropping `finish` also ends a loan that starts now.
                        alive.store(false, Ordering::Release);
                        return Err(BUSY);
                    }
                }
            }
        }

        pub(in crate::native_agent::desktop) fn give_back(self) -> Returned {
            drop(self.finish);
            self.result
                .recv_timeout(Duration::from_secs(2))
                .ok()
                .flatten()
                .unwrap_or(Returned::Failed)
        }
    }

    // It uses the desktop's one clipboard, so it does not run by itself.
    #[cfg(test)]
    #[test]
    #[ignore = "uses the clipboard of this desktop"]
    fn a_loan_returns_the_text_that_was_there() {
        let first = Loan::take("earlier", || false).unwrap();
        let mut reader = Owner::new().unwrap();
        let text = |reader: &mut Owner| {
            let (_, formats) = reader.save().unwrap();
            formats.iter().filter(|c| c.0 == TEXT).map(Copy::size).sum::<usize>()
        };
        let before = text(&mut reader);
        let second = Loan::take("another line\nand more", || false).unwrap();
        assert_ne!(text(&mut reader), before);
        assert_eq!(second.give_back(), Returned::Restored);
        assert_eq!(text(&mut reader), before);
        // The first owner lost the clipboard to the second one.
        assert_eq!(first.give_back(), Returned::Newer);
    }
}

#[cfg(windows)]
pub(super) use system::Loan;

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Fake {
        content: String,
        lent: bool,
        fail: &'static str,
        copied: bool,
    }

    impl Board for Fake {
        type Saved = String;
        fn save(&mut self) -> Result<String> {
            if self.fail == "save" {
                return Err(KEPT);
            }
            Ok(self.content.clone())
        }
        fn lend(&mut self, text: &str, _: &String) -> Result<()> {
            if self.fail == "lend" {
                self.content.clear();
                return Err(BUSY);
            }
            self.content = text.into();
            self.lent = true;
            Ok(())
        }
        fn ours(&mut self) -> bool {
            if self.copied {
                self.content = "newer".into();
            }
            !self.copied
        }
        fn put_back(&mut self, saved: String) -> bool {
            self.content = saved;
            self.fail != "back"
        }
    }

    fn board(fail: &'static str) -> Fake {
        Fake {
            content: "mine".into(),
            fail,
            ..Default::default()
        }
    }

    #[test]
    fn the_earlier_content_returns_after_the_paste() {
        let mut fake = board("");
        let order = RefCell::new(Vec::new());
        let returned = lend(
            &mut fake,
            "text",
            || true,
            |state| {
                order.borrow_mut().push(format!("ready {state:?}"));
                true
            },
            || order.borrow_mut().push("done".into()),
        );
        assert_eq!(returned, Some(Returned::Restored));
        assert_eq!(*order.borrow(), ["ready Ok(())", "done"]);
        assert!(fake.lent && fake.content == "mine");
    }

    #[test]
    fn what_cannot_be_saved_or_lent_is_not_lost() {
        for (fail, reason) in [("save", KEPT), ("lend", BUSY)] {
            let mut fake = board(fail);
            let mut told = None;
            let returned = lend(
                &mut fake,
                "text",
                || true,
                |state| {
                    told = Some(state);
                    true
                },
                || panic!("nothing was lent"),
            );
            assert_eq!((returned, told), (None, Some(Err(reason))));
            assert_eq!(fake.content, "mine");
        }
    }

    #[test]
    fn a_newer_copy_stays_and_a_failed_return_is_reported() {
        let mut fake = board("");
        fake.copied = true;
        assert_eq!(lend(&mut fake, "text", || true, |_| true, || ()), Some(Returned::Newer));
        assert_eq!(fake.content, "newer");
        assert_eq!(
            lend(&mut board("back"), "text", || true, |_| true, || ()),
            Some(Returned::Failed)
        );
    }

    #[test]
    fn a_worker_that_stopped_waiting_leaves_the_clipboard_alone() {
        let mut gone = board("");
        assert_eq!(lend(&mut gone, "text", || false, |_| panic!(), || ()), None);
        assert!(!gone.lent);
        // It stopped just after the loan began. The content still returns.
        let mut late = board("");
        let returned = lend(&mut late, "text", || true, |_| false, || panic!("nobody pastes"));
        assert_eq!(returned, Some(Returned::Restored));
        assert_eq!(late.content, "mine");
    }
}
