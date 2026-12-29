//! The person goes on working while a covered window gets input. Their part is
//! played by the real mouse of the test's own desktop.
use super::*;
use crate::native_agent::desktop::driver::directed::beside::BESIDE;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEINPUT,
};

pub(super) fn mouse(flags: u32, [dx, dy]: [i32; 2]) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    // SAFETY: one complete record and its size.
    assert_eq!(unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) }, 1);
}

/// Hands pause nothing until this is dropped.
pub(super) struct Free;

impl Free {
    pub(super) fn new() -> Self {
        input_monitor::free_for_test(true);
        Self
    }
}

impl Drop for Free {
    fn drop(&mut self) {
        input_monitor::free_for_test(false);
    }
}

/// A drag in the covered window while the person moves the mouse elsewhere.
fn drag_beside(scene: &mut Scene) -> Result<Vec<String>> {
    let drag = scene.action("drag", json!({"x": 60, "y": 50, "end_x": 300, "end_y": 200}));
    let read = scene.picture();
    scene.perform(&read)?;
    scene.settled();
    let over = AtomicBool::new(false);
    let cancel = scene.cancel.clone();
    let result = thread::scope(|threads| {
        threads.spawn(|| {
            while !over.load(Ordering::Acquire) {
                pointer_away();
                mouse(MOUSEEVENTF_MOVE, [1, 0]);
                thread::sleep(Duration::from_millis(20));
                mouse(MOUSEEVENTF_MOVE, [-1, 0]);
                thread::sleep(Duration::from_millis(20));
            }
        });
        let result = scene.desktop.perform_directed(&drag, PROFILE, &cancel);
        over.store(true, Ordering::Release);
        result
    });
    let lines = scene.settled();
    result.map(|_| lines)
}

#[test]
fn a_person_who_works_elsewhere_does_not_disturb_a_drag_in_a_covered_window() {
    let Some(mut scene) = Scene::open(true) else { return };
    let free = Free::new();
    let lines = scene.again(drag_beside);
    assert_eq!((count(&lines, DOWN), count(&lines, UP)), (1, 1), "{lines:?}");
    assert!(lines.last().unwrap().starts_with(UP), "{lines:?}");
    // The same in Act: the receipt says that the desktop was in use.
    drop(free);
    scene.again(|scene| match drag_beside(scene) {
        Err(reason) if reason == UNKNOWN => Ok(()),
        Err(reason) => Err(reason),
        Ok(_) => Err("the driver did not see the mouse"),
    });
}

/// Every refusal here comes before the first message, and the next read still
/// has the same driver and the same window.
#[test]
fn a_window_that_the_person_uses_gets_nothing_and_can_be_read_again() {
    let Some(mut scene) = Scene::open(true) else { return };
    let _free = Free::new();
    let (picture, click) = (scene.picture(), scene.action("click", json!({"x": 70, "y": 60})));
    let bar = DirectedProfile::Bar;
    // A place of the window that nothing covers.
    let open = [AT[0] + 300, AT[1] + 200];
    type Use = (&'static str, fn(&mut Scene, [i32; 2]), fn(&mut Scene));
    let uses: [Use; 3] = [
        (
            "holds a button over it",
            |_, [x, y]| {
                // SAFETY: plain values.
                unsafe { SetCursorPos(x, y) };
                mouse(MOUSEEVENTF_LEFTDOWN, [0, 0]);
            },
            |_| mouse(MOUSEEVENTF_LEFTUP, [0, 0]),
        ),
        (
            "changed what it shows",
            |scene, _| drop(scene.app.ask("picture 8")),
            |scene| drop(scene.app.ask("picture 7")),
        ),
        (
            "changed its focus",
            |scene, _| assert_eq!(scene.app.ask("focus"), "1"),
            |scene| assert_eq!(scene.app.ask("focus"), "1"),
        ),
    ];
    for (what, act, undo) in uses {
        scene.again(|scene| {
            scene.desktop.background_image(&picture, bar, &scene.cancel)?;
            scene.settled();
            let driver = scene.driver();
            act(scene, open);
            // A press brings the window forward in Windows. The front is
            // another check, so put the other window there again.
            scene.cover.as_mut().unwrap().ask("front");
            scene.settled();
            input_monitor::begin_step();
            let result = scene.desktop.perform_directed(&click, bar, &scene.cancel);
            let sent = scene.settled();
            undo(scene);
            scene.settled();
            pointer_away();
            assert_eq!(count(&sent, "0x201 0x1 70,60"), 0, "{what}: {sent:?}");
            match result {
                Err(reason) if reason == BESIDE => {}
                Err(reason) => return Err(reason),
                Ok(_) => panic!("sent although the person {what}"),
            }
            assert!(!input_monitor::may_have_sent(), "{what}");
            assert_eq!(scene.driver(), driver, "{what}");
            // The pin of the task holds, and the next step works.
            scene.desktop.background_image(&picture, bar, &scene.cancel)?;
            scene.settled();
            scene.desktop.perform_directed(&click, bar, &scene.cancel)?;
            assert_eq!(scene.settled(), ["0x201 0x1 70,60 10", "0x202 0x0 70,60 00"], "{what}");
            Ok(())
        });
    }
    // The window in front is the person's.
    scene.again(|scene| {
        scene.desktop.background_image(&picture, bar, &scene.cancel)?;
        scene.app.ask("front");
        scene.settled();
        input_monitor::begin_step();
        let refused = scene.desktop.perform_directed(&click, bar, &scene.cancel).is_err();
        assert!(refused && !input_monitor::may_have_sent());
        assert_eq!(count(&scene.settled(), DOWN), 0);
        Ok(())
    });
}

/// Calculator and Settings: the focus is in the window of the app, not in its frame.
#[test]
fn a_store_app_that_the_person_uses_gets_nothing() {
    let Some(mut scene) = Scene::with("frame", true) else {
        return;
    };
    let _free = Free::new();
    let mut inner = Program::start(&format!("content {}", scene.app.number()));
    let (picture, click) = (scene.picture(), scene.action("click", json!({"x": 50, "y": 100})));
    let bar = DirectedProfile::Bar;
    scene.again(|scene| {
        inner.seen();
        scene.desktop.background_image(&picture, bar, &scene.cancel)?;
        scene.settled();
        assert_eq!(inner.ask("focus"), "1");
        input_monitor::begin_step();
        let result = scene.desktop.perform_directed(&click, bar, &scene.cancel);
        scene.settled();
        assert_eq!(count(&inner.seen(), DOWN), 0);
        match result {
            Err(reason) if reason == BESIDE => {}
            Err(reason) => return Err(reason),
            Ok(_) => panic!("sent although the person was in the app"),
        }
        assert!(!input_monitor::may_have_sent());
        scene.desktop.background_image(&picture, bar, &scene.cancel)?;
        scene.settled();
        scene.desktop.perform_directed(&click, bar, &scene.cancel)?;
        scene.settled();
        assert_eq!(inner.seen(), ["0x201 0x1 50,60 10", "0x202 0x0 50,60 00"]);
        Ok(())
    });
}

/// The person begins to speak only while the window is compared once more, after their hand came to rest.
#[test]
fn a_word_said_right_before_the_input_keeps_it_back() {
    // The front is looked at twice before that.
    for (covered, heard) in [(true, 1), (false, 2)] {
        let Some(mut scene) = Scene::planted(covered, 1) else {
            return;
        };
        let list = scene.action("read", json!({"view": "tree", "full": true}));
        let steps = [
            (scene.picture(), scene.action("click", json!({"x": 70, "y": 60}))),
            (list, scene.action("click", json!({"element": 1}))),
        ];
        for (read, step) in steps {
            let lines = scene.again(|scene| {
                scene.perform(&read)?;
                scene.settled();
                let driver = scene.driver();
                input_monitor::begin_step();
                let asked = std::cell::Cell::new(0);
                let ears = input_monitor::listen(move || asked.replace(asked.get() + 1) >= heard);
                let result = scene.perform(&step);
                drop(ears);
                let sent = scene.settled();
                match result {
                    Err(input_monitor::SPOKEN) => {}
                    Err(reason) => return Err(reason),
                    Ok(_) => panic!("{step} was sent while the person spoke: {sent:?}"),
                }
                assert!(sent.is_empty() && !input_monitor::may_have_sent(), "{step} {sent:?}");
                assert_eq!(scene.driver(), driver, "nothing is wrong with the driver");
                scene.perform(&read)?;
                scene.settled();
                scene.perform(&step)?;
                Ok(scene.settled())
            });
            assert!(!lines.is_empty(), "{step}");
        }
    }
}
