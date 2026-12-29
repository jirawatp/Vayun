//! Everything the app can ask of its driver, asked of the real one: the app's
//! own code on this side, a real second process, and a window of a third
//! program that says what it got.
//!
//! Only on the virtual display of Wine and on a hosted runner with Windows
//! (`testbed::real_input`), because the input is real and would go to a
//! person's desktop anywhere else. Wine takes no pictures of windows, so the
//! driver paints them there (`desktop_driver/capture/painted.rs`). The rest is
//! the code that ships. That it works in Wine does not prove that it works in
//! Windows.
use super::super::{
    super::input_monitor,
    protocol::{Dispatch, Input},
    Desktop, DirectedProfile, WindowImage, RESTARTING,
};
use super::*;
use crate::desktop_driver::testbed::{on_the_way, pixel, real_input, wine, Alone, Program, AT, SIZE};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use windows_sys::Win32::{
    Foundation::{POINT, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
        },
        Threading::{OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE},
    },
    UI::{
        Input::KeyboardAndMouse::GetAsyncKeyState,
        WindowsAndMessaging::{GetCursorPos, SetCursorPos},
    },
};

mod beside;
mod controls;
pub(super) mod forged;
mod lists;
mod screen;
mod takeover;

const LONG: Duration = Duration::from_secs(30);
const PROFILE: DirectedProfile = DirectedProfile::Mcp;
const DOWN: &str = "0x201 ";
const UP: &str = "0x202 ";
const DROP: &str = "0x1f ";
/// A move with our left button down.
const HELD: &str = "0x200 0x1 ";
const CLIENT: &str = "--driver-test-client";

/// Runs before libtest looks at the arguments, see `testbed.rs`. Plays an app
/// with a driver, until it is killed.
#[used]
#[link_section = ".CRT$XCU"]
static EARLY: extern "C" fn() = early;

extern "C" fn early() {
    if std::env::args().nth(1).as_deref() == Some(CLIENT) {
        input_monitor::arm_for_test();
        let driver = Driver::start(&std::env::current_exe().unwrap(), &Arc::default()).unwrap();
        println!("{}", driver.process.id());
        thread::sleep(LONG);
        std::process::exit(0);
    }
}

struct Scene {
    desktop: Desktop,
    cancel: Arc<AtomicBool>,
    app: Program,
    /// Another program, over a part of the window of `app`.
    cover: Option<Program>,
    _alone: Alone,
}

impl Scene {
    fn open(covered: bool) -> Option<Self> {
        Self::with("app", covered)
    }

    fn with(role: &str, covered: bool) -> Option<Self> {
        real_input().then(|| {
            let alone = Alone::wait();
            pointer_away();
            let mut app = Program::named(role);
            assert_eq!(app.ask("picture 7"), "1");
            let mut scene = Self {
                desktop: Desktop::new(),
                cancel: Arc::default(),
                app,
                cover: covered.then(|| Program::start("cover")),
                _alone: alone,
            };
            scene.reset();
            scene
        })
    }

    /// As after the pause that follows a failed input.
    fn reset(&mut self) {
        self.desktop = Desktop::new();
        self.cancel = Arc::default();
        input_monitor::arm_for_test();
    }

    /// Other tests open and close windows on this display. The app then
    /// refuses, as it should, and is asked again.
    fn again<T>(&mut self, mut act: impl FnMut(&mut Self) -> Result<T>) -> T {
        let end = Instant::now() + LONG;
        loop {
            pointer_away();
            let front = self.cover.as_mut().unwrap_or(&mut self.app);
            front.ask("front");
            self.settled();
            match act(self) {
                Ok(done) => return done,
                Err(reason) => {
                    let front = Foreground::get().map(|front| front.app);
                    assert!(Instant::now() < end, "{reason} {front:?} {}", self.app.app);
                }
            }
            self.reset();
        }
    }

    fn action(&self, kind: &str, more: Value) -> Value {
        let mut action = json!({"version": 1, "kind": kind, "app": self.app.app});
        action
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        action
    }

    fn picture(&self) -> Value {
        self.action("read", json!({"view": "image"}))
    }

    fn perform(&mut self, action: &Value) -> Result<Vec<Value>> {
        match self.cover {
            Some(_) => self.desktop.perform_directed(action, PROFILE, &self.cancel),
            None => self.desktop.perform(action, None, &self.cancel),
        }
    }

    /// What the window got, once nothing more comes.
    fn settled(&mut self) -> Vec<String> {
        let mut all = Vec::new();
        let mut quiet = 0;
        while quiet < 3 {
            thread::sleep(Duration::from_millis(30));
            let more = self.app.seen();
            quiet = if more.is_empty() { quiet + 1 } else { 0 };
            all.extend(more);
        }
        all
    }

    /// Reads the window and sends one approved input to it.
    fn send(&mut self, action: &Value) -> Vec<String> {
        let read = match action.get("app") {
            Some(_) => self.picture(),
            None => json!({"version": 1, "kind": "read"}),
        };
        self.again(|scene| {
            // The questions before a step without a name look at the screen.
            if read.get("app").is_none() {
                scene.desktop.ask_screen()?;
            }
            let shown = scene.perform(&read)?;
            assert_eq!(shown[1]["type"], "image");
            scene.settled();
            if read.get("app").is_none() {
                scene.desktop.under(action)?;
            }
            scene.perform(action)?;
            Ok(scene.settled())
        })
    }

    fn driver(&self) -> u32 {
        self.desktop.driver.as_ref().map_or(0, |driver| driver.process.id())
    }

    /// Runs a drag and does something while the window has its button down.
    /// Gives what the window got and what the app said.
    fn interrupted(&mut self, action: &Value, act: impl Fn(u32, &AtomicBool) + Sync) -> (&'static str, Vec<String>) {
        let read = self.picture();
        self.again(|scene| {
            scene.perform(&read)?;
            scene.settled();
            let (pid, cancel) = (scene.driver(), scene.cancel.clone());
            let over = AtomicBool::new(false);
            let Self {
                desktop, app, cover, ..
            } = scene;
            let (result, mut lines) = thread::scope(|threads| {
                let watcher = threads.spawn(|| {
                    let mut lines = Vec::new();
                    while !over.load(Ordering::Acquire) {
                        lines.extend(app.seen());
                        if lines.iter().any(|line| line.starts_with(HELD)) {
                            act(pid, &cancel);
                            break;
                        }
                    }
                    lines
                });
                let result = match cover {
                    Some(_) => desktop.perform_directed(action, PROFILE, &cancel),
                    None => desktop.perform(action, None, &cancel),
                };
                over.store(true, Ordering::Release);
                (result, watcher.join().unwrap())
            });
            lines.extend(scene.settled());
            let Err(reason) = result else {
                return Err("the drag was over before it was stopped");
            };
            assert!(ended(pid), "the driver outlived a failed input");
            // It can also have been refused because another test got in between.
            match lines.iter().any(|line| line.starts_with(HELD)) {
                true => Ok((reason, lines)),
                false => Err(reason),
            }
        })
    }
}

fn count(lines: &[String], start: &str) -> usize {
    lines.iter().filter(|line| line.starts_with(start)).count()
}

fn process(pid: u32, right: u32) -> Option<OwnedHandle> {
    // SAFETY: a plain call. The new handle is owned here, if there is one.
    unsafe {
        let handle = OpenProcess(right, 0, pid);
        (!handle.is_null()).then(|| OwnedHandle::from_raw_handle(handle))
    }
}

/// Whether this process of ours is gone, or goes within a second.
pub(in crate::native_agent::desktop) fn ended(pid: u32) -> bool {
    // SAFETY: an open handle and a time.
    process(pid, PROCESS_SYNCHRONIZE)
        .is_none_or(|process| unsafe { WaitForSingleObject(process.as_raw_handle(), 1000) } != WAIT_TIMEOUT)
}

/// As if this driver of ours crashed.
pub(super) fn end(pid: u32) {
    let driver = process(pid, PROCESS_TERMINATE).expect("the driver we started");
    // SAFETY: an open handle of our own child.
    unsafe { TerminateProcess(driver.as_raw_handle(), 1) };
}

pub(in crate::native_agent::desktop) fn pid(driver: &Driver) -> u32 {
    driver.process.id()
}

/// The programs this process started. The system adds a console host, because
/// a test program is a console program and the app is not.
fn children(of: u32) -> Vec<String> {
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = Vec::new();
    // SAFETY: a new handle owned here, and an exclusive buffer with its size.
    unsafe {
        let list = OwnedHandle::from_raw_handle(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0));
        let mut more = Process32FirstW(list.as_raw_handle(), &mut entry);
        while more != 0 {
            let length = entry.szExeFile.iter().position(|unit| *unit == 0).unwrap();
            let name = String::from_utf16_lossy(&entry.szExeFile[..length]);
            if entry.th32ParentProcessID == of && !name.eq_ignore_ascii_case("conhost.exe") {
                found.push(name);
            }
            more = Process32NextW(list.as_raw_handle(), &mut entry);
        }
    }
    found
}

/// Far from every window of these tests. Wine counts a window that appears
/// under the pointer as input, and the shield of a drag is one. On a loaded PC
/// a move of the test before this one can still arrive and has to be undone.
fn pointer_away() {
    // SAFETY: plain values.
    unsafe { SetCursorPos(5, 5) };
}

fn pointer() -> [i32; 2] {
    let mut at = POINT::default();
    // SAFETY: one exclusive buffer.
    unsafe { GetCursorPos(&mut at) };
    [at.x, at.y]
}

fn button_down() -> bool {
    // SAFETY: a key number.
    [1, 2].iter().any(|key| unsafe { GetAsyncKeyState(*key) } < 0)
}

#[test]
fn the_window_in_front_gets_every_kind_of_approved_input() {
    let Some(mut scene) = Scene::open(false) else { return };
    let click = scene.action("click", json!({"x": 50, "y": 60}));
    assert_eq!(scene.send(&click), ["0x201 0x1 50,60 10", "0x202 0x0 50,60 00"]);
    // One driver for all of it, and it starts no other program.
    let driver = scene.driver();
    assert_eq!(children(driver), [""; 0]);
    let twice = scene.action("double_click", json!({"x": 90, "y": 60}));
    let expected = [
        "0x201 0x1 90,60 10",
        "0x202 0x0 90,60 00",
        "0x203 0x1 90,60 10",
        "0x202 0x0 90,60 00",
    ];
    assert_eq!(scene.send(&twice), expected);
    let right = scene.action("right_click", json!({"x": 50, "y": 60}));
    assert_eq!(scene.send(&right), ["0x204 0x2 50,60 01", "0x205 0x0 50,60 00"]);
    let wheel = scene.action("scroll", json!({"x": 70, "y": 80, "direction": "down", "pages": 1.5}));
    let turns = |delta: i32| format!("0x20a {:#x} 270,240 00", (delta << 16) as u32);
    assert_eq!(scene.send(&wheel), [turns(-360), turns(-180)]);

    let drag = scene.action("drag", json!({"x": 60, "y": 50, "end_x": 300, "end_y": 200}));
    let lines = scene.send(&drag);
    assert_eq!(lines[0], "0x201 0x1 60,50 10");
    assert_eq!(lines.last().unwrap(), "0x202 0x0 300,200 00");
    on_the_way(&lines, HELD, [[60, 50], [300, 200]]);
    if wine() {
        assert!(lines.contains(&"0x200 0x1 180,125 10".into()), "{lines:?}");
    }
    assert_eq!(count(&lines, UP), 1);

    let characters = |lines: Vec<String>| -> Vec<String> {
        let code = |line: &String| line.strip_prefix("0x102 ").map(str::to_owned);
        lines.iter().filter_map(code).collect()
    };
    let text = scene.action("type", json!({"text": "a\u{e01}\u{1f600}"}));
    assert_eq!(characters(scene.send(&text)), ["0x61", "0xe01", "0xd83d", "0xde00"]);
    let chord = scene.action("key", json!({"text": "ctrl+shift+left"}));
    let keys = [
        "0x100 0x11",
        "0x100 0x10",
        "0x100 0x25",
        "0x101 0x25",
        "0x101 0x10",
        "0x101 0x11",
    ];
    assert_eq!(scene.send(&chord), keys);

    // Without a name the whole screen is shown, and points are its pixels.
    let bare = json!({"version": 1, "kind": "click", "x": AT[0] + 50, "y": AT[1] + 60});
    assert_eq!(scene.send(&bare), ["0x201 0x1 50,60 10", "0x202 0x0 50,60 00"]);
    let point = json!({"version": 1, "kind": "point", "x": AT[0] + 33, "y": AT[1] + 44});
    assert_eq!(scene.send(&point), [""; 0]);
    assert_eq!(pointer(), [AT[0] + 33, AT[1] + 44]);
    assert!(!button_down());

    // After a driver that worked the next one may start at once.
    let driver = scene.driver();
    scene.desktop.step_aside();
    assert!(driver != 0 && ended(driver));
    assert!(scene.desktop.connect(&scene.cancel).is_ok());
    let driver = scene.driver();
    scene.desktop.retire();
    assert!(driver != 0 && ended(driver));
    assert_eq!(scene.desktop.connect(&scene.cancel).err(), Some(RESTARTING));
}

/// Calculator and Settings: a frame, and in it the window of another program.
#[test]
fn a_store_app_is_clicked_through_its_frame_and_nothing_else_there_is() {
    for covered in [false, true] {
        let Some(mut scene) = Scene::with("frame", covered) else {
            return;
        };
        let mut inner = Program::start(&format!("content {}", scene.app.number()));
        let mut guest = Program::start(&format!("guest {}", scene.app.number()));
        let picture = scene.picture();
        let click = |x, y| json!({"x": x, "y": y});
        let app = scene.action("click", click(50, 100));
        let lines = scene.again(|scene| {
            inner.seen();
            scene.perform(&picture)?;
            scene.settled();
            scene.perform(&app)?;
            Ok(scene.settled())
        });
        assert_eq!(lines, [""; 0], "the frame gets nothing");
        assert_eq!(inner.seen(), ["0x201 0x1 50,60 10", "0x202 0x0 50,60 00"], "{covered}");
        // The title belongs to the frame.
        let title = scene.action("click", click(50, 20));
        assert_eq!(scene.send(&title), ["0x201 0x1 50,20 10", "0x202 0x0 50,20 00"]);
        // A window of a third program in the same frame.
        let other = scene.action("click", click(250, 20));
        scene.again(|scene| {
            scene.perform(&picture)?;
            assert!(scene.perform(&other).is_err());
            assert_eq!(scene.settled(), [""; 0]);
            Ok(())
        });
        assert_eq!(guest.seen(), [""; 0]);
        // Another app in the same place is not the one of the picture.
        scene.again(|scene| {
            scene.perform(&picture)?;
            inner = Program::start(&format!("content {}", scene.app.number()));
            assert!(scene.perform(&app).is_err());
            Ok(())
        });
        assert_eq!(inner.seen(), [""; 0]);
    }
}

#[test]
fn a_changed_window_gets_nothing() {
    const PIXELS: &str = "Window pixels or geometry changed since the approved read. Read it again.";
    const WINDOW: &str = "Foreground window identity, focus or geometry changed during the operation.";
    let Some(mut scene) = Scene::open(false) else { return };
    let (picture, click) = (scene.picture(), scene.action("click", json!({"x": 50, "y": 60})));
    let title = scene.app.title.clone();
    let changes = [
        ("picture 8", PIXELS, "picture 7"),
        ("title Another", WINDOW, &format!("title {title}")),
        ("move 210,160", WINDOW, "move 200,160"),
    ];
    for (change, expected, back) in changes {
        scene.again(|scene| {
            scene.perform(&picture)?;
            scene.app.ask(change);
            let result = scene.perform(&click);
            let seen = scene.settled();
            scene.app.ask(back);
            assert_eq!(seen, [""; 0], "{change}");
            match result {
                Err(reason) if reason == expected => Ok(()),
                Err(reason) => Err(reason),
                Ok(_) => panic!("sent after: {change}"),
            }
        });
    }
}

/// Only a picture that somebody looks at is packed. The window is taken just as often, and the same is sent and refused
/// as with a driver that has no digests.
#[test]
fn a_window_is_compared_without_its_picture_and_no_less_strictly() {
    const PIXELS: &str = "Window pixels or geometry changed since the approved read. Read it again.";
    const UNPROVEN: &str = "This window has no verified way to take input in the background.";
    for (covered, taken, refusal) in [(false, 2, PIXELS), (true, 3, UNPROVEN)] {
        let Some(mut scene) = Scene::open(covered) else { return };
        let (picture, click) = (scene.picture(), scene.action("click", json!({"x": 50, "y": 60})));
        let mut answers = Vec::new();
        for (digests, changed) in [(true, false), (false, false), (true, true), (false, true)] {
            scene.reset();
            let (tally, seen) = scene.again(|scene| {
                let tally = tally::begin();
                let result = scene.perform(&picture).and_then(|_| {
                    let driver = scene.desktop.driver.as_mut().unwrap();
                    assert!(driver.digests);
                    if !digests {
                        driver.only_looks();
                    }
                    if changed {
                        scene.app.ask("picture 8");
                    }
                    scene.perform(&click)
                });
                tally::join(None);
                let seen = scene.settled();
                scene.app.ask("picture 7");
                match result {
                    Ok(_) => assert!(!changed, "sent to a changed window"),
                    Err(reason) if changed && reason.starts_with(refusal) => {}
                    Err(reason) => return Err(reason),
                }
                Ok((tally::take(&tally), seen))
            });
            println!("covered {covered}, digests {digests}, changed {changed}: {tally:?}");
            // The change is found before the input, so there is no look after it.
            let taken = if changed { 2 } else { taken };
            assert_eq!(tally.count("capture"), taken);
            assert_eq!(tally.packed, if digests { 1 } else { taken });
            answers.push(seen);
        }
        assert!(!answers[0].is_empty() && answers[0] == answers[1], "{answers:?}");
        assert!(answers[2].is_empty() && answers[3].is_empty(), "{answers:?}");
    }
}

/// The size of a picture that is meant for a model. It shows the window as it
/// is: every pixel in its place and nothing of the pointer or another window.
fn size(image: WindowImage, app: &str) -> [u32; 2] {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let png = STANDARD.decode(image.into_png(app).unwrap()).unwrap();
    let (pixels, size) = crate::native_agent::locator::decode(&png).unwrap();
    let mut shown = pixels.as_chunks().0.iter().enumerate();
    let wrong = shown.find(|(at, shown)| **shown != pixel(*at as u32 % size[0], *at as u32 / size[0], 7));
    assert_eq!(wrong, None);
    size
}

#[test]
fn every_way_to_read_the_window_in_front_is_answered() {
    let Some(mut scene) = Scene::open(false) else { return };
    let (app, picture) = (scene.app.app.clone(), scene.picture());
    let whole = SIZE.map(|side| side as u32);
    // Several pictures in a row under one approval.
    scene.again(|scene| {
        let approved = Some((Instant::now(), Arc::default()));
        scene.desktop.perform(&picture, approved, &scene.cancel)?;
        let image = &scene.desktop.seen.as_ref().unwrap().image;
        assert_eq!(image.rect, [AT[0], AT[1], SIZE[0], SIZE[1]]);
        Ok(())
    });
    // One picture for a locator, for a first question, and in Private mode.
    let locator = scene.again(|scene| scene.desktop.locator_image(&app, &scene.cancel));
    assert_eq!(size(locator, &app), whole);
    let first = scene.again(|scene| {
        let first = Desktop::first_window(&scene.cancel)?;
        assert_eq!(first.app(), app);
        scene.desktop.first_image(first, &scene.cancel)
    });
    assert_eq!(size(first, &app), whole);
    let private = scene.again(|scene| {
        let mut closed = Desktop::with_door(Door::Closed);
        closed
            .private_image(&app, &picture, &scene.cancel)
            .map(|(_, image)| image)
    });
    assert_eq!(size(private, &app), whole);
    let click = scene.action("click", json!({"x": 50, "y": 60}));
    let lines = scene.again(|scene| {
        scene.desktop.perform_private(&app, &picture, &scene.cancel)?;
        scene.desktop.perform_private(&app, &click, &scene.cancel)?;
        Ok(scene.settled())
    });
    assert_eq!(lines, ["0x201 0x1 50,60 10", "0x202 0x0 50,60 00"]);
}

#[test]
fn a_located_button_is_clicked_once_and_a_watched_one_each_time() {
    let Some(mut scene) = Scene::open(false) else { return };
    let app = scene.app.app.clone();
    let expected = ["0x201 0x1 50,60 10", "0x202 0x0 50,60 00"];
    let soon = || Instant::now() + Duration::from_secs(20);
    let lines = scene.again(|scene| {
        let desktop = std::mem::replace(&mut scene.desktop, Desktop::new());
        let found = desktop.locator_candidate(&app, &scene.cancel, soon(), |_| Ok([50, 60]))?;
        found.verify(&scene.cancel, soon())?.send(&scene.cancel, soon())?;
        Ok(scene.settled())
    });
    assert_eq!(lines, expected);

    // A new driver does not know the last click of the one before it. In the
    // app a question and a model lie between two of them.
    thread::sleep(Duration::from_millis(600));

    // `Watch` also reads the text on the picture, which Wine cannot do. These
    // are its calls to the driver.
    scene.again(|scene| {
        let (window, cancel) = (Foreground::get()?, &scene.cancel);
        let mut driver = Driver::start_watch(&std::env::current_exe().unwrap(), cancel)?;
        let mut binding = None;
        for _ in 0..3 {
            let guard = Guard::arm(window.clone(), Instant::now(), cancel)?;
            let (bound, frame) = driver.locator_sample(&window, &app, binding.as_ref(), cancel, soon())?;
            let click = Input::Click {
                x: 50,
                y: 60,
                button: "left",
                count: 1,
            };
            let Dispatch::Driver(intent, point) = frame.image.intent(bound.clone(), click, true)? else {
                panic!("a click goes to the driver");
            };
            driver.watch_click(intent, guard.with_point(point), cancel, soon())?;
            binding = Some(bound);
            // The app may be paused between two clicks by other tests.
            let mut lines = Vec::new();
            while count(&lines, UP) == 0 {
                lines.extend(scene.app.seen());
            }
            assert_eq!(lines, expected);
        }
        Ok(())
    });
}

#[test]
fn a_covered_window_gets_its_input_and_the_desktop_none() {
    let Some(mut scene) = Scene::open(true) else { return };
    let at = pointer();
    let cover = scene.cover.as_mut().unwrap();
    cover.ask("front");
    cover.seen();
    // This point lies under the other window.
    let click = scene.action("click", json!({"x": 70, "y": 60}));
    assert_eq!(scene.send(&click), ["0x201 0x1 70,60 10", "0x202 0x0 70,60 00"]);
    assert_eq!(children(scene.driver()), [""; 0]);
    let twice = scene.action("double_click", json!({"x": 70, "y": 60}));
    let expected = [
        "0x201 0x1 70,60 10",
        "0x202 0x0 70,60 00",
        "0x203 0x1 70,60 10",
        "0x202 0x0 70,60 00",
    ];
    assert_eq!(scene.send(&twice), expected);
    let right = scene.action("right_click", json!({"x": 70, "y": 60}));
    assert_eq!(scene.send(&right), ["0x204 0x2 70,60 01", "0x205 0x0 70,60 00"]);
    let wheel = scene.action("scroll", json!({"x": 70, "y": 80, "direction": "down", "pages": 1.5}));
    let turns = |delta: i32| format!("0x20a {:#x} 270,240 00", (delta << 16) as u32);
    assert_eq!(scene.send(&wheel), [turns(-360), turns(-180)]);
    let drag = scene.action("drag", json!({"x": 60, "y": 50, "end_x": 300, "end_y": 200}));
    let lines = scene.send(&drag);
    assert_eq!(lines[0], "0x201 0x1 60,50 10");
    assert!(
        lines.last().unwrap().starts_with(UP) && count(&lines, HELD) > 1,
        "{lines:?}"
    );
    assert_eq!((count(&lines, DOWN), count(&lines, UP)), (1, 1));

    // Read-only, and for a planner that stays with one window.
    let (app, picture) = (scene.app.app.clone(), scene.picture());
    let shown = scene.again(|scene| scene.desktop.read_background(&picture, &scene.cancel));
    assert_eq!(shown[1]["type"], "image");
    let lines = scene.again(|scene| {
        let bar = DirectedProfile::Bar;
        let (_, image) = scene.desktop.background_image(&picture, bar, &scene.cancel)?;
        assert_eq!(size(image, &app), SIZE.map(|side| side as u32));
        scene.desktop.perform_directed(&click, bar, &scene.cancel)?;
        Ok(scene.settled())
    });
    assert_eq!(lines, ["0x201 0x1 70,60 10", "0x202 0x0 70,60 00"]);

    // The other program is still in front and noticed nothing.
    assert_eq!(scene.cover.as_mut().unwrap().seen(), [""; 0]);
    assert_eq!(pointer(), at);
    assert_eq!(scene.app.ask("capture"), "0");
    assert!(!button_down());
}

#[test]
fn a_stop_in_the_middle_of_a_drag_releases_the_button() {
    let Some(mut scene) = Scene::open(false) else { return };
    let drag = scene.action("drag", json!({"x": 20, "y": 20, "end_x": 380, "end_y": 280}));
    let (_, lines) = scene.interrupted(&drag, |_, cancel| cancel.store(true, Ordering::Release));
    assert_eq!((count(&lines, DOWN), count(&lines, UP)), (1, 1), "{lines:?}");
    assert!(lines.last().unwrap().starts_with(UP));
    assert!(!lines.contains(&"0x202 0x0 380,280 00".into()), "it went on to the end");
    assert!(!button_down());
}

#[test]
fn a_stopped_drag_in_a_covered_window_is_dropped_and_not_let_go() {
    let Some(mut scene) = Scene::open(true) else { return };
    scene.app.ask("hold");
    let drag = scene.action("drag", json!({"x": 20, "y": 20, "end_x": 380, "end_y": 280}));
    let (_, lines) = scene.interrupted(&drag, |_, cancel| cancel.store(true, Ordering::Release));
    assert_eq!((count(&lines, DOWN), count(&lines, UP)), (1, 0), "{lines:?}");
    assert!(lines.last().unwrap().starts_with(DROP), "{lines:?}");
    assert_eq!(scene.app.ask("capture"), "0");
}

#[test]
fn a_driver_that_dies_in_a_drag_leaves_no_window_with_the_mouse() {
    let Some(mut scene) = Scene::open(true) else { return };
    scene.app.ask("hold");
    let drag = scene.action("drag", json!({"x": 20, "y": 20, "end_x": 380, "end_y": 280}));
    let kill = |pid: u32, _: &AtomicBool| end(pid);
    let (reason, lines) = scene.interrupted(&drag, kill);
    assert_eq!(reason, UNKNOWN);
    assert_eq!((count(&lines, DOWN), count(&lines, UP)), (1, 0), "{lines:?}");
    // Asked once, by the app: the driver was already gone.
    assert_eq!(count(&lines, DROP), 1, "{lines:?}");
    assert_eq!(scene.app.ask("capture"), "0");
}

/// Sends no input, so this one may run on any desktop.
#[test]
fn the_driver_ends_with_an_app_that_is_killed() {
    let mut app = Command::new(std::env::current_exe().unwrap())
        .arg(CLIENT)
        .creation_flags(0x0800_0000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(app.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let driver = process(line.trim().parse().unwrap(), PROCESS_SYNCHRONIZE).expect("a running driver");
    // SAFETY: an open handle and a time, here and below.
    let wait = |time| unsafe { WaitForSingleObject(driver.as_raw_handle(), time) };
    assert_eq!(wait(0), WAIT_TIMEOUT);
    app.kill().unwrap();
    app.wait().unwrap();
    assert_eq!(wait(5000), WAIT_OBJECT_0);
}

#[test]
fn text_with_a_new_line_long_text_and_rare_keys_arrive_complete() {
    let Some(mut scene) = Scene::open(false) else { return };
    let characters = |lines: Vec<String>| -> Vec<String> {
        lines
            .iter()
            .filter_map(|line| line.strip_prefix("0x102 ").map(str::to_owned))
            .collect()
    };
    let text = scene.action("type", json!({"text": "a\nb"}));
    assert_eq!(characters(scene.send(&text)), ["0x61", "0xd", "0x62"]);
    let text = scene.action("type", json!({"text": "ก".repeat(500)}));
    assert_eq!(characters(scene.send(&text)), vec!["0xe01"; 500]);
    for name in ["super+f9", "alt+shift+a", "f24", "ctrl+["] {
        let key = scene.action("key", json!({"text": name}));
        assert!(!scene.send(&key).is_empty(), "{name}");
    }
}

#[test]
fn a_window_with_a_twin_of_another_program_still_gets_its_own_click() {
    let Some(mut scene) = Scene::open(false) else { return };
    let mut other = Program::start("front");
    other.ask(&format!("title {}", scene.app.title));
    let click = scene.action("click", json!({"x": 50, "y": 60}));
    assert_eq!(scene.send(&click), ["0x201 0x1 50,60 10", "0x202 0x0 50,60 00"]);
    let cancel = scene.cancel.clone();
    let mut driver = Driver::start(&std::env::current_exe().unwrap(), &cancel).unwrap();
    assert_eq!(
        driver.captions(&scene.app.app, &cancel).unwrap(),
        [scene.app.title.clone()]
    );
}
