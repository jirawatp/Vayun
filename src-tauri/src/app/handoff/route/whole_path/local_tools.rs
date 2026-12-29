//! The local tools over the same path: a search, clicks on one control and
//! clicks in an area, as the model of a task proposes them and as the person
//! types them. A function stands in for the local model
//! (`native_agent/locator/eye.rs`). In Wine the stream of an area is painted.
//! The pictures, the matching, the overlay stepping aside and the clicks are
//! the real ones.
use super::*;
use crate::desktop_driver::testbed::{place_of, BLOCK, GAME, LIT};
use vayun_vision::locator::Located;

/// The part of the game where its block can show.
const REGION: [i32; 4] = [70, 66, 350, 290];
const CELL: &str = "the lit cell";

/// The word of the form is where it is painted. The block of the game is
/// wherever its colour is, and otherwise nothing stands out.
pub(super) fn eye(pixels: &[u8], size: [u32; 2], what: &str, view: [u32; 4]) -> Option<Located> {
    let [x, y] = if what == CELL {
        let first = pixels.as_chunks().0.iter().position(|pixel| *pixel == LIT);
        let Some(first) = first else {
            return Some(Located {
                x: 0.0,
                y: 0.0,
                confidence: 0.02,
            });
        };
        [first as u32 % size[0], first as u32 / size[0]].map(|side| side + BLOCK / 2)
    } else {
        assert_eq!(what, "Open");
        OPEN.map(|side| side as u32)
    };
    Some(Located {
        x: f64::from(x) - f64::from(view[0]),
        y: f64::from(y) - f64::from(view[1]),
        confidence: 0.9,
    })
}

fn open(pixels_only: bool) -> Option<World> {
    let world = World::open(SEES, pixels_only)?;
    EYE.set(Some(eye));
    Some(world)
}

impl World {
    /// Where the window was pressed since the last look, once each press had
    /// time to arrive.
    fn presses(&mut self) -> Vec<[i32; 2]> {
        sleep(Duration::from_millis(100));
        let place = |line: String| {
            // A quick second press on the same place comes as a double click.
            let press = line
                .strip_prefix("0x201 0x1 ")
                .or_else(|| line.strip_prefix("0x203 0x1 "))?;
            let (x, y) = press.split(' ').next()?.split_once(',')?;
            Some([x.parse().ok()?, y.parse().ok()?])
        };
        self.app.seen().into_iter().filter_map(place).collect()
    }

    /// Another window can end a run early, and then the task starts again.
    fn pressed(&mut self, expected: &[[i32; 2]], told: &str) -> Steps<()> {
        match self.presses() {
            presses if presses == expected => Ok(()),
            presses => Err(format!("{presses:?}: {told}")),
        }
    }

    /// The bar stepped aside once for each area run, and is back.
    fn stepped_aside(&self, runs: usize) {
        assert_eq!(self.bar.aside, (runs, false));
        assert!(!self.hands.is_busy());
    }
}

/// The middle of the block in its first places.
fn blocks<const N: usize>() -> [[i32; 2]; N] {
    std::array::from_fn(|turn| place_of(turn as u32).map(|side| (side + BLOCK / 2) as i32))
}

#[test]
fn a_search_that_the_model_proposes_makes_no_accessibility_call() {
    let Some(mut world) = open(true) else { return };
    let answers = [
        world.act("read", json!({})),
        json!({"locate":{"app":world.app.app,"description":"Open"}}),
        json!({"done":"It is there."}),
    ];
    let sent = world.again(|world| {
        let server = world.model(&answers);
        let asked = world.task(
            false,
            &[
                ("plan", FORM),
                ("Capture", FORM),
                ("GUI-Actor", FORM),
                ("Capture the foreground window", FORM),
                ("Send this answer", FORM),
                ("Capture", FORM),
            ],
        )?;
        assert!(
            asked[4].contains("(50, 70)") && asked[4].contains("“Open”"),
            "{}",
            asked[4]
        );
        assert_eq!(world.presses(), [[0; 2]; 0], "a search sends no input");
        Ok(server.join().unwrap())
    });
    assert!(sent[2].body.to_string().contains("(50, 70)"));
    world.nobody_asked();
}

#[test]
fn clicks_that_the_model_proposes_make_no_accessibility_call() {
    let Some(mut world) = open(true) else { return };
    let runs = [
        (json!({"target":"Open"}), FORM, "3 left clicks", [OPEN; 3], 0),
        (json!({"target":CELL,"region":REGION}), GAME, "#2f6bff", blocks(), 1),
    ];
    for (mut watch, picture, limits, places, aside) in runs {
        watch["app"] = json!(world.app.app);
        watch["max_clicks"] = json!(3);
        watch["max_seconds"] = json!(20);
        let answers = [
            world.act("read", json!({})),
            json!({ "watch_and_click": watch }),
            json!({"done":"Clicked."}),
        ];
        world.again(|world| {
            world.streams();
            let server = world.model(&answers);
            world.task(
                false,
                &[
                    ("plan", picture),
                    ("Capture", picture),
                    ("GUI-Actor", picture),
                    ("mouse-enabled", picture),
                    (limits, picture),
                    ("Capture", FORM),
                ],
            )?;
            let told = server.join().unwrap()[2].body.to_string();
            world.pressed(&places, &told)?;
            assert!(told.contains("3 times") && told.contains("the click limit"), "{told}");
            world.stepped_aside(aside);
            assert_eq!(world.streams(), aside, "the stream belongs to an area alone");
            Ok(())
        });
        world.nobody_asked();
    }
}

/// None of the local tools asks an app for its controls without the setting either.
#[test]
fn what_the_person_types_makes_no_accessibility_call_with_or_without_the_setting() {
    for pixels_only in [true, false] {
        let Some(mut world) = open(pixels_only) else { return };
        let app = world.app.app.clone();
        let watch = |mut fields: Value| {
            fields["app"] = json!(app);
            fields["max_clicks"] = json!(3);
            fields["max_seconds"] = json!(20);
            format!("/watch_and_click {fields}")
        };
        let click: &[_] = &[
            ("one possible left click", FORM),
            ("mouse-enabled", FORM),
            ("verify the image", FORM),
            ("one left click", FORM),
        ];
        let requests = [
            (
                format!("/locate {app} | Open"),
                &[("search one image", FORM), ("Capture one", FORM)][..],
                &[][..],
                "(50, 70)",
            ),
            (format!("/locate-click {app} | Open"), click, &[OPEN], "One left click"),
            (
                watch(json!({"target":"Open"})),
                &[("GUI-Actor", FORM), ("mouse-enabled", FORM), ("3 left clicks", FORM)],
                &[OPEN; 3],
                "3 left clicks",
            ),
            (
                watch(json!({"target":CELL,"region":REGION})),
                &[("GUI-Actor", GAME), ("mouse-enabled", GAME), ("#2f6bff", GAME)],
                &blocks::<3>(),
                "3 times",
            ),
        ];
        for (text, questions, places, summary) in requests {
            world.again(|world| {
                (world.agent, world.lines) = agent(&world.saved);
                world.page(&start(&text));
                let (_, done) = world.finished(questions)?;
                let told = done["summary"].as_str().unwrap();
                world.pressed(places, told)?;
                assert!(told.contains(summary), "{told}");
                Ok(())
            });
            world.nobody_asked();
        }
        world.stepped_aside(1);
    }
}
