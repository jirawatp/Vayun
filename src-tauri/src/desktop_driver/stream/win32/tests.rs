//! The stream as a second process: real arguments, pipes, shared memory and
//! window, and the app's own reader. Only the pictures are painted here.
use super::*;
use crate::{
    desktop_driver::{
        capture::Surface as _,
        process::tests::TestWindow,
        screen::fake::Fake,
        stream::options::arguments,
        testbed::{game, pixel, real_input, wine, Alone, Program, AT, PICTURE, SIZE},
    },
    native_agent::region::{
        windows::{LocalName, Reader},
        After, Error, Frame, Target,
    },
};
use std::{
    io::{BufRead, BufReader, Read},
    os::windows::process::CommandExt,
    process::{Child, ChildStdout, Command, Stdio},
};
use windows_sys::Win32::UI::WindowsAndMessaging::GetPropW;

/// The mode of the test program that paints instead of reading the screen.
pub(crate) const PAINTED: &str = "--driver-test-stream";
const LONG: Duration = Duration::from_secs(20);

pub(in crate::desktop_driver) fn painted(arguments: &[OsString]) -> i32 {
    crate::accessibility::record::stream_began();
    // A test display without a window in front looks locked. Tests that run at
    // the same time open and close theirs, so leave that question out.
    start(
        arguments,
        (Arc::new(directory::Live), Rc::new(Fake::new())),
        |options, bell| {
            let bell = bell.clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_millis(5));
                bell.picture();
            });
            let [width, height] = [options.target.width, options.target.height].map(|side| side as usize);
            Ok(Box::new(Paint {
                row: vec![0; width * 4],
                height,
                window: Hwnd(options.target.hwnd as isize),
            }))
        },
    )
}

struct Paint {
    row: Vec<u8>,
    height: usize,
    window: Hwnd,
}

impl Camera for Paint {
    fn newest(&mut self) -> Result<Option<u64>> {
        Ok(Some(now_ns()))
    }

    /// One colour for each picture, never black. A window with the game of
    /// `testbed.rs` gets a picture of that.
    fn copy(&mut self, row: &mut dyn FnMut(&[u8])) -> Result<()> {
        // SAFETY: a static name. The value is a number, nothing is behind it.
        let turn = unsafe { GetPropW(self.window.raw(), PICTURE) }.addr() as u32;
        if game(turn, 0, 0).is_some() {
            for y in 0..self.height {
                for (x, pixel) in self.row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let [red, green, blue] = game(turn, x as u32, y as u32).unwrap_or_default();
                    *pixel = [blue, green, red, 255];
                }
                row(&self.row);
            }
            return Ok(());
        }
        let colour = self.row[0] % 250 + 1;
        self.row.fill(colour);
        (0..self.height).for_each(|_| row(&self.row));
        Ok(())
    }
}

struct Stream {
    child: Child,
    /// `None` after the app stopped reading.
    output: Option<BufReader<ChildStdout>>,
    name: LocalName,
    target: Target,
}

impl Stream {
    fn start(mode: &str, window: &TestWindow) -> Self {
        Self::start_with(mode, window, |_| {})
    }

    fn start_with(mode: &str, window: &TestWindow, change: impl FnOnce(&mut [String; 10])) -> Self {
        Self::start_at(mode, window.hwnd(), change)
    }

    fn start_at(mode: &str, hwnd: u32, change: impl FnOnce(&mut [String; 10])) -> Self {
        let place = surface::Live.frame(Hwnd(hwnd as isize)).unwrap();
        let [width, height] = place.size().unwrap();
        let name = LocalName::new().unwrap();
        let mut target = Target {
            helper_pid: 1,
            hwnd,
            x: place.left,
            y: place.top,
            width,
            height,
            slots: 3,
        };
        let [_, mut line @ ..] = arguments(name.as_str(), &target, 100);
        change(&mut line);
        let mut child = Command::new(std::env::current_exe().unwrap())
            .arg(mode)
            .args(line)
            .creation_flags(0x0800_0000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        target.helper_pid = child.id();
        let output = child.stdout.take().map(BufReader::new);
        Self {
            child,
            output,
            name,
            target,
        }
    }

    fn ready(&mut self) -> Vec<u8> {
        let mut line = Vec::new();
        self.output.as_mut().unwrap().read_until(b'\n', &mut line).unwrap();
        line
    }

    fn number(&mut self) -> Option<u64> {
        let mut bytes = [0; 8];
        self.output.as_mut()?.read_exact(&mut bytes).ok()?;
        Some(u64::from_le_bytes(bytes))
    }

    /// The exit code, and proof that nothing was said on stderr.
    fn code(&mut self) -> Option<i32> {
        let end = Instant::now() + LONG;
        let code = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status.code();
            }
            assert!(Instant::now() < end, "the stream did not end");
            std::thread::sleep(Duration::from_millis(5));
        };
        let mut said = String::new();
        self.child.stderr.take().unwrap().read_to_string(&mut said).unwrap();
        assert_eq!(said, "");
        code
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Asks the reader until it has a picture, as the app will. Every refusal on
/// the way must be one of `passing`.
fn next(reader: &mut Reader, after: After, passing: &[Error]) -> std::result::Result<Frame, Error> {
    let end = Instant::now() + LONG;
    loop {
        match reader.next(after, None, now_ns) {
            Err(error) if passing.contains(&error) && Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(1));
            }
            answer => return answer,
        }
    }
}

const PASSING: &[Error] = &[Error::Stale, Error::Unstable];

#[test]
fn the_app_reads_the_pictures_of_the_stream_until_the_window_leaves() {
    for (verb, word, code) in [
        ("move", "-3990,-4000", None),
        ("hide", "-", None),
        ("close", "-", Some(STOPPED)),
    ] {
        let mut window = TestWindow::open("Strom 1");
        let mut stream = Stream::start(PAINTED, &window);
        let line = stream.ready();
        let mut reader = Reader::open(stream.target, &stream.name, 100, &line, || true).unwrap();
        assert_eq!(stream.number(), Some(1));
        let mut after = After {
            sequence: 0,
            time_ns: 1,
        };
        for _ in 0..10 {
            let frame = next(&mut reader, after, PASSING).unwrap();
            assert_eq!(frame.bgra.len(), 120 * 80 * 4);
            let colour = frame.bgra[0];
            assert!(colour != 0 && frame.bgra.iter().all(|byte| *byte == colour));
            assert!(frame.sequence > after.sequence && frame.captured_ns > after.time_ns);
            after = After {
                sequence: frame.sequence,
                time_ns: frame.captured_ns,
            };
        }
        window.tell(verb, word);
        // One or two pictures from before can still be there.
        let refusal = loop {
            match next(&mut reader, after, PASSING) {
                Ok(frame) => after.sequence = frame.sequence,
                Err(error) => break error,
            }
        };
        assert_eq!(refusal, Error::TargetChanged, "{verb}");
        if code.is_some() {
            assert_eq!(stream.code(), code);
        } else {
            assert!(stream.child.try_wait().unwrap().is_none(), "it can come back");
        }
    }
}

#[test]
fn the_stream_ends_with_the_app_and_takes_its_memory_along() {
    for lost in ["stdin", "stdout"] {
        let window = TestWindow::open("Strom 2");
        let mut stream = Stream::start(PAINTED, &window);
        let line = stream.ready();
        drop(Reader::open(stream.target, &stream.name, 100, &line, || true).unwrap());
        if lost == "stdin" {
            drop(stream.child.stdin.take());
        } else {
            stream.output = None;
        }
        assert_eq!(stream.code(), Some(DONE), "{lost}");
        let again = Reader::open(stream.target, &stream.name, 100, &line, || true);
        assert_eq!(again.err(), Some(Error::Unavailable));
    }
}

#[test]
fn a_reader_that_never_listens_does_not_stop_the_pictures() {
    let window = TestWindow::open("Strom 3");
    let mut stream = Stream::start(PAINTED, &window);
    let line = stream.ready();
    let mut reader = Reader::open(stream.target, &stream.name, 100, &line, || true).unwrap();
    // More numbers than a small pipe holds would block a writer that waits.
    let mut after = After {
        sequence: 150,
        time_ns: 1,
    };
    after.sequence = next(&mut reader, after, PASSING).unwrap().sequence;
    let first = stream.number().unwrap();
    let mut last = first;
    while last < after.sequence {
        let number = stream.number().unwrap();
        assert!(number > last);
        last = number;
    }
}

#[test]
fn a_wrong_start_shows_nothing() {
    let mut window = TestWindow::open("Strom 4");
    // The memory already has an owner.
    let mut first = Stream::start(PAINTED, &window);
    first.ready();
    let mut second = Stream::start_with(PAINTED, &window, |line| line[1] = first.name.as_str().into());
    assert_eq!((second.ready(), second.code()), (Vec::new(), Some(SYSTEM)));

    // Another place than the window's.
    let mut beside = Stream::start_with(PAINTED, &window, |line| line[3] = "-4000,-4000,120,79".into());
    assert_eq!((beside.ready(), beside.code()), (Vec::new(), Some(STOPPED)));

    // The real display does not reach that far. Wine cannot even say that the
    // window is in plain sight, and the desktop can look locked as above.
    let mut outside = Stream::start(super::super::MODE, &window);
    assert!(outside.ready().is_empty());
    assert!(matches!(outside.code(), Some(USAGE | STOPPED)));

    // The window that had this number is gone.
    let old = window.hwnd().to_string();
    window.tell("reopen", "Strom 4");
    let mut gone = Stream::start_with(PAINTED, &window, |line| line[5] = old);
    assert_eq!((gone.ready(), gone.code()), (Vec::new(), Some(STOPPED)));
}

/// Needs a real compositor. It shows a small window in a corner of the first
/// display, sends no input and keeps no picture.
#[test]
#[ignore = "needs a Windows desktop"]
fn the_real_display_gives_pictures_of_the_right_size() {
    let mut window = TestWindow::open("Strom 5");
    // Over everything else: a window that is covered gets no pictures.
    window.tell("top", "8,8");
    let mut stream = Stream::start(super::super::MODE, &window);
    let line = stream.ready();
    let mut reader = Reader::open(stream.target, &stream.name, 100, &line, || true).unwrap();
    let after = After {
        sequence: 0,
        time_ns: 1,
    };
    let frame = next(&mut reader, after, PASSING).unwrap();
    assert_eq!(frame.bgra.len(), 120 * 80 * 4);
    drop(stream.child.stdin.take());
    assert_eq!(stream.code(), Some(DONE));
}

/// The pictures of the area mode, from the compositor to the app's reader.
#[test]
fn the_stream_shows_the_window_as_it_is_until_it_moves() {
    if !real_input() {
        return;
    }
    if wine() {
        println!("SKIPPED: Wine has no compositor to stream from.");
        return;
    }
    let _alone = Alone::wait();
    // SAFETY: plain values. The pointer must not cover the window.
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SetCursorPos(5, 5) };
    let mut app = Program::start("app");
    app.ask("picture 7");
    assert_eq!(app.ask("front"), "1", "the window did not come to the front");
    let mut stream = Stream::start_at(super::super::MODE, app.hwnd.0 as u32, |_| {});
    let line = stream.ready();
    let mut reader = Reader::open(stream.target, &stream.name, 100, &line, || true).unwrap();
    let [width, height] = SIZE.map(|side| side as u32);
    let mut after = After {
        sequence: 0,
        time_ns: 1,
    };
    for number in [7, 8] {
        app.ask(&format!("picture {number}"));
        // The one before it can come once more.
        let end = Instant::now() + LONG;
        loop {
            let frame = next(&mut reader, after, PASSING).unwrap();
            assert!(frame.sequence > after.sequence && frame.captured_ns > after.time_ns);
            after = After {
                sequence: frame.sequence,
                time_ns: frame.captured_ns,
            };
            assert_eq!(frame.bgra.len() as u32, width * height * 4);
            let wrong = frame.bgra.as_chunks::<4>().0.iter().enumerate().find(|(at, shown)| {
                let [red, green, blue] = pixel(*at as u32 % width, *at as u32 / width, number);
                shown[..3] != [blue, green, red]
            });
            match wrong {
                None => break,
                Some(wrong) => assert!(Instant::now() < end, "picture {number}: {wrong:?}"),
            }
        }
    }
    app.ask(&format!("move {},{}", AT[0] + 10, AT[1]));
    let refusal = loop {
        match next(&mut reader, after, PASSING) {
            Ok(frame) => after.sequence = frame.sequence,
            Err(error) => break error,
        }
    };
    assert_eq!(refusal, Error::TargetChanged);
    drop(stream.child.stdin.take());
    assert_eq!(stream.code(), Some(DONE));
}
