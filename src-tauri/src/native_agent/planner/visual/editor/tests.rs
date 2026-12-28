//! Synthetic proposals only. No windows, input, provider or network.
use super::*;
use serde_json::json;

const GOAL: &str = "In Notes type sample then press Home and type ทดสอบ.";

fn action(kind: &str, text: &str) -> Value {
    json!({"version":1, "app":"Notes", "kind":kind, "text":text})
}

fn read(app: &str) -> Value {
    json!({"version":1, "app":app, "kind":"read", "view":"image"})
}

fn seen(app: &str) -> VecDeque<Value> {
    VecDeque::from([json!({"action":read(app), "feedback":"Approved image."})])
}

#[test]
fn edits_are_bound_to_a_verified_window_and_literal_task_text() {
    let mut editor = Editor::Multiple(Box::default());
    let image = Some([4, 3]);
    let first = action("type", "sample");
    let next = action("key", "Home");
    let history = seen("Notes");
    assert!(!editor.reserve(&first, &history, None, 10, GOAL));
    assert!(!editor.reserve(&first, &history, image, 2, GOAL));
    assert!(!editor.reserve(&first, &seen("Other"), image, 10, GOAL));
    for bad in [
        action("type", "copied from field"),
        action("key", "ArrowLeft"),
        action("key", "Ctrl+V"),
        action("type", " "),
    ] {
        assert!(!editor.reserve(&bad, &history, image, 10, GOAL));
    }
    assert!(editor.reserve(&first, &history, image, 10, GOAL));
    assert!(!editor.reserve(&next, &history, image, 9, GOAL));
    assert!(!editor.verify(&next));
    let mut switched = first.clone();
    switched["app"] = json!("Other");
    assert!(!editor.verify(&switched));
    assert!(editor.verify(&first));
    assert!(!editor.verify(&first));
    switched["text"] = json!("ทดสอบ");
    assert!(!editor.reserve(&switched, &seen("Other"), image, 8, GOAL));
    assert!(editor.reserve(&next, &seen("Notes"), image, 8, GOAL));
    assert!(editor.verify(&next));
    // No earlier edit in the bounded history. Its task reservation survives.
    assert!(!editor.reserve(&first, &seen("Notes"), image, 6, GOAL));
    let last = action("type", "ทดสอบ");
    assert!(editor.reserve(&last, &seen("Notes"), image, 6, GOAL));
    assert!(editor.verify(&last));
    assert!(!editor.reserve(&action("key", "End"), &seen("Notes"), image, 4, GOAL));
    assert_eq!(editor.rules(), GESTURE_RULES);
}

#[test]
fn only_the_last_edit_that_never_began_gives_its_slot_back() {
    let (first, next) = (action("type", "sample"), action("key", "Home"));
    let reserve = |editor: &mut Editor, edit| editor.reserve(edit, &seen("Notes"), Some([4, 3]), 10, GOAL);
    for mut editor in [Editor::Available, Editor::Multiple(Box::default())] {
        let limit = editor.left();
        assert!(reserve(&mut editor, &first));
        assert_eq!(editor.left(), 0);
        editor.never_began(&first);
        assert_eq!(editor.left(), limit);
        assert!(reserve(&mut editor, &first), "the same edit may be proposed again");
    }
    let mut editor = Editor::Multiple(Box::default());
    assert!(reserve(&mut editor, &first) && editor.verify(&first));
    // It ran. A late word about it changes nothing.
    editor.never_began(&first);
    assert_eq!(editor.left(), LIMIT - 1);
    assert!(reserve(&mut editor, &next));
    editor.never_began(&first);
    assert_eq!(editor.left(), 0, "another edit is under way");
    let mut off = Editor::Off;
    off.never_began(&first);
    assert!(off == Editor::Off);
}

#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn both_profiles_require_an_independent_read_per_edit_and_stop_on_interruption() {
    use crate::native_agent::planner::{Planner, Request, Turn, WindowImage, INVALID};
    use std::sync::atomic::AtomicBool;
    const PNG: &str =
        "iVBORw0KGgoAAAANSUhEUgAAAAQAAAADCAIAAAA7ljmRAAAAE0lEQVR4nGPUz/7PAANMcBY6BwA66QGfSfzMgAAAAABJRU5ErkJggg==";
    let token = AtomicBool::new(false);
    for flag in [
        background_drive::MULTI_EDITOR_BAR,
        background_drive::HANDOFF_MULTI_EDITOR,
    ] {
        let config = Invocation {
            program: Default::default(),
            cwd: "absent".into(),
            args: vec!["--native-agent".into(), flag.into()],
            env: crate::model_ref::ModelRef::parse("ollama/offline-check")
                .unwrap()
                .env()
                .into(),
        };
        for pause in [false, true] {
            let mut planner = Planner::new(&config, GOAL).unwrap();
            planner
                .next_with(None, None, &token, async |_, _, _, _| Ok(Turn::Action(read("Notes"))))
                .unwrap();
            for (i, edit) in [
                action("type", "sample"),
                action("key", "Home"),
                action("type", "ทดสอบ"),
                action("key", "End"),
            ]
            .into_iter()
            .enumerate()
            {
                let blocked = (pause && i > 0) || i == LIMIT;
                let result = planner.next_with(
                    Some("Private caption"),
                    Some(WindowImage::fixture("Notes", PNG.into()).unwrap()),
                    &token,
                    async |_, _, request, _| {
                        let Request::LocalVisual(bytes, Some(frame)) = request else {
                            panic!("missing approved image")
                        };
                        assert_eq!(frame.capacity, 0);
                        let body: Value = serde_json::from_slice(&bytes).unwrap();
                        let rules = body["messages"][0]["content"].as_str().unwrap();
                        assert!(!rules.contains("At most one edit"));
                        assert_eq!(rules.contains("Remaining distinct edits"), !blocked);
                        let user = body["messages"][1]["content"][0]["text"].as_str().unwrap();
                        assert!(!user.contains("Private caption") && !user.contains("Private receipt"));
                        let data: Value = serde_json::from_str(user).unwrap();
                        for step in data["recent_steps"].as_array().unwrap() {
                            assert!(step["action"].get("text").is_none());
                        }
                        Ok(Turn::Action(edit.clone()))
                    },
                );
                if blocked {
                    assert!(matches!(result, Err(INVALID)));
                    break;
                }
                assert!(matches!(result, Ok(Turn::Action(a)) if a == edit));
                if pause {
                    assert_eq!(planner.reobserve().unwrap(), read("Notes"));
                } else {
                    let check = planner.verification("Private receipt", &token).unwrap();
                    assert!(matches!(check, Turn::Action(a) if a == read("Notes")));
                }
            }
        }
    }
}
