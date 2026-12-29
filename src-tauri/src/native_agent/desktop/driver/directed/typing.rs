//! One approved edit on an already focused Unicode child of a background
//! window. A successful send establishes delivery only, never a text change.
use super::{beside::BESIDE, BackgroundWindow, Editor, Input, Result, DENIED, UNKNOWN};
use crate::native_agent::background_drive::editor_input;
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::HWND,
    System::Threading::GetCurrentProcessId,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_HOME, VK_LBUTTON, VK_LEFT, VK_LWIN,
            VK_MBUTTON, VK_MENU, VK_NEXT, VK_PRIOR, VK_RBUTTON, VK_RIGHT, VK_RWIN, VK_SHIFT, VK_UP, VK_XBUTTON1,
            VK_XBUTTON2,
        },
        WindowsAndMessaging::{
            GetWindowThreadProcessId, SendMessageTimeoutW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_ERRORONEXIT, WM_CHAR,
            WM_KEYDOWN, WM_KEYUP,
        },
    },
};

const TOTAL: Duration = Duration::from_millis(1500);
const ONE_MS: u32 = 75;
/// How long one character waits for a key like Shift that the person holds in
/// another window.
const PATIENCE: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Message {
    kind: u32,
    value: u16,
    bits: u32,
}

impl Message {
    fn character(value: u16) -> Self {
        Self {
            kind: WM_CHAR,
            value,
            bits: 1,
        }
    }
}

// These are the extended navigation keys, not their numeric keypad
// equivalents. Do not translate text into virtual keys or synthesize chords.
fn navigation(name: &str) -> Result<(u16, u32)> {
    match name {
        "Left" => Ok((VK_LEFT, 0x4b)),
        "Right" => Ok((VK_RIGHT, 0x4d)),
        "Up" => Ok((VK_UP, 0x48)),
        "Down" => Ok((VK_DOWN, 0x50)),
        "Home" => Ok((VK_HOME, 0x47)),
        "End" => Ok((VK_END, 0x4f)),
        "Page_Up" => Ok((VK_PRIOR, 0x49)),
        "Page_Down" => Ok((VK_NEXT, 0x51)),
        "Delete" => Ok((VK_DELETE, 0x53)),
        _ => Err(DENIED),
    }
}

fn dispatch(
    input: Input<'_>,
    mut recheck: impl FnMut(bool) -> Result<()>,
    mut deliver: impl FnMut(Message, u32) -> bool,
    mut elapsed: impl FnMut() -> Duration,
) -> Result<()> {
    let mut started = false;
    let mut one = |message| {
        let refusal = if started { UNKNOWN } else { DENIED };
        if elapsed() >= TOTAL {
            return Err(refusal);
        }
        recheck(true).map_err(|reason| if started { UNKNOWN } else { reason })?;
        let ms = TOTAL.saturating_sub(elapsed()).as_millis() as u32;
        if ms == 0 {
            return Err(refusal);
        }
        // A timeout can leave the receiver processing this very message.
        // Consume the attempt before entering Windows. Never retry a prefix
        // or send even a key-up to a receiver we can no longer verify.
        started = true;
        let delivered = deliver(message, ms.min(ONE_MS));
        let stable = recheck(false).is_ok();
        if !delivered || !stable || elapsed() >= TOTAL {
            return Err(UNKNOWN);
        }
        Ok(())
    };
    match input {
        Input::Type(text) if editor_input("type", text) => {
            // Validate the complete string before exposing its first unit.
            // A split surrogate pair or a control could change the operation.
            if text.is_empty() || text.chars().any(|c| c.len_utf16() != 1 || c.is_control()) {
                return Err(DENIED);
            }
            for unit in text.encode_utf16() {
                one(Message::character(unit))?;
            }
            Ok(())
        }
        Input::Key(key) if editor_input("key", &key) => match key.as_str() {
            "BackSpace" => one(Message::character(8)),
            "space" => one(Message::character(32)),
            name => {
                let (value, scan) = navigation(name)?;
                // Repeat count 1, extended scan code, then previous/down
                // and transition bits only on the paired release.
                let bits = 1 | (scan << 16) | (1 << 24);
                one(Message {
                    kind: WM_KEYDOWN,
                    value,
                    bits,
                })?;
                one(Message {
                    kind: WM_KEYUP,
                    value,
                    bits: bits | 0xc000_0000,
                })
            }
        },
        _ => Err(DENIED),
    }
}

fn external(hwnd: HWND) -> bool {
    let mut pid = 0;
    // SAFETY: The process id is a writable local value.
    unsafe {
        !hwnd.is_null() && GetWindowThreadProcessId(hwnd, &mut pid) != 0 && pid != 0 && pid != GetCurrentProcessId()
    }
}

fn released(keys: &[u16]) -> bool {
    // SAFETY: Only read held modifier/button flags. The caller independently
    // checks the input tick or the person's window, the focus, process
    // identity, window and consent around every message.
    keys.iter().all(|key| unsafe { GetAsyncKeyState(i32::from(*key)) } >= 0)
}

const MODIFIERS: [u16; 5] = [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN];
const BUTTONS: [u16; 5] = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2];

fn idle_external_window(hwnd: HWND) -> bool {
    external(hwnd) && released(&MODIFIERS) && released(&BUTTONS)
}

/// The text box asks for Shift and Ctrl itself, whoever holds them. A person
/// who writes elsewhere lets go of them soon.
fn soon(mut free: impl FnMut() -> bool, mut wait: impl FnMut() -> bool) -> Result<()> {
    while !free() {
        if !wait() {
            return Err(BESIDE);
        }
    }
    Ok(())
}

/// `person`: the window, if the person goes on working next to it.
pub(super) fn send(
    editor: &Editor,
    input: Input<'_>,
    person: Option<&BackgroundWindow>,
    mut recheck: impl FnMut() -> Result<()>,
) -> Result<()> {
    if cfg!(test) {
        return Err(DENIED);
    }
    let start = Instant::now();
    let hwnd = editor.handle() as HWND;
    dispatch(
        input,
        |before| {
            let Some(window) = person else {
                recheck()?;
                return idle_external_window(hwnd).then_some(()).ok_or(DENIED);
            };
            if before {
                let end = Instant::now() + PATIENCE;
                soon(
                    || released(&MODIFIERS),
                    || {
                        std::thread::sleep(Duration::from_millis(5));
                        Instant::now() < end
                    },
                )?;
            }
            // Last, because the wait took time.
            recheck()?;
            (external(hwnd) && !window.pressed()).then_some(()).ok_or(BESIDE)
        },
        |message, ms| {
            let mut result = 0;
            // SAFETY: The verified external HWND receives only scalar key
            // or character data. The result slot stays valid for this call.
            // No message pumping or unbounded wait for a responsive target.
            unsafe {
                SendMessageTimeoutW(
                    hwnd,
                    message.kind,
                    usize::from(message.value),
                    message.bits as i32 as isize,
                    SMTO_BLOCK | SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                    ms,
                    &mut result,
                ) != 0
            }
        },
        || start.elapsed(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // Pure transcript only. No real HWND, keyboard state or timer.
    fn scripted(input: Input<'_>, block_at: usize, fail_at: usize) -> (Result<()>, Vec<Message>, usize) {
        let mut sent = vec![];
        let mut checks = 0;
        let outcome = dispatch(
            input,
            |before| {
                assert_eq!(before, checks % 2 == 0);
                checks += 1;
                (checks != block_at).then_some(()).ok_or(DENIED)
            },
            |message, ms| {
                assert_eq!(ms, ONE_MS);
                sent.push(message);
                sent.len() != fail_at
            },
            || Duration::ZERO,
        );
        (outcome, sent, checks)
    }

    #[test]
    fn a_whole_string_is_checked_before_the_first_message() {
        let long = "ก".repeat(201);
        for text in ["", "ok\n", "ok\r", "ok\t", "ok😀", "ok\u{202e}", &long] {
            assert_eq!(scripted(Input::Type(text), 0, 0), (Err(DENIED), vec![], 0));
        }
        for key in ["Return", "Tab", "Enter", "Ctrl+a", "shift+Left", "Escape", "a", "F4"] {
            assert_eq!(scripted(Input::Key(key.into()), 0, 0), (Err(DENIED), vec![], 0));
        }
        assert_eq!(scripted(Input::Point([1, 1]), 0, 0), (Err(DENIED), vec![], 0));
    }

    #[test]
    fn literal_text_and_edit_characters_never_generate_key_chords() {
        let text = "วายุ A+1";
        let expected: Vec<_> = text.encode_utf16().map(Message::character).collect();
        let checks = 2 * expected.len();
        assert_eq!(scripted(Input::Type(text), 0, 0), (Ok(()), expected, checks));
        for (key, value) in [("BackSpace", 8), ("space", 32)] {
            let (outcome, sent, checks) = scripted(Input::Key(key.into()), 0, 0);
            assert_eq!(outcome, Ok(()));
            assert_eq!(sent, [Message::character(value)]);
            assert_eq!(checks, 2);
        }
    }

    #[test]
    fn navigation_is_a_single_checked_pair() {
        for (name, vk) in [
            ("Left", VK_LEFT),
            ("Right", VK_RIGHT),
            ("Up", VK_UP),
            ("Down", VK_DOWN),
            ("Home", VK_HOME),
            ("End", VK_END),
            ("Page_Up", VK_PRIOR),
            ("Page_Down", VK_NEXT),
            ("Delete", VK_DELETE),
        ] {
            let (outcome, sent, checks) = scripted(Input::Key(name.into()), 0, 0);
            assert_eq!(outcome, Ok(()));
            assert_eq!((sent.len(), checks), (2, 4));
            assert_eq!((sent[0].kind, sent[0].value), (WM_KEYDOWN, vk));
            assert_eq!((sent[1].kind, sent[1].value), (WM_KEYUP, vk));
            assert_eq!(sent[0].bits & 0xff00_ffff, 0x0100_0001);
            assert_eq!(sent[1].bits, sent[0].bits | 0xc000_0000);
        }
    }

    #[test]
    fn a_stale_receiver_or_user_stop_never_gets_a_cleanup_key() {
        let key = || Input::Key("Left".into());
        assert_eq!(scripted(key(), 1, 0), (Err(DENIED), vec![], 1));
        // A failed check just after keydown or just before keyup is terminal.
        for check in [2, 3] {
            let (outcome, sent, checks) = scripted(key(), check, 0);
            assert_eq!(outcome, Err(UNKNOWN));
            assert_eq!(checks, check);
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].kind, WM_KEYDOWN);
        }
        let (outcome, sent, checks) = scripted(key(), 0, 1);
        assert_eq!((outcome, sent.len(), checks), (Err(UNKNOWN), 1, 2));
    }

    #[test]
    fn partial_or_uncertain_text_is_never_replayed_or_completed() {
        let text = || Input::Type("ABC");
        let first = Message::character(b'A'.into());
        let second = Message::character(b'B'.into());
        assert_eq!(scripted(text(), 0, 1), (Err(UNKNOWN), vec![first], 2));
        assert_eq!(scripted(text(), 3, 0), (Err(UNKNOWN), vec![first], 3));
        assert_eq!(scripted(text(), 0, 2), (Err(UNKNOWN), vec![first, second], 4));
        assert_eq!(scripted(text(), 4, 0), (Err(UNKNOWN), vec![first, second], 4));
        assert_eq!(scripted(text(), 6, 0).0, Err(UNKNOWN));
    }

    #[test]
    fn rechecking_and_sending_share_a_single_deadline() {
        let empty = dispatch(
            Input::Type("a"),
            |_| Ok(()),
            |_, _| panic!("sent past deadline"),
            || TOTAL,
        );
        assert_eq!(empty, Err(DENIED));
        let elapsed = std::cell::Cell::new(Duration::ZERO);
        let mut checks = 0;
        let mut timeouts = vec![];
        let outcome = dispatch(
            Input::Type("abc"),
            |_| {
                checks += 1;
                if checks == 3 {
                    elapsed.set(TOTAL - Duration::from_millis(7));
                }
                Ok(())
            },
            |_, ms| {
                timeouts.push(ms);
                if timeouts.len() == 2 {
                    elapsed.set(TOTAL);
                }
                true
            },
            || elapsed.get(),
        );
        assert_eq!(outcome, Err(UNKNOWN));
        assert_eq!(timeouts, [ONE_MS, 7]);
        assert_eq!(checks, 4);
    }

    #[test]
    fn a_key_that_the_person_holds_elsewhere_is_waited_out_but_not_for_long() {
        let (mut held, mut turns) = (3, 0);
        let mut release = || {
            held -= 1;
            held < 0
        };
        assert_eq!(soon(&mut release, || true), Ok(()));
        let mut wait = || {
            turns += 1;
            turns < 5
        };
        assert_eq!(soon(|| false, &mut wait), Err(BESIDE));
        assert_eq!(turns, 5);
    }
}
