//! One whole display and a click on it, through the real driver.
use super::*;
use crate::native_agent::desktop::WHOLE;

type Change = (&'static str, fn(&mut Scene, &Value), &'static str);

const STALE: &str = "The observed foreground window is no longer valid. Read it again.";

fn read() -> Value {
    json!({"version": 1, "kind": "read", "app": WHOLE, "view": "image"})
}

/// The size of the picture that the model gets.
fn decoded(image: WindowImage) -> [u32; 2] {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let png = STANDARD.decode(image.into_png(WHOLE).unwrap()).unwrap();
    crate::native_agent::locator::decode(&png).unwrap().1
}

/// A click at this place of the window, in pixels of the picture.
pub(super) fn click(scene: &mut Scene, at: [i32; 2]) -> Result<Value> {
    let about = scene.desktop.ask_screen()?;
    assert!(about.starts_with("the whole ") && about.contains(" pixels)"), "{about}");
    let (caption, image) = scene.desktop.local_image(&read(), &scene.cancel)?;
    assert!(
        caption.ends_with(&format!("Everything visible on {about}.")),
        "{caption}"
    );
    let [width, height] = decoded(image).map(|side| side as i32);
    let [_, _, w, h] = scene.desktop.screen.shown().unwrap();
    let scaled = |at: i32, extent: i32, size: i32| (at * size + extent - 1) / extent;
    let [x, y] = [scaled(AT[0] + at[0], w, width), scaled(AT[1] + at[1], h, height)];
    Ok(json!({"version": 1, "kind": "click", "app": WHOLE, "x": x, "y": y}))
}

#[test]
fn a_click_on_the_whole_screen_reaches_the_window_that_its_question_named() {
    // The cover is in front. The window behind it is clicked where it shows.
    let Some(mut scene) = Scene::open(true) else { return };
    let (at, lines) = scene.again(|scene| {
        let click = click(scene, [300, 200])?;
        let (name, at) = scene.desktop.under(&click)?;
        assert_eq!(name, scene.app.app);
        scene.settled();
        scene.desktop.perform(&click, None, &scene.cancel)?;
        Ok((at.unwrap(), scene.settled()))
    });
    let [x, y] = [at[0] - AT[0], at[1] - AT[1]];
    assert!((300..303).contains(&x) && (200..203).contains(&y), "{at:?}");
    let button = |line: &&String| line.starts_with(DOWN) || line.starts_with(UP);
    let pressed: Vec<_> = lines.iter().filter(button).cloned().collect();
    assert_eq!(
        pressed,
        [format!("0x201 0x1 {x},{y} 10"), format!("0x202 0x0 {x},{y} 00")]
    );
}

/// The person begins to speak after the yes: while the click waits for their hand to rest, or only while the screen is
/// compared once more.
#[test]
fn a_word_said_before_the_click_on_the_screen_keeps_it_back() {
    let Some(mut scene) = Scene::open(false) else { return };
    for heard in [1, 2] {
        let reason = scene.again(|scene| {
            let click = click(scene, [60, 50])?;
            scene.desktop.under(&click)?;
            scene.settled();
            input_monitor::begin_step();
            let asked = std::cell::Cell::new(0);
            let _ears = input_monitor::listen(move || asked.replace(asked.get() + 1) >= heard);
            let result = scene.desktop.perform(&click, None, &scene.cancel);
            assert_eq!(count(&scene.settled(), DOWN), 0);
            match result {
                Err(input_monitor::SPOKEN) => Ok(input_monitor::SPOKEN),
                Err(reason) => Err(reason),
                Ok(_) => panic!("clicked while the person spoke"),
            }
        });
        assert_eq!(reason, input_monitor::SPOKEN, "{heard}");
    }
}

#[test]
fn whatever_is_not_as_in_the_question_gets_no_click() {
    let Some(mut scene) = Scene::open(false) else { return };
    let changes: [Change; 4] = [
        (
            "other pixels",
            |scene, _| drop(scene.app.ask("picture 9")),
            "The screen changed around this point",
        ),
        ("no question", |scene, _| scene.desktop.screen.forget(), STALE),
        (
            "another click",
            |scene, click| {
                let mut other = click.clone();
                other["kind"] = json!("right_click");
                scene.desktop.under(&other).unwrap();
            },
            STALE,
        ),
        (
            "another window",
            |scene, _| {
                scene.cover = Some(Program::start("cover"));
                scene.cover.as_mut().unwrap().ask("front");
            },
            "Another window is at this point now.",
        ),
    ];
    for (what, change, expected) in changes {
        // On the place of the cover, which is not there yet.
        let reason = scene.again(|scene| {
            scene.app.ask("picture 7");
            let click = click(scene, [60, 50])?;
            scene.desktop.under(&click)?;
            scene.settled();
            change(scene, &click);
            let result = scene.desktop.perform(&click, None, &scene.cancel);
            let lines = scene.settled();
            assert_eq!(count(&lines, DOWN), 0, "{what}: {lines:?}");
            match result {
                Err(reason) if reason.starts_with(expected) => Ok(reason.to_owned()),
                Err(reason) => Err(reason),
                Ok(_) => panic!("{what} was clicked"),
            }
        });
        assert!(reason.starts_with(expected), "{what}");
        scene.cover = None;
    }
}
