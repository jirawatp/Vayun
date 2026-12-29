//! The step that takes over, with real windows: the covered one comes forward,
//! gets real input there, and the person's window is in front again.
use super::{
    beside::{mouse, Free},
    *,
};

/// Windows lets a program change the front if it made the last input. This one
/// does nothing.
fn may_change_the_front() {
    mouse(0, [0, 0]);
}

#[test]
fn a_covered_window_comes_forward_and_the_front_goes_back() {
    let Some(mut scene) = Scene::open(true) else { return };
    let _free = Free::new();
    let (picture, click) = (scene.picture(), scene.action("click", json!({"x": 70, "y": 60})));
    let bar = DirectedProfile::Bar;
    // Without a read there is no window that the task may bring forward.
    assert!(scene.desktop.step_forward(&scene.app.app, &scene.cancel).is_err());
    scene.again(|scene| {
        scene.desktop.background_image(&picture, bar, &scene.cancel)?;
        scene.settled();
        // A yes for another name is none for this window.
        assert!(scene.desktop.step_forward("Mail", &scene.cancel).is_err());
        scene.desktop.background_image(&picture, bar, &scene.cancel)?;
        scene.settled();
        may_change_the_front();
        let front = scene.desktop.step_forward(&scene.app.app, &scene.cancel)?;
        assert!(scene.desktop.keeps_front(&front));

        // From here on it is a window in front, with a desktop of its own.
        let mut ahead = Desktop::new(Path::new("not used"));
        ahead.perform(&picture, None, &scene.cancel)?;
        assert!(ahead.read_of(&front));
        scene.settled();
        ahead.perform(&click, None, &scene.cancel)?;
        assert_eq!(scene.settled(), ["0x201 0x1 70,60 10", "0x202 0x0 70,60 00"]);
        // Input can change its title.
        scene.app.ask("title Changed");

        may_change_the_front();
        if !ahead.give_back(&front) {
            return Err("the front was not asked for");
        }
        let end = Instant::now() + Duration::from_secs(3);
        while scene.desktop.keeps_front(&front) {
            if Instant::now() > end {
                return Err("the front did not go back");
            }
            thread::sleep(Duration::from_millis(50));
        }
        // Wine changes the focus, but not which window is above. Windows does both.
        scene.cover.as_mut().unwrap().ask("front");
        // Another try finds another window in front and leaves it there.
        assert!(!ahead.give_back(&front));

        // The same window is read behind again, as it is now, and is pinned.
        scene.desktop.background_image(&picture, bar, &scene.cancel)?;
        scene.settled();
        scene.desktop.perform_directed(&click, bar, &scene.cancel)?;
        assert_eq!(scene.settled(), ["0x201 0x1 70,60 10", "0x202 0x0 70,60 00"]);
        scene.app.ask("title Once more");
        assert!(scene.desktop.background_image(&picture, bar, &scene.cancel).is_err());
        Ok(())
    });
}

/// The person closes or replaces the window while the question waits.
#[test]
fn a_window_that_is_gone_does_not_come_forward() {
    let Some(mut scene) = Scene::open(true) else { return };
    let _free = Free::new();
    let picture = scene.picture();
    scene.again(|scene| {
        scene
            .desktop
            .background_image(&picture, DirectedProfile::Bar, &scene.cancel)?;
        Ok(())
    });
    let app = scene.app.app.clone();
    scene.app = Program::start("app");
    let refused = scene.desktop.step_forward(&app, &scene.cancel);
    assert!(refused.is_err_and(|reason| reason.ends_with("No input was sent.")));
}

/// A store app ends, and another one is in the same frame.
#[test]
fn another_app_in_the_frame_is_not_the_window_of_the_task() {
    let Some(mut scene) = Scene::with("frame", true) else {
        return;
    };
    let _free = Free::new();
    let content = format!("content {}", scene.app.number());
    let mut inner = Program::start(&content);
    let (picture, bar) = (scene.picture(), DirectedProfile::Bar);
    scene.again(|scene| {
        let behind_again = |scene: &mut Scene, change: &mut dyn FnMut()| {
            scene.desktop.background_image(&picture, bar, &scene.cancel)?;
            scene.settled();
            may_change_the_front();
            scene.desktop.step_forward(&scene.app.app, &scene.cancel)?;
            change();
            scene.cover.as_mut().unwrap().ask("front");
            scene.settled();
            Result::Ok(scene.desktop.background_image(&picture, bar, &scene.cancel))
        };
        behind_again(scene, &mut || ())??;
        scene.settled();
        let other = behind_again(scene, &mut || inner = Program::start(&content))?;
        assert!(other.is_err(), "the other app was read");
        // Nor does it come forward in its place.
        scene.reset();
        scene.desktop.background_image(&picture, bar, &scene.cancel)?;
        scene.settled();
        inner = Program::start(&content);
        may_change_the_front();
        let refused = scene.desktop.step_forward(&scene.app.app, &scene.cancel);
        assert!(refused.is_err_and(|reason| reason.ends_with("is gone. No input was sent.")));
        Ok(())
    });
}
