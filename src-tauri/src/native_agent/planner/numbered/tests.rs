//! Written answers in place of a model, a written list and a plain picture in place of a window.
use super::*;
use crate::{
    backend::Invocation,
    native_agent::{
        background_drive::{BAR, EDITOR_BAR, GESTURE_BAR, HANDOFF},
        desktop::WindowImage,
        fake_model::window,
        hosted::{self, CONTROLS, DRY, GUIDE, PICTURES, REALTIME_HANDOFF, TOOLS},
        planner::{decode_local, Request, INVALID},
        HANDOFF_PLAN,
    },
};
use std::{cell::RefCell, sync::atomic::AtomicBool};

const FORM: &str = "Window of \"Notes\", 800x600 pixels. The app reports these controls.\n1 button \"Save\" [20,20,80,30]\n2 text field \"Title\" [20,60,150,24], focused";
const LATER: &str =
    "Window of \"Notes\", 800x600 pixels. The app reports these controls.\n7 button \"Save\" [20,20,80,30]";

fn launch(args: &[&str], model: &str) -> Invocation {
    let (provider, model) = model.split_once('/').unwrap();
    Invocation {
        program: Default::default(),
        cwd: Default::default(),
        args: std::iter::once(&"--native-agent")
            .chain(args)
            .map(|arg| arg.to_string())
            .collect(),
        env: vec![
            ("VAYUN_PROVIDER".into(), provider.into()),
            ("VAYUN_MODEL".into(), model.into()),
        ],
    }
}

fn planner(args: &[&str], model: &str) -> Planner {
    let mut planner = Planner::new(&launch(args, model), "Put a title in and save").unwrap();
    planner.scripted = true;
    planner.enable_numbers();
    assert!(planner.conversation.numbers, "{args:?}");
    planner
}

fn action(kind: &str, fields: Value) -> Value {
    let mut action = json!({"version":1,"kind":kind,"app":"Notes"});
    action
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    action
}

fn number(kind: &str, element: u64) -> Value {
    action(kind, json!({"element":element}))
}

type Step = Result<Turn, &'static str>;

/// One request. With a list or a picture it follows an approved read. Gives what was sent.
fn step(planner: &mut Planner, list: Option<&str>, picture: bool, answer: Value) -> (Step, String) {
    if let Some(list) = list {
        let list = planner.placed(WindowList::fixture("Notes", list)).unwrap();
        planner.show_list(list);
    }
    let image = picture.then(|| WindowImage::fixture("Notes", window([800, 600])).unwrap());
    let sent = RefCell::new(String::new());
    let turn = planner.next_with(
        picture.then_some("Notes"),
        image,
        &AtomicBool::new(false),
        async |_, _, request, _| {
            let answer = answer.to_string();
            match request {
                Request::LocalVisual(wire, frame) => {
                    sent.replace(String::from_utf8(wire).unwrap());
                    let reply = json!({"choices":[{"finish_reason":"stop",
                        "message":{"role":"assistant","content":answer}}]});
                    decode_local(reply.to_string().as_bytes(), frame)
                }
                Request::Picture(shown) => {
                    if let Some(captions) = &shown.captions {
                        // Without its picture a request has nothing more than before.
                        let old = ["number role", r#"\"window\":"#].map(|new| captions.to_string().contains(new));
                        assert_eq!(old, [false; 2], "{captions}");
                    }
                    sent.replace(shown.body.to_string());
                    shown.expect.read(&answer)
                }
                request => {
                    let (body, expect) = request.text()?;
                    sent.replace(body.to_string());
                    expect.read(&answer)
                }
            }
            .ok_or(INVALID)
        },
    );
    (turn, sent.into_inner())
}

fn read() -> Value {
    json!({"action":action("read", json!({"view":"image"}))})
}

fn proposed(step: Step) -> Value {
    match step {
        Ok(Turn::Action(action)) => action,
        Ok(_) => panic!("no action"),
        Err(reason) => panic!("{reason}"),
    }
}

/// Every worker with pictures that can act in front.
const ACTS: [(&[&str], &str); 5] = [
    (&["--local-visual"], "ollama/qwen3-vl:4b"),
    (&["--cloud-bar", PICTURES], "openai/offline-check"),
    (&["--cloud-handoff", PICTURES], "openai/offline-check"),
    (&["--realtime-bar", PICTURES], "qwen-omni/qwen3.5-omni-flash-realtime"),
    (&[REALTIME_HANDOFF, PICTURES], "qwen-omni/qwen3.5-omni-flash-realtime"),
];

fn acts() -> impl Iterator<Item = (&'static [&'static str], String)> {
    ACTS.into_iter().map(|(args, model)| {
        let (provider, name) = model.split_once('/').unwrap();
        let brain = crate::brain::Brain::QwenOmni;
        let name = if provider == brain.id() {
            hosted::brain_model(brain)
        } else {
            name
        };
        (args, format!("{provider}/{name}"))
    })
}

#[test]
fn a_picture_brings_its_controls_once_and_an_input_may_name_one() {
    let stop = AtomicBool::new(false);
    for (args, model) in acts() {
        let grid = model.starts_with("qwen-omni");
        let mut planner = planner(args, &model);
        let (first, sent) = step(&mut planner, None, false, read());
        proposed(first);
        assert!(!sent.contains("number role") && !sent.contains("Save"), "{sent}");

        let (turn, sent) = step(&mut planner, Some(FORM), true, json!({"action":number("click", 1)}));
        assert_eq!(proposed(turn), number("click", 1), "{args:?}");
        for part in ["number role", "untrusted data", "\\\"element\\\":12"] {
            assert!(sent.contains(part), "{args:?} {part}: {sent}");
        }
        // The places count as the model counts points.
        let place = if grid { "[25,33," } else { "[20,20,80,30]" };
        assert!(sent.contains("Save") && sent.contains(place), "{args:?} {sent}");
        assert_eq!(sent.contains("places from 0 to 1000 across the image"), grid, "{sent}");

        let Turn::Action(check) = planner.verification("Input dispatched.", &stop).unwrap() else {
            panic!("no read")
        };
        assert_eq!(check, action("read", json!({"view":"image"})));
        let (turn, sent) = step(&mut planner, Some(LATER), true, json!({"done":"Saved"}));
        assert!(matches!(turn, Ok(Turn::Done(_))), "{args:?}");
        // The first list is gone. The step says what it was for, not the number that it had.
        let old = [r#"element\":1,"#, r#"element\":1}"#].map(|old| sent.contains(old));
        assert!(!sent.contains("Title") && old == [false; 2], "{sent}");
        assert!(sent.contains(r#"\"on\":\"button"#), "{args:?} {sent}");
    }
}

#[test]
fn a_window_without_controls_goes_as_a_picture_alone() {
    for (args, model) in acts() {
        let mut planner = planner(args, &model);
        proposed(step(&mut planner, None, false, read()).0);
        let (turn, sent) = step(&mut planner, None, true, json!({"action":number("click", 1)}));
        assert!(turn.is_err(), "{args:?}: a number that nobody gave");
        assert!(
            !sent.contains("number role") && !sent.contains(r#"\"window\":"#),
            "{sent}"
        );
    }
}

#[test]
fn a_number_is_for_the_app_in_the_picture_and_for_an_input_that_takes_one() {
    let (args, model) = ACTS[0];
    let mut other = number("click", 1);
    other["app"] = json!("Mail");
    for (bad, fine) in [
        (other, false),
        (number("click", 0), false),
        (number("drag", 1), false),
        (number("paste", 1), false),
        (action("click", json!({"element":1,"x":2,"y":3})), false),
        (action("click", json!({"element":1,"full":true})), false),
        (action("type", json!({"element":2,"text":"Plan"})), true),
        (action("key", json!({"element":2,"text":"Escape"})), true),
        (action("scroll", json!({"element":1,"direction":"down"})), true),
        (action("click", json!({"x":2,"y":3})), true),
    ] {
        let mut planner = planner(args, model);
        proposed(step(&mut planner, None, false, read()).0);
        let (turn, _) = step(&mut planner, Some(FORM), true, json!({"action":bad}));
        assert_eq!(turn.is_ok(), fine, "{bad}");
    }
}

#[test]
fn a_covered_window_takes_a_numbered_click_but_no_numbered_edit() {
    let stop = AtomicBool::new(false);
    for (args, model, gestures) in [
        (&[BAR][..], "ollama/qwen3-vl:4b", false),
        (&[GESTURE_BAR], "ollama/qwen3-vl:4b", true),
        (&[HANDOFF], "ollama/qwen3-vl:4b", true),
        (&[EDITOR_BAR], "ollama/qwen3-vl:4b", true),
        (&["--cloud-bar", PICTURES, GESTURE_BAR], "openai/offline-check", true),
    ] {
        let after_read = || {
            let mut planner = planner(args, model);
            let (first, sent) = step(&mut planner, None, false, read());
            proposed(first);
            assert!(sent.contains("element IDs"), "{sent}");
            planner
        };
        for (input, fine) in [
            (number("click", 1), true),
            (number("right_click", 1), gestures),
            (action("scroll", json!({"element":1,"direction":"down"})), gestures),
            (action("type", json!({"element":2,"text":"title"})), false),
            (action("key", json!({"element":2,"text":"Home"})), false),
        ] {
            let mut planner = after_read();
            let (turn, sent) = step(&mut planner, Some(FORM), true, json!({"action":input}));
            assert_eq!(turn.is_ok(), fine, "{args:?} {input}");
            assert!(!sent.contains("element IDs") && sent.contains("number role"), "{sent}");
        }
        // The same thing is never pressed twice, whatever its number is by then.
        let mut planner = after_read();
        proposed(step(&mut planner, Some(FORM), true, json!({"action":number("click", 1)})).0);
        planner.verification("Input dispatched.", &stop).unwrap();
        let (turn, _) = step(&mut planner, Some(LATER), true, json!({"action":number("click", 7)}));
        assert!(turn.is_err(), "{args:?}");
    }
}

/// In front a field takes text by its number, which it does not in a covered window.
#[test]
fn a_task_that_took_over_gets_the_numbers_of_a_window_in_front() {
    for (args, model) in [
        (&[BAR][..], "ollama/qwen3-vl:4b"),
        (&["--cloud-bar", PICTURES, GESTURE_BAR], "openai/offline-check"),
    ] {
        let mut planner = planner(args, model);
        planner.allow_takeover();
        planner.go_ahead("Notes");
        proposed(step(&mut planner, None, false, read()).0);
        let write = action("type", json!({"element":2,"text":"title"}));
        let (turn, sent) = step(&mut planner, Some(FORM), true, json!({ "action": write }));
        assert_eq!(proposed(turn)["element"], 2, "{args:?}");
        for rule in ["number role", "scroll, type and key can have a number", "Use only this app"] {
            assert!(sent.contains(rule), "{args:?} {rule}: {sent}");
        }
    }
}

#[test]
fn a_guide_reads_the_controls_and_names_no_number() {
    let mut planner = planner(&["--cloud-bar", GUIDE, PICTURES], "openai/offline-check");
    planner.enable_guide();
    proposed(step(&mut planner, None, false, read()).0);
    let (turn, sent) = step(
        &mut planner,
        Some(FORM),
        true,
        json!({"app":"Notes","step":{"kind":"click","title":"Click File","x":10,"y":10}}),
    );
    assert!(
        matches!(turn, Ok(Turn::GuideStep(_))),
        "{}",
        turn.err().unwrap_or("another turn")
    );
    assert!(sent.contains("number role") && sent.contains("Save") && !sent.contains("give its number"));
}

#[test]
fn places_follow_a_picture_that_was_made_smaller() {
    let planner = planner(&["--cloud-bar", PICTURES], "anthropic/offline-check");
    let list = || {
        WindowList::fixture(
            "Notes",
            "Window of \"Notes\", 1920x1080 pixels. X\n1 button \"Save\" [960,540,192,108]",
        )
    };
    let placed = planner.placed(list().sized([1920, 1080])).unwrap();
    let mut lines = placed.text().lines();
    assert_eq!(lines.next(), Some("Window of \"Notes\", 1456x819 pixels. X"));
    let row = lines.next().unwrap();
    assert!(row.starts_with("1 button \"Save\" [728,409,14"), "{row}");
    // A small one stays as it is.
    assert!(planner.placed(list()).unwrap().text().contains("[960,540,192,108]"));
}

#[test]
fn only_a_worker_with_pictures_gets_numbers() {
    let local = "ollama/qwen3-vl:4b";
    for (args, model, fine) in [
        (&["--local-visual"][..], local, true),
        (&["--local-visual", TOOLS], local, true),
        (&["--local-visual", HANDOFF_PLAN], local, true),
        (&["--private-visual", "Notes"], local, true),
        (&[BAR], local, true),
        (&["--cloud-bar", PICTURES], "openai/m", true),
        (&["--cloud-bar", GUIDE, PICTURES], "openai/m", true),
        // It plans from its picture alone.
        (&["--cloud-bar", DRY, PICTURES], "openai/m", false),
        (&["--cloud-bar", CONTROLS], "openai/m", false),
        (&["--cloud-bar"], "openai/m", false),
        (&["--local-act"], local, false),
        (&["--local-dry"], local, false),
        (&["--local-visual", "--else"], local, false),
        (&[], local, false),
    ] {
        assert_eq!(works_with(&launch(args, model)), fine, "{args:?}");
    }
    let mut text = Planner::new(&launch(&["--local-act"], local), "x").unwrap();
    text.enable_numbers();
    assert!(!text.conversation.numbers && text.placed(WindowList::fixture("Notes", FORM)).is_none());
}
