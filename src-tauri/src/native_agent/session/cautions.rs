//! A warning changes the words of a question. Whether one is asked never depends on it.
use super::*;
use std::cell::RefCell;

/// Nobody asks the app about the field, so the person has to look at it. The
/// question is asked with or without the note.
#[test]
fn text_for_an_unknown_field_says_so_with_visible_pixels_only() {
    let config = Invocation {
        program: Default::default(),
        cwd: Default::default(),
        args: vec!["--native-agent".into(), "--local-visual".into()],
        env: vec![
            ("VAYUN_PROVIDER".into(), "ollama".into()),
            ("VAYUN_MODEL".into(), "offline-check".into()),
        ],
    };
    for door in [Door::Open, Door::Closed] {
        for (kind, noted) in [("type", door.closed()), ("key", false)] {
            let events = RefCell::new(Vec::<String>::new());
            let mut engine = Engine::new(config.clone(), |line| events.borrow_mut().push(line));
            engine.door = door;
            let mut task = Task::new("one", "act", Route::PlannerConsent("Look".into(), None), None);
            task.observation = Some(("Notes".into(), Instant::now()));
            let action = json!({"version":1,"kind":kind,"app":"Notes","text":"End"});
            assert!(engine.offer(&mut task, None, None, action, &Default::default()));
            let sent: Value = serde_json::from_str(events.take().last().unwrap()).unwrap();
            assert_eq!(sent["type"], "confirm");
            let question = sent["question"].as_str().unwrap();
            assert_eq!(question.contains("not in a password field"), noted, "{kind} {question}");
        }
    }
}

#[test]
fn a_raw_point_with_no_known_text_says_so_and_is_still_asked_about() {
    let events = RefCell::new(Vec::<String>::new());
    let config = Invocation {
        program: Default::default(),
        cwd: Default::default(),
        args: vec!["--native-agent".into(), "--local-visual".into()],
        env: vec![
            ("VAYUN_PROVIDER".into(), "ollama".into()),
            ("VAYUN_MODEL".into(), "offline-check".into()),
        ],
    };
    let mut engine = Engine::new(config, |line| events.borrow_mut().push(line));
    let asked = "Allow this one action on the observed window? ";
    let unknown = " · no recognized text is known at this point";
    for (action, expected) in [
        (
            json!({"version":1,"kind":"click","app":"Notes","x":4,"y":5}),
            format!("{asked}computer.app(\"Notes\").click(at=(4, 5)){unknown}"),
        ),
        (
            json!({"version":1,"kind":"drag","app":"Notes","x":4,"y":5,"end_x":6,"end_y":7}),
            format!("{asked}computer.app(\"Notes\").drag((4, 5), (6, 7)){unknown}"),
        ),
        (
            json!({"version":1,"kind":"type","app":"Notes","text":"hello"}),
            format!("{asked}computer.app(\"Notes\").type_text(\"hello\")"),
        ),
        (
            json!({"version":1,"kind":"type","app":"Notes","text":"submit"}),
            format!("{CAUTION}{asked}computer.app(\"Notes\").type_text(\"submit\")"),
        ),
    ] {
        let mut task = Task::new("one", "act", Route::PlannerConsent("Look".into(), None), None);
        task.observation = Some(("Notes".into(), Instant::now()));
        assert!(engine.offer(&mut task, None, None, action, &Default::default()));
        assert!(task.waiting.is_some());
        let sent: Value = serde_json::from_str(events.take().last().unwrap()).unwrap();
        assert_eq!(sent["type"], "confirm");
        assert_eq!(sent["question"], expected);
    }
}
