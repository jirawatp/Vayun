//! Lists of controls and inputs by number, through the real driver process.
//! Wine has no UI Automation, so the driver of a test gives a window the tree
//! of `desktop_driver/elements/planted.rs`, and tells the window what was done
//! to a control: its number and the place of the action in `Action::ALL`.
use super::*;
use crate::native_agent::desktop::UNANSWERED;

pub(super) const CHANGED: &str = "The control or its window changed since the read. Read again. No input was sent.";
const UNABLE: &str = "The app does not accept this input for this control now. Read again. No input was sent.";
pub(super) const PRESS: &str = "element 1 0";
pub(super) const SWITCH: &str = "element 3 1";
const FOCUS: &str = "element 4 6";

pub(super) fn text(content: &[Value]) -> String {
    assert_eq!(content[0]["type"], "text");
    content[0]["text"].as_str().unwrap().to_owned()
}

impl Scene {
    pub(super) fn planted(covered: bool, seed: u32) -> Option<Self> {
        let mut scene = Self::open(covered)?;
        scene.app.ask(&format!("elements {seed}"));
        Some(scene)
    }

    fn list(&self) -> Value {
        self.action("read", json!({"view": "tree", "full": true}))
    }

    /// Reads the controls, then does this to one of them. Gives the list, the
    /// answer and what the window got.
    fn number(&mut self, kind: &str, element: u32, more: Value) -> (String, String, Vec<String>) {
        let mut action = self.action(kind, more);
        action["element"] = json!(element);
        self.again(|scene| {
            let shown = text(&scene.perform(&scene.list())?);
            scene.settled();
            let answer = text(&scene.perform(&action)?);
            Ok((shown, answer, scene.settled()))
        })
    }

    /// The same with a change of the window between the two.
    fn late(&mut self, action: &Value, change: &str) -> (&'static str, Vec<String>) {
        self.again(|scene| {
            scene.app.ask("elements 1");
            scene.perform(&scene.list())?;
            scene.app.ask(change);
            scene.settled();
            let driver = scene.driver();
            let reason = scene.perform(action).expect_err(change);
            let lines = scene.settled();
            // A refusal that another test caused is tried again.
            if ![CHANGED, UNABLE].contains(&reason) {
                return Err(reason);
            }
            assert_eq!(scene.driver(), driver, "an ordinary refusal must not end the driver");
            Ok((reason, lines))
        })
    }
}

#[test]
fn the_controls_of_the_window_in_front_are_read_and_used_by_number() {
    let Some(mut scene) = Scene::planted(false, 1) else {
        return;
    };
    let (shown, _, lines) = scene.number("click", 1, json!({}));
    assert_eq!(lines, [PRESS]);
    let app = Value::from(scene.app.app.as_str());
    let head = format!("App: {app}\nSource: the controls that the app reports to Windows (UI Automation).");
    assert!(shown.contains(&head), "{shown}");
    for row in [
        "\n\t1 button Open file\n",
        "\n\t2 button (no name, at 135,35)\n",
        "\n\t3 [ ] checkbox Wrap text\n",
        "\n\t4 text field Search\n\t\tValue: \"draft\"\n",
        "\n\t5 text field Password, Protected: true\n",
        "\n\t8 combo box (collapsed) Size\n",
        "\n\t9 text Ready\n",
    ] {
        assert!(shown.contains(row), "{row} {shown}");
    }
    assert!(shown.contains("\nTree: full\n") && !shown.contains("hunter"));
    // The next read shows what the press did.
    let again = scene.again(|scene| {
        scene.perform(&scene.list())?;
        scene.perform(&scene.action("click", json!({"element": 1})))?;
        Ok(text(&scene.perform(&scene.list())?))
    });
    assert!(again.contains("\n\t9 text Opened\n"), "{again}");

    let at = pointer();
    let (_, answer, lines) = scene.number("click", 3, json!({}));
    assert_eq!(lines, [SWITCH]);
    assert!(answer.contains("now has the requested state"), "{answer}");
    assert_eq!(pointer(), at);
    // Nobody can name what this one does, so it gets a real click.
    let (_, _, lines) = scene.number("click", 2, json!({}));
    assert_eq!(lines, ["0x201 0x1 135,35 10", "0x202 0x0 135,35 00"]);
    let (_, _, lines) = scene.number("right_click", 1, json!({}));
    assert_eq!(lines, ["0x204 0x2 60,35 01", "0x205 0x0 60,35 00"]);
    let (_, _, lines) = scene.number("scroll", 11, json!({"direction": "down", "pages": 1}));
    assert!(
        !lines.is_empty() && lines.iter().all(|line| line.starts_with("0x20a ")),
        "{lines:?}"
    );
}

#[test]
fn text_goes_into_the_numbered_field_after_it_got_the_focus() {
    let Some(mut scene) = Scene::planted(false, 1) else {
        return;
    };
    let (_, _, lines) = scene.number("type", 4, json!({"text": "ab"}));
    assert_eq!(lines[0], FOCUS);
    assert_eq!(count(&lines, "element "), 1);
    let typed: Vec<_> = lines.iter().filter(|line| line.starts_with("0x102 ")).collect();
    assert_eq!(typed, ["0x102 0x61", "0x102 0x62"]);
    // The next one finds the focus there and leaves it alone.
    let lines = scene.again(|scene| {
        scene.perform(&scene.list())?;
        scene.perform(&scene.action("type", json!({"element": 4, "text": "a"})))?;
        scene.settled();
        let shown = text(&scene.perform(&scene.list())?);
        assert!(shown.contains("\nKeyboard focus: control 4.\n"), "{shown}");
        scene.perform(&scene.action("key", json!({"element": 4, "text": "ArrowLeft"})))?;
        Ok(scene.settled())
    });
    assert_eq!(lines, ["0x100 0x25", "0x101 0x25"]);

    // No text into a field that hides it, and no key into plain text.
    for (kind, element) in [("type", 5), ("key", 9)] {
        let input = scene.action(kind, json!({"element": element, "text": "a"}));
        scene.again(|scene| {
            scene.perform(&scene.list())?;
            scene.settled();
            let reason = scene.perform(&input).unwrap_err();
            assert_eq!(scene.settled(), [""; 0]);
            match reason.contains("password") || reason.contains("does not take the keyboard") {
                true => Ok(()),
                false => Err(reason),
            }
        });
    }
}

#[test]
fn a_control_that_is_not_the_one_that_was_read_gets_nothing() {
    for covered in [false, true] {
        let Some(mut scene) = Scene::planted(covered, 1) else {
            return;
        };
        // Moved by one pixel, another name, there twice, disabled, gone.
        for seed in 2..=6 {
            for kind in ["click", "right_click"] {
                let input = scene.action(kind, json!({"element": 1}));
                let (reason, lines) = scene.late(&input, &format!("elements {seed}"));
                assert_eq!(lines, [""; 0], "{kind} {seed}");
                assert_eq!(reason, if seed == 5 { UNABLE } else { CHANGED }, "{kind} {seed}");
            }
        }
    }
    let Some(mut scene) = Scene::planted(false, 1) else {
        return;
    };
    let input = scene.action("type", json!({"element": 4, "text": "a"}));
    assert_eq!(scene.late(&input, "elements 6").1, [""; 0]);
}

#[test]
fn an_app_that_gives_no_answer_ends_the_driver_only_behind_other_windows() {
    for covered in [false, true] {
        let Some(mut scene) = Scene::planted(covered, 7) else {
            return;
        };
        let click = scene.action("click", json!({"element": 1}));
        let list = scene.list();
        let expected = if covered { UNKNOWN } else { UNANSWERED };
        scene.again(|scene| {
            scene.perform(&list)?;
            scene.settled();
            let driver = scene.driver();
            let reason = scene.perform(&click).unwrap_err();
            if reason != expected {
                return Err(reason);
            }
            assert!(input_monitor::may_have_sent());
            // The same press needs a new read, whatever happened to the first.
            assert!(scene.perform(&click).is_err());
            if covered {
                assert!(ended(driver));
                return Ok(());
            }
            assert_eq!(scene.driver(), driver);
            scene.perform(&list).map(drop)
        });
    }
}

#[test]
fn a_number_counts_only_for_the_last_read_and_only_once() {
    let Some(mut scene) = Scene::planted(false, 1) else {
        return;
    };
    let click = scene.action("click", json!({"element": 1}));
    let lines = scene.again(|scene| {
        scene.perform(&scene.list())?;
        scene.perform(&click)?;
        let lines = scene.settled();
        assert!(scene.perform(&click).is_err());
        scene.perform(&scene.picture())?;
        assert!(scene.perform(&click).is_err());
        assert_eq!(scene.settled(), [""; 0]);
        Ok(lines)
    });
    assert_eq!(lines, [PRESS]);
}

#[test]
fn a_covered_window_gets_an_action_without_the_pointer_or_the_focus() {
    let Some(mut scene) = Scene::planted(true, 1) else {
        return;
    };
    let at = pointer();
    scene.cover.as_mut().unwrap().seen();
    let (shown, _, lines) = scene.number("click", 1, json!({}));
    assert_eq!(lines, [PRESS]);
    assert!(shown.contains("\n\t1 button Open file\n") && !shown.contains("hunter"));
    let (_, answer, lines) = scene.number("click", 3, json!({}));
    assert_eq!(lines, [SWITCH]);
    assert!(answer.contains("now has the requested state"), "{answer}");
    let (_, _, lines) = scene.number("click", 2, json!({}));
    assert_eq!(lines, ["0x201 0x1 135,35 10", "0x202 0x0 135,35 00"]);
    // This window has no text box of its own that keeps the focus.
    let field = scene.action("type", json!({"element": 4, "text": "a"}));
    scene.again(|scene| {
        let editor = DirectedProfile::McpEditor;
        scene.desktop.perform_directed(&scene.list(), editor, &scene.cancel)?;
        scene.settled();
        assert!(scene.desktop.perform_directed(&field, editor, &scene.cancel).is_err());
        assert_eq!(scene.settled(), [""; 0]);
        Ok(())
    });
    // The read-only kind lists too. It has a driver of its own.
    let list = scene.list();
    let shown = scene.again(|scene| scene.desktop.read_background(&list, &scene.cancel));
    assert_eq!(shown.len(), 1);
    assert!(
        text(&shown).contains("\n\t3 [ ] checkbox Wrap text\n"),
        "{}",
        text(&shown)
    );

    assert_eq!(scene.cover.as_mut().unwrap().seen(), [""; 0]);
    assert_eq!(pointer(), at);
}

#[test]
fn a_window_that_names_nothing_is_read_as_a_picture() {
    for covered in [false, true] {
        // Without a planted tree this asks the real UI Automation, which Wine
        // refuses. The empty window has nothing but itself.
        for seed in [0, 6] {
            let Some(mut scene) = Scene::planted(covered, seed) else {
                return;
            };
            let (tree, both) = (scene.list(), scene.action("read", json!({"view": "both"})));
            // Wine has no text recognition either, and its answer says so.
            let reason = scene.again(|scene| match scene.perform(&tree) {
                Err(reason) if reason.contains("OCR") || reason.contains("text") => Ok(reason),
                Err(reason) => Err(reason),
                Ok(shown) => panic!("{}", text(&shown)),
            });
            if !covered {
                let shown = scene.again(|scene| scene.perform(&both));
                assert_eq!(shown[1]["type"], "image");
                assert!(text(&shown).contains(reason), "{}", text(&shown));
                assert!(!text(&shown).contains("Tree: "));
            }
        }
    }
}

/// A model that gets the picture: the same read brings the numbers, and the picture is still what a point is for.
#[test]
fn a_picture_brings_the_controls_and_both_kinds_of_click_work() {
    const BAR: DirectedProfile = DirectedProfile::BarEditor;
    for covered in [false, true] {
        let Some(mut scene) = Scene::planted(covered, 1) else {
            return;
        };
        let read = scene.action("read", json!({"view": "image"}));
        let look = |scene: &mut Scene, numbered: bool| {
            scene.desktop.number_controls(numbered);
            match covered {
                true => scene.desktop.background_image(&read, BAR, &scene.cancel),
                false => scene.desktop.local_image(&read, &scene.cancel),
            }
        };
        let press = |scene: &mut Scene, input: Value| {
            scene.settled();
            let action = scene.action("click", input);
            match covered {
                true => scene.desktop.perform_directed(&action, BAR, &scene.cancel),
                false => scene.desktop.perform(&action, None, &scene.cancel),
            }
            .map(|_| scene.settled())
        };
        let at = pointer();
        let lines = scene.again(|scene| {
            let (caption, _) = look(scene, true)?;
            assert!(!caption.contains("Open file"), "{caption}");
            let list = scene.desktop.numbered_controls().ok_or("no list")?;
            assert_eq!(list.row(&json!(1)), Some("button \"Open file\" [20,20,80,30]"));
            assert_eq!(list.size().map(|side| side as i32), SIZE);
            assert!(!list.text().contains("hunter"), "{}", list.text());
            press(scene, json!({"element": 1}))
        });
        assert_eq!(lines, [PRESS], "{covered}");
        assert_eq!(pointer(), at);
        let lines = scene.again(|scene| {
            look(scene, true)?;
            press(scene, json!({"x": 60, "y": 35}))
        });
        assert_eq!(count(&lines, "0x201 "), 1, "{covered} {lines:?}");
        // Without them a number means nothing, also one of the read before.
        scene.again(|scene| {
            look(scene, false)?;
            assert!(scene.desktop.numbered_controls().is_none());
            assert!(press(scene, json!({"element": 1})).is_err());
            assert_eq!(scene.settled(), [""; 0]);
            Ok(())
        });
        // It is still the same control when the input is sent.
        let lines = scene.again(|scene| {
            scene.app.ask("elements 1");
            look(scene, true)?;
            scene.app.ask("elements 3");
            match press(scene, json!({"element": 1})) {
                Err(CHANGED) => Ok(scene.settled()),
                Err(reason) => Err(reason),
                Ok(lines) => panic!("{lines:?}"),
            }
        });
        assert_eq!(lines, [""; 0]);
    }
}

/// `VAYUN_TASK_POLICY` names accessibility text. Text from the picture is something else.
#[cfg(feature = "native-runtime")]
#[test]
fn a_task_policy_gets_the_controls_that_the_app_reports_or_nothing() {
    let Some(mut scene) = Scene::planted(false, 1) else {
        return;
    };
    let app = scene.app.app.clone();
    let read = json!({"version":1,"kind":"read","app":app,"view":"tree"});
    let mut look = |door| {
        scene.again(|scene| {
            let mut fresh = Desktop::with_door(Path::new("not used"), door);
            fresh.controls_only(&app, &read, &scene.cancel)
        })
    };
    let list = look(Door::Open).expect("the controls of the window");
    assert!(list.text().contains("1 button \"Open file\""), "{}", list.text());
    assert!(!list.text().contains("hunter"));
    assert!(look(Door::Closed).is_none());
}
