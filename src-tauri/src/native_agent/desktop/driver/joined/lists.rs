//! What a model without pictures gets, through the real driver process: one
//! window as text, and inputs by the numbers in it. The tree is the planted one
//! of `controls.rs`.
use super::{
    super::super::{WindowList, UNREADABLE},
    controls::{text, CHANGED, PRESS, SWITCH},
    *,
};
use crate::desktop_driver::hosted;
use crate::native_agent::{
    background_drive::{HANDOFF_MULTI_EDITOR, MULTI_EDITOR_BAR},
    painted,
    planner::scripted::Scripted,
    session::Engine,
};
use std::{cell::RefCell, rc::Rc};

const BAR: DirectedProfile = DirectedProfile::BarEditor;

impl Scene {
    fn tree(&self) -> Value {
        self.action("read", json!({"view": "tree"}))
    }

    /// The text of the window, as the session asks for it.
    fn brief(&mut self) -> Result<WindowList> {
        let read = self.tree();
        match self.cover {
            Some(_) => self.desktop.covered_list(&read, BAR, &self.cancel),
            None => self.desktop.window_list(&read, None, &self.cancel),
        }
    }

    fn input(&mut self, kind: &str, more: Value) -> Result<Vec<Value>> {
        let action = self.action(kind, more);
        match self.cover {
            Some(_) => self.desktop.perform_directed(&action, BAR, &self.cancel),
            None => self.desktop.perform(&action, None, &self.cancel),
        }
    }
}

#[test]
fn a_model_without_pictures_reads_the_controls_and_uses_their_numbers() {
    for covered in [false, true] {
        let Some(mut scene) = Scene::planted(covered, 1) else {
            return;
        };
        let at = pointer();
        if let Some(cover) = &mut scene.cover {
            cover.seen();
        }
        let (text, lines) = scene.again(|scene| {
            let list = scene.brief()?;
            assert_eq!(list.row(&json!(1)), Some("button \"Open file\" [20,20,80,30]"));
            assert!(!list.empty());
            scene.settled();
            scene.input("click", json!({"element": 1}))?;
            Ok((list.text().to_owned(), scene.settled()))
        });
        assert_eq!(lines, [PRESS]);
        let app = Value::from(scene.app.app.as_str());
        let size = format!("{}x{} pixels", SIZE[0], SIZE[1]);
        assert!(
            text.starts_with(&format!("Window of {app}, {size}. The app reports these controls.")),
            "{text}"
        );
        for row in [
            "\n2 button without a name [120,20,30,30]\n",
            "\n3 checkbox \"Wrap text\" [20,70,120,24], off\n",
            "\n4 text field \"Search\" [20,110,150,24], value \"draft\"\n",
            "\n5 text field \"Password\" [20,150,150,24], password\n",
            "\n8 combo box \"Size\" [200,70,100,24], collapsed\n",
            "\n9 text \"Ready\" [20,240,80,20]\n",
        ] {
            assert!(text.contains(row), "{row} {text}");
        }
        assert!(!text.contains("hunter") && !text.contains("Partial"), "{text}");
        // The next read shows what the press did.
        let next = scene.again(|scene| {
            scene.brief()?;
            scene.input("click", json!({"element": 1}))?;
            Ok(scene.brief()?.text().to_owned())
        });
        assert!(next.contains("\n9 text \"Opened\" "), "{next}");
        // The real mouse stays out of it.
        assert_eq!(pointer(), at);
        if let Some(cover) = &mut scene.cover {
            assert_eq!(cover.seen(), [""; 0]);
        }
    }
}

#[test]
fn a_number_from_an_earlier_list_or_for_something_else_now_does_nothing() {
    for covered in [false, true] {
        let Some(mut scene) = Scene::planted(covered, 1) else {
            return;
        };
        for seed in [2, 3, 4, 6] {
            let lines = scene.again(|scene| {
                scene.app.ask("elements 1");
                scene.brief()?;
                scene.app.ask(&format!("elements {seed}"));
                scene.settled();
                match scene.input("click", json!({"element": 1})).unwrap_err() {
                    CHANGED => Ok(scene.settled()),
                    reason => Err(reason),
                }
            });
            assert_eq!(lines, [""; 0], "{seed}");
        }
        scene.app.ask("elements 1");
        let lines = scene.again(|scene| {
            scene.brief()?;
            scene.input("click", json!({"element": 3}))?;
            let lines = scene.settled();
            // One read, one input.
            assert!(scene.input("click", json!({"element": 3})).is_err());
            assert!(scene.input("click", json!({"element": 99})).is_err());
            assert_eq!(scene.settled(), [""; 0]);
            Ok(lines)
        });
        assert_eq!(lines, [SWITCH]);
    }
}

#[test]
fn a_covered_list_belongs_to_one_window_and_takes_no_coordinates() {
    let Some(mut scene) = Scene::planted(true, 1) else {
        return;
    };
    for bad in [
        json!({"x": 40, "y": 30}),
        json!({"element": 1, "x": 40, "y": 30}),
        json!({}),
    ] {
        scene.again(|scene| {
            scene.brief()?;
            scene.settled();
            assert!(scene.input("click", bad.clone()).is_err());
            assert_eq!(scene.settled(), [""; 0]);
            Ok(())
        });
    }
    // The first read chose the window for the whole task.
    let title = scene.app.title.clone();
    let reason = scene.again(|scene| {
        scene.brief()?;
        scene.app.ask("title another document");
        let reason = scene.brief().err();
        scene.app.ask(&format!("title {title}"));
        reason.ok_or("another window was read")
    });
    assert!(!reason.is_empty());
    // Nothing but this kind of read gives a list.
    for view in ["image", "both"] {
        let read = scene.action("read", json!({"view": view}));
        assert!(scene.desktop.covered_list(&read, BAR, &scene.cancel).is_err());
    }
    let tree = scene.tree();
    assert!(scene.desktop.covered_list(&tree, PROFILE, &scene.cancel).is_err());
}

/// The number of the first checkbox in a list, and whether it is on.
fn switch(list: &str) -> Option<(u32, bool)> {
    list.lines().find_map(|row| {
        let (number, rest) = row.split_once(" checkbox ")?;
        Some((number.parse().ok()?, rest.contains("], on")))
    })
}

/// On a hosted runner this is a program of Windows with its real controls, and
/// nothing is planted in it.
#[test]
fn a_checkbox_of_a_covered_program_is_switched_by_its_number() {
    let Some(mut scene) = Scene::planted(true, 1) else {
        return;
    };
    let _program = if wine() {
        None
    } else {
        let Some((name, program)) = hosted::start(&["charmap"]) else {
            return;
        };
        scene.app.app = name.into();
        Some(program)
    };
    let look = |scene: &mut Scene| switch(scene.brief()?.text()).ok_or("There is no checkbox yet.");
    scene.again(|scene| {
        let (number, before) = look(scene)?;
        let said = scene.input("click", json!({"element": number}));
        // A window that gets another size from it ends this driver.
        if said.is_err() {
            scene.reset();
        }
        let (_, after) = look(scene)?;
        (before != after).then_some(()).ok_or("It was not switched.")
    });
}

/// No test may put text into a window, so only the refusal is seen here.
#[test]
fn a_numbered_field_without_the_focus_takes_no_text() {
    let Some(mut scene) = Scene::planted(true, 1) else {
        return;
    };
    for element in [4, 5, 9, 99] {
        scene.again(|scene| {
            scene.brief()?;
            scene.settled();
            assert!(scene.input("type", json!({"element": element, "text": "a"})).is_err());
            assert_eq!(scene.settled(), [""; 0], "{element}");
            Ok(())
        });
    }
}

#[test]
fn a_window_that_reports_nothing_and_shows_no_text_is_said_to_be_unreadable() {
    let Some(mut covered) = Scene::planted(true, 6) else {
        return;
    };
    // Wine recognizes no text either.
    covered.again(|scene| match scene.brief() {
        Err(UNREADABLE) => Ok(()),
        Err(reason) => Err(reason),
        Ok(list) => panic!("{}", list.text()),
    });
}

/// A browser gives its own buttons at once and an empty page. The text in the
/// picture has the page, and nobody has to ask a second time.
#[test]
fn a_page_that_is_not_ready_is_read_from_its_picture() {
    for covered in [false, true] {
        let Some(mut scene) = Scene::planted(covered, 8) else {
            return;
        };
        scene.app.ask(&format!("picture {}", painted::FORM));
        let [brief, tree, both] = scene.again(|scene| {
            let brief = scene.brief()?.text().to_owned();
            // Drive is another worker with a driver of its own.
            scene.reset();
            let tree = text(&scene.perform(&scene.tree())?);
            let both = text(&scene.perform(&scene.action("read", json!({"view": "both"})))?);
            Ok([brief, tree, both])
        });
        assert!(brief.contains(" line \"Send message\" [20,100,120,20]"), "{brief}");
        assert!(tree.contains("\nSource: text recognized in the window's picture (OCR)."), "{tree}");
        assert!(tree.contains("Send message") && !tree.contains("Open file"), "{tree}");
        // Whoever sees the picture too keeps the buttons.
        assert!(both.contains("button Open file") && both.contains("Tree: partial"), "{both}");
    }
}

/// The person's questions, a model's written answers, and everything between
/// them as it ships.
#[test]
fn a_whole_background_task_runs_from_the_list_alone() {
    for flag in [MULTI_EDITOR_BAR, HANDOFF_MULTI_EDITOR] {
        let Some(mut scene) = Scene::planted(true, 1) else {
            return;
        };
        let app = scene.app.app.clone();
        let step = |kind: &str, more: Value| {
            let mut action = json!({"version": 1, "kind": kind, "app": app});
            action
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            json!({"action": action})
        };
        let (asked, sent, lines) = scene.again(|scene| {
            let config = crate::backend::Invocation {
                program: Default::default(),
                cwd: "not used".into(),
                args: vec!["--native-agent".into(), flag.into()],
                env: crate::model_ref::ModelRef::parse("ollama/llama3.2")
                    .unwrap()
                    .env()
                    .into(),
            };
            let events = Rc::new(RefCell::new(Vec::<Value>::new()));
            let log = events.clone();
            let mut engine = Engine::new(config, move |line| {
                // Only a question names a control.
                let event: Value = serde_json::from_str(&line).unwrap();
                let named = ["Open file", "Wrap text", "Search"]
                    .iter()
                    .any(|name| line.contains(name));
                assert!(event["type"] == "confirm" || !named, "{line}");
                log.borrow_mut().push(event);
            });
            engine.lists = true;
            engine.background_handoff = flag == HANDOFF_MULTI_EDITOR;
            if !engine.background_handoff {
                engine.local_bar = Some(Arc::new(|_| false));
            }
            engine.scripted = Some(Scripted {
                answers: vec![
                    step("read", json!({})),
                    step("click", json!({"element": 1})),
                    json!({"done": "Opened"}),
                ]
                .into(),
                sent: Vec::new(),
            });
            scene.settled();
            let mut tell = |mut command: Value| {
                command["dir"] = json!("command");
                command["task"] = json!("t");
                engine.accept(command, &Arc::default());
                events.take()
            };
            let mut trace = tell(json!({"type": "start", "mode": "act", "text": "Open the file",
                "ui": ["confirm_picture"]}));
            let mut asked = Vec::new();
            loop {
                let last = trace.pop().unwrap();
                match last["type"].as_str() {
                    Some("confirm") => {
                        asked.push(last["question"].as_str().unwrap().to_owned());
                        trace = tell(json!({"type": "answer", "id": last["id"], "allow": true}));
                    }
                    Some("done") => break,
                    _ => {
                        // Another test of this display got in between.
                        eprintln!("{last}");
                        return Err("the task ended early");
                    }
                }
            }
            Ok((asked, engine.scripted.take().unwrap().sent, scene.settled()))
        });
        assert_eq!(lines, [PRESS]);
        // The model, a read, the click and its check.
        assert_eq!(asked.len(), 4, "{asked:?}");
        assert!(asked[2].contains("button \"Open file\""), "{}", asked[2]);
        assert_eq!(sent.len(), 3);
        assert!(sent.iter().all(|sent| !sent.picture && !sent.wire.contains("hunter")));
        assert!(sent[1].wire.contains("Wrap text") && !sent[0].wire.contains("Wrap text"));
        // What the click did is in the next list.
        assert!(sent[2].wire.contains("Opened") && !sent[1].wire.contains("Opened"));
    }
}
