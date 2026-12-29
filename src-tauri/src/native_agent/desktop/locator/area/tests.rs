//! The area mode from the picture in the question to the last click: the app's
//! own code, a real driver process, and a third program with a small game.
//!
//! Only where `testbed::real_input` allows it, because the input is real. The
//! text is given. Wine has no capture, so the pictures are painted there
//! (`desktop_driver/testbed.rs`), and that it works in Wine does not prove
//! that it works in Windows.
use super::*;
use crate::{
    desktop_driver::testbed::{place_of, real_input, wine, Alone, Program, AT, BLOCK, OVER, STREAM},
    native_agent::desktop::driver::joined::{ended, pid},
};
use std::{sync::atomic::Ordering, thread};
use windows_sys::Win32::UI::WindowsAndMessaging::SetCursorPos;

const REGION: Rect = [70, 66, 350, 290];
const LONG: Duration = Duration::from_secs(30);
const DRIVER_ONLY: Tools = Tools {
    text: score,
    frames: None,
};
const PAINTED: Tools = Tools {
    text: score,
    frames: Some(STREAM),
};
/// The stream of the app. Wine starts it and it says that it cannot.
const SHIPPED: Tools = Tools {
    text: score,
    frames: Some(MODE),
};

fn score(_: &[u8], _: [u32; 2], _: &dyn Fn() -> bool) -> Result<Lines> {
    Ok(vec![("Score 12".into(), [20, 8, 80, 16])])
}

/// In place of the model: the middle of the blue block, if there is one.
fn find(rgb: &[u8], size: [u32; 2], view: Rect, _: &dyn Fn() -> bool) -> Option<([i32; 2], f64)> {
    let blue = rgb.as_chunks().0.iter().position(|pixel| *pixel == [47, 107, 255]);
    let Some(first) = blue else {
        return Some(([view[0], view[1]], 0.02));
    };
    let [x, y] = [first % size[0] as usize, first / size[0] as usize];
    Some(([x, y].map(|side| side as i32 + BLOCK as i32 / 2), 0.9))
}

fn terms(app: &str, clicks: u32) -> AreaTerms<'_> {
    AreaTerms {
        app,
        target: "the lit cell",
        region: REGION,
        seconds: 20,
        clicks,
    }
}

/// Another test may open a window over this one just then. The app refuses,
/// and it is asked again.
fn offer(app: &mut Program, tools: Tools, clicks: u32, cancel: &Arc<AtomicBool>) -> AreaOffer {
    let end = Instant::now() + LONG;
    loop {
        app.ask("front");
        thread::sleep(Duration::from_millis(60));
        input_monitor::arm_for_test();
        let name = app.app.clone();
        let deadline = Instant::now() + LONG;
        let made =
            Live::open(Desktop::new(), &name, cancel, deadline, Driver::start_watch).and_then(|(live, _, bytes)| {
                let scene = Scene::new(live, std::env::current_exe().unwrap(), &name, cancel, Tools { ..tools })?;
                scene
                    .offer(&terms(&name, clicks), &bytes, deadline, &mut find, str::to_owned)
                    .map_err(|refused| match refused {
                        Refused::Task(reason) => reason,
                        Refused::Answer(answer) => panic!("{answer}"),
                    })
            });
        match made {
            Ok(offer) => return offer,
            Err(reason) => assert!(Instant::now() < end, "{reason}"),
        }
    }
}

thread_local! {
    static STOP: Cell<Option<Arc<AtomicBool>>> = const { Cell::new(None) };
}

/// The person presses Stop in the middle of the reading.
fn stopped(_: &[u8], _: [u32; 2], stop: &dyn Fn() -> bool) -> Result<Lines> {
    assert!(!stop());
    STOP.take().expect("one reading").store(true, Ordering::Release);
    assert!(stop());
    Err("stopped")
}

struct Game {
    app: Program,
    cancel: Arc<AtomicBool>,
    _alone: Alone,
}

impl Game {
    fn open() -> Option<Self> {
        real_input().then(|| {
            let alone = Alone::wait();
            // SAFETY: plain values.
            unsafe { SetCursorPos(5, 5) };
            let mut app = Program::named("app");
            app.ask("picture 1000");
            Self {
                app,
                cancel: Arc::default(),
                _alone: alone,
            }
        })
    }
}

/// Where it was pressed since the last time.
fn presses(app: &mut Program) -> Vec<[i32; 2]> {
    let mut found = Vec::new();
    for line in app.seen() {
        // A quick second press on the same place comes as a double click.
        let press = line
            .strip_prefix("0x201 0x1 ")
            .or_else(|| line.strip_prefix("0x203 0x1 "));
        if let Some(at) = press.and_then(|rest| rest.split(' ').next()) {
            let (x, y) = at.split_once(',').unwrap();
            found.push([x.parse().unwrap(), y.parse().unwrap()]);
        }
    }
    found
}

/// The ends that a window of another test can bring about on this display. The
/// run is then made again, like the look before it. What was clicked until
/// then is checked all the same.
fn disturbed(end: &End) -> bool {
    matches!(
        end.why,
        Why::ClickFailed
            | Why::Covered
            | Why::FrontChanged
            | Why::FrontUnknown
            | Why::NoPicture
            | Why::TooSlow
            | Why::UserInput
    )
}

fn middle(turn: u32) -> [i32; 2] {
    place_of(turn).map(|side| (side + BLOCK / 2) as i32)
}

#[test]
fn a_stop_while_the_text_is_read_ends_the_task_and_is_no_answer_for_the_model() {
    let Some(mut game) = Game::open() else { return };
    let end = Instant::now() + LONG;
    loop {
        game.app.ask("front");
        thread::sleep(Duration::from_millis(60));
        input_monitor::arm_for_test();
        let (name, cancel) = (game.app.app.clone(), Arc::default());
        let deadline = Instant::now() + LONG;
        let opened = Live::open(Desktop::new(), &name, &cancel, deadline, Driver::start_watch);
        let (live, _, bytes) = match opened {
            Ok(opened) => opened,
            Err(reason) => {
                assert!(Instant::now() < end, "{reason}");
                continue;
            }
        };
        let tools = Tools {
            text: stopped,
            ..DRIVER_ONLY
        };
        let scene = Scene::new(live, std::env::current_exe().unwrap(), &name, &cancel, tools).unwrap();
        STOP.set(Some(cancel.clone()));
        let made = scene.offer(&terms(&name, 1), &bytes, deadline, &mut find, str::to_owned);
        assert!(matches!(made, Err(Refused::Task(reason)) if check_cancel(&cancel) == Err(reason)));
        return;
    }
}

#[test]
fn the_block_is_clicked_in_each_new_place_up_to_the_agreed_number() {
    let Some(mut game) = Game::open() else { return };
    for (tools, streamed) in [(DRIVER_ONLY, false), (PAINTED, true), (SHIPPED, !wine())] {
        let end = Instant::now() + LONG;
        loop {
            game.app.ask("picture 1000");
            let mut offer = offer(&mut game.app, Tools { ..tools }, 4, &game.cancel);
            assert!(offer.preview.starts_with("data:image/jpeg;base64,"));
            assert!(offer.question.contains("#2f6bff") && !offer.question.contains("Score 12"));
            assert_eq!(
                (offer.target.as_str(), offer.area()),
                ("the lit cell", (REGION, [400, 300]))
            );
            assert_eq!(presses(&mut game.app), [[0; 2]; 0], "a question clicks nothing");
            let driver = pid(&offer.scene.live.driver);
            // The loop opens the frames itself. This only tells that they are there.
            assert_eq!(offer.scene.open(), streamed);
            offer.scene.close();

            let report = offer.run(&mut find, &game.cancel);
            // The last press can still be on its way to the window.
            thread::sleep(Duration::from_millis(100));
            let clicked = presses(&mut game.app);
            let places = [0, 1, 2, 3].map(middle);
            assert!(ended(driver), "the driver outlived the run");
            assert!(
                places.starts_with(&clicked) && clicked.len() >= report.clicks as usize,
                "{clicked:?} {:?}",
                report.end
            );
            if disturbed(&report.end) && Instant::now() < end {
                continue;
            }
            assert_eq!(
                (report.clicks, clicked.len(), report.end.why),
                (4, 4, Why::LimitClicks),
                "{:?}",
                report.end
            );
            break;
        }
    }
}

/// What the person or a program does in the middle of a run.
#[test]
fn whatever_changes_ends_the_run_and_nothing_more_is_clicked() {
    let Some(mut game) = Game::open() else { return };
    let mut other = Program::start("front");
    for tools in [DRIVER_ONLY, PAINTED] {
        let mut end = Instant::now() + LONG;
        let mut changes = [
            ("title Another page", Why::WindowChanged),
            ("move 230,190", Why::WindowChanged),
            ("front", Why::FrontChanged),
            ("pointer", Why::UserInput),
            ("cancel", Why::Paused),
            ("over", Why::Absent),
        ]
        .into_iter()
        .peekable();
        while let Some((what, why)) = changes.peek().copied() {
            game.app.ask("picture 1000");
            game.app.ask(&format!("title {}", game.app.title.clone()));
            game.app.ask(&format!("move {},{}", AT[0], AT[1]));
            game.cancel = Arc::default();
            let offer = offer(&mut game.app, Tools { ..tools }, 500, &game.cancel);
            let cancel = game.cancel.clone();
            let over = AtomicBool::new(false);
            let (report, clicked, changed) = thread::scope(|threads| {
                let (app, other) = (&mut game.app, &mut other);
                let over = &over;
                let change = threads.spawn(move || {
                    // Some clicks first, so that this is in the middle.
                    let mut clicked = 0;
                    while clicked < 2 {
                        if over.load(Ordering::Acquire) {
                            return (clicked, false);
                        }
                        clicked += presses(app).len();
                    }
                    match what {
                        "front" => drop(other.ask("front")),
                        // For a while, as a person does. One move in the middle of a
                        // click is lost, because the release puts the pointer back.
                        "pointer" => (0..20).for_each(|step| {
                            // SAFETY: plain values.
                            unsafe { SetCursorPos(7 + step, 9) };
                            thread::sleep(Duration::from_millis(15));
                        }),
                        "cancel" => cancel.store(true, Ordering::Release),
                        "over" => drop(app.ask(&format!("picture {OVER}"))),
                        change => drop(app.ask(change)),
                    }
                    (clicked, true)
                });
                let report = offer.run(&mut find, &game.cancel);
                over.store(true, Ordering::Release);
                let (clicked, changed) = change.join().unwrap();
                (report, clicked, changed)
            });
            thread::sleep(Duration::from_millis(100));
            let clicked = (clicked + presses(&mut game.app).len()) as u32;
            // A change between the last look and a click is found by the check right before the click.
            let held = report.end.why == Why::ClickFailed
                && format!("{:?}", report.end).contains("before dispatch. No input was sent.");
            // A press that could not be confirmed is not counted as sent, and is the last one.
            let unsure = u32::from(!held);
            assert!(
                (report.clicks..=report.clicks + unsure).contains(&clicked),
                "{what} {clicked} {}",
                report.clicks
            );
            let right = changed && (report.end.why == why || held);
            if !right && disturbed(&report.end) && Instant::now() < end {
                continue;
            }
            assert!(right && clicked >= 2, "{what} {:?}", report.end);
            changes.next();
            end = Instant::now() + LONG;
        }
    }
}

#[test]
fn the_frames_end_with_their_owner_with_the_driver_and_with_a_pause() {
    let Some(mut game) = Game::open() else { return };
    let mut open = |cancel: &Arc<AtomicBool>| {
        let mut offer = offer(&mut game.app, PAINTED, 4, cancel);
        assert!(offer.scene.open());
        let pid = offer.scene.frames.as_ref().unwrap().pid();
        assert!(matches!(offer.scene.frame(0, Duration::from_secs(5)), Shot::New(_)));
        (offer, pid)
    };
    let cancel = Arc::default();
    let (mut offer, pid) = open(&cancel);
    offer.scene.close();
    assert!(ended(pid), "the frames outlived their owner");

    let (mut offer, pid) = open(&cancel);
    let frames = offer.scene.frames.take();
    drop(offer);
    assert!(ended(pid), "the frames outlived the driver");
    drop(frames);

    let (mut offer, _) = open(&cancel);
    cancel.store(true, Ordering::Release);
    assert!(matches!(offer.scene.frame(0, Duration::from_secs(5)), Shot::Lost));
    offer.scene.close();
    assert!(!offer.scene.open(), "nothing starts after a pause");
    let report = offer.run(&mut find, &cancel);
    assert_eq!((report.clicks, report.end.why), (0, Why::Paused));
    assert_eq!(presses(&mut game.app), [[0; 2]; 0]);
}
