//! A step without the name of an app, from the question to the click. A script stands in for Windows.
use super::*;
use crate::native_agent::{
    background_drive::GESTURE_BAR,
    desktop::WHOLE,
    planner::scripted::{self, Scripted},
};

const LOCAL: &str = "ollama/qwen3-vl:4b";
const CHAT: &str = "openai/offline-check";
const ABOUT: &str =
    "Capture everything visible on the whole main screen (1920 x 1080 pixels), where msedge is in front and ";
const ALL: &str = "It shows every window there, the taskbar and any message that appears at that moment, not one app.";
/// The title that each step of `step` has.
const CALLED: &str = "The MCP client calls this step “x”.";
const NOT_HERE: &str = "This task cannot see the whole screen.";

fn case(args: &[&str], model: &str, answers: Vec<Value>, acts: Script, under: Script) -> Case {
    let mut case = Case::at(launch(args, model, None), acts);
    if args.iter().any(|arg| arg.contains("handoff")) {
        case.engine.local_bar = None;
    }
    case.engine.scripted = Some(Scripted {
        answers: answers.into(),
        sent: Vec::new(),
    });
    let script = case.engine.desktop.as_mut().and_then(|desktop| desktop.script.as_mut());
    script.unwrap().under = under.into();
    case
}

/// The agent of an MCP client, which decides on its own steps.
fn drive(mode: &str, acts: Script, under: Script) -> Case {
    let mut config = launch(&[], CHAT, None);
    config.env.clear();
    let mut case = Case::at(config, acts);
    let script = case.engine.desktop.as_mut().and_then(|desktop| desktop.script.as_mut());
    script.unwrap().under = under.into();
    case.send(json!({"type":"drive","mode":mode,"text":"check"}));
    case
}

fn step(case: &mut Case, code: &str) -> Vec<Value> {
    let n = case.calls().len();
    case.send(json!({"type":"step","id":format!("a{n}"),"title":"x","code":code}))
}

fn asked(events: &[Value], id: &str) -> (Value, String) {
    let ask = events.last().unwrap().clone();
    assert_eq!(ask["type"], "confirm", "{events:?}");
    // These ids make the page show the whole question before a yes counts, and keep it from a client's form.
    assert!(ask["id"].as_str().unwrap().starts_with(id), "{ask}");
    (ask.clone(), ask["question"].as_str().unwrap().to_owned())
}

fn act(kind: &str, more: Value) -> Value {
    let mut action = json!({"version":1,"kind":kind,"app":WHOLE});
    let more = more.as_object().unwrap().clone();
    action.as_object_mut().unwrap().extend(more);
    json!({"action":action})
}

fn sent(case: &mut Case) -> Vec<scripted::Sent> {
    case.engine.scripted.take().unwrap().sent
}

#[test]
fn a_model_asks_for_the_whole_screen_and_for_what_is_under_each_click() {
    for (args, model, id, to) in [
        (
            &["--local-visual"][..],
            LOCAL,
            "native-private-",
            "send this one picture to ollama/qwen3-vl:4b on this PC? ",
        ),
        (
            &["--cloud-bar", PICTURES],
            CHAT,
            "native-private-",
            "send this one picture to openai/offline-check",
        ),
        (
            &["--cloud-handoff", PICTURES],
            CHAT,
            "native-private-",
            "send this one picture to openai/offline-check",
        ),
    ] {
        let answers = vec![
            act("read", json!({})),
            act("click", json!({"x":0,"y":0})),
            json!({"done":"Opened"}),
        ];
        let taskbar = "explorer (the Windows taskbar)";
        let mut case = case(
            args,
            model,
            answers,
            vec![Ok("Screen"), Ok("Clicked"), Ok("Screen")],
            vec![Ok(taskbar)],
        );
        let (ask, _) = case.start_any();
        let (ask, question) = asked(&case.yes(&ask), id);
        for part in [ABOUT, to, ALL, "may"] {
            assert!(question.contains(part), "{args:?} {part}: {question}");
        }
        assert_eq!(case.calls(), ["screen"], "nothing is captured before the yes");
        let (ask, question) = asked(&case.yes(&ask), id);
        assert_eq!(
            question,
            format!(
                "Allow this one action on what is at this point of the screen now? computer.click(at=(0, 0)) · goes \
                 to {taskbar} · no recognized text is known at this point"
            )
        );
        // The look at the result shares the screen again, so it asks again.
        let (ask, question) = asked(&case.yes(&ask), id);
        assert!(question.contains(ABOUT) && question.contains(ALL), "{question}");
        assert_eq!(case.calls(), ["screen", "read", "under", "click", "screen"]);
        let last = case.yes(&ask);
        assert_eq!(last.last().unwrap()["type"], "done", "{last:?}");
        let sent = sent(&mut case);
        assert_eq!(
            sent.iter().map(|sent| sent.picture).collect::<Vec<_>>(),
            [false, true, true]
        );
        assert!(
            sent.iter().all(|sent| sent.wire.contains("in place of an app name")),
            "{args:?}"
        );
    }
}

#[test]
fn only_clicks_go_to_the_whole_screen_and_a_refusal_says_what_else_works() {
    let why = "On a picture of the whole screen only click, double_click and right_click work. No input was sent.";
    let answers = vec![act("read", json!({})), act("type", json!({"text":"hello"}))];
    let mut case = case(&["--local-visual"], LOCAL, answers, vec![Ok("Screen")], vec![Err(why)]);
    let (ask, _) = case.start_any();
    let (ask, _) = asked(&case.yes(&ask), "native-private-");
    // As after any input that was refused, the next look is asked for with the reason.
    let (_, question) = asked(&case.yes(&ask), "native-private-");
    assert!(
        question.starts_with(&format!("The last step did not run: {why} {ABOUT}")),
        "{question}"
    );
    assert_eq!(case.calls(), ["screen", "read", "under", "screen"], "nothing was typed");
}

#[test]
fn a_worker_for_one_app_or_a_covered_window_never_gets_the_screen() {
    for (args, model) in [
        (&["--private-visual", "Notes"][..], LOCAL),
        (&[GESTURE_BAR], LOCAL),
        (&["--cloud-bar", PICTURES, GESTURE_BAR], CHAT),
    ] {
        let mut case = case(args, model, vec![act("read", json!({}))], vec![], vec![]);
        let (ask, _) = case.start_any();
        let events = case.yes(&ask);
        assert!(
            events.iter().all(|event| event["type"] != "confirm"),
            "{args:?} {events:?}"
        );
        assert!(case.calls().is_empty(), "{args:?}");
        assert!(!sent(&mut case)[0].wire.contains("in place of an app name"), "{args:?}");
    }
    // A task that got its one app from Private mode, on a worker that could see the screen.
    let mut case = case(&["--local-visual"], LOCAL, vec![act("read", json!({}))], vec![], vec![]);
    let (ask, _) = case.start_any();
    case.engine.one_app = Some("Notes".into());
    assert!(case.yes(&ask).iter().all(|event| event["type"] != "confirm"));
    assert!(case.calls().is_empty());
}

#[test]
fn a_client_shares_the_screen_only_after_its_own_question() {
    for mode in ["act", "guide", "dry"] {
        let mut case = drive(mode, vec![Ok("Everything visible"), Ok("Clicked")], vec![Ok("msedge")]);
        let (ask, question) = asked(&step(&mut case, "computer.read()"), "native-private-");
        assert_eq!(
            question,
            format!("{ABOUT}share the picture with the MCP client? {ALL} {CALLED}")
        );
        assert_eq!(case.calls(), ["screen"]);
        let events = case.yes(&ask);
        let reply = events.last().unwrap();
        assert_eq!(
            (&reply["outcome"], &reply["id"]),
            (&json!("ran"), &json!("a0")),
            "{events:?}"
        );
        let click = step(&mut case, "computer.click(at=(40, 1060))");
        if mode != "act" {
            assert!(click.iter().all(|event| event["type"] != "confirm"), "{click:?}");
            assert_eq!(case.calls(), ["screen", "read"], "nothing is clicked in {mode}");
            continue;
        }
        let (ask, question) = asked(&click, "native-private-");
        assert!(
            question.contains("computer.click(at=(40, 1060)) · goes to msedge ·"),
            "{question}"
        );
        case.yes(&ask);
        assert_eq!(case.calls(), ["screen", "read", "under", "click"]);
        // One read covers one input.
        let events = step(&mut case, "computer.click(at=(40, 1060))");
        assert_eq!(events.last().unwrap()["outcome"], "not_run", "{events:?}");
    }
}

#[test]
fn keys_after_a_picture_of_the_screen_name_the_window_they_go_to() {
    let mut case = drive("act", vec![Ok("Everything visible"), Ok("Typed")], vec![Ok("notepad")]);
    let (ask, _) = asked(&step(&mut case, "computer.read()"), "native-private-");
    case.yes(&ask);
    let (ask, question) = asked(&step(&mut case, "computer.type_text(\"hello\")"), "native-");
    // The last read told the client which window that is, so its form may ask.
    assert!(!ask["id"].as_str().unwrap().starts_with("native-private-"));
    assert_eq!(
        question,
        format!(
            "Allow this one action in the window in front? computer.type_text(\"hello\") · goes to notepad. {CALLED}"
        )
    );
    case.yes(&ask);
    assert_eq!(case.calls(), ["screen", "read", "under", "type"]);
}

#[test]
fn a_client_never_gets_the_screen_in_private_mode_or_by_the_planners_name() {
    let mut case = drive("act", vec![], vec![]);
    let events = step(&mut case, &format!("computer.app(\"{WHOLE}\").read(view=\"image\")"));
    assert_eq!(events.last().unwrap()["outcome"], "not_run", "{events:?}");
    assert!(
        events.last().unwrap()["note"].as_str().unwrap().starts_with(NOT_HERE),
        "{events:?}"
    );
    case.engine.private = true;
    let events = step(&mut case, "computer.read()");
    assert!(events.iter().all(|event| event["type"] != "confirm"), "{events:?}");
    assert!(case.calls().is_empty());
    // A yes that comes after the switch is worth nothing.
    let mut case = drive("act", vec![], vec![]);
    let (ask, _) = asked(&step(&mut case, "computer.read()"), "native-private-");
    case.send(json!({"type":"private_mode","on":true}));
    case.yes(&ask);
    assert_eq!(case.calls(), ["screen"]);
}

#[test]
fn a_conversation_never_gets_the_whole_screen() {
    let answers = vec![act("read", json!({})), act("click", json!({"x":0,"y":0}))];
    let mut case = case(
        &["--cloud-bar", PICTURES],
        CHAT,
        answers,
        vec![Ok("Screen")],
        vec![Ok("msedge")],
    );
    let (ask, _) = case.start_any();
    let (voice, _queues) = case.listen();
    let (ask, _) = asked(&case.yes(&ask), "native-private-");
    case.yes(&ask);
    assert_eq!(case.calls(), ["screen", "read", "under"]);
    assert!(voice.shot().is_none());
}

#[test]
fn a_plan_is_offered_for_the_window_of_an_app_and_never_for_the_whole_screen() {
    for (app, plans) in [("Notes", true), (WHOLE, false)] {
        let mut read = act("read", json!({}));
        read["action"]["app"] = app.into();
        let answers = vec![read, json!({"done":"Seen"})];
        let mut case = case(&["--local-visual"], LOCAL, answers, vec![Ok("Seen")], vec![]);
        let (ask, _) = case.start_any();
        let ask = case.yes(&ask).pop().unwrap();
        case.yes(&ask);
        let sent = sent(&mut case);
        assert_eq!(sent[1].wire.contains("run_plan"), plans, "{app}");
    }
}

#[test]
fn a_question_about_the_screen_that_waited_too_long_shares_nothing() {
    let mut case = drive("act", vec![], vec![]);
    let (ask, _) = asked(&step(&mut case, "computer.read()"), "native-private-");
    case.engine.expire_approval(Instant::now() + Duration::from_secs(3600));
    assert_eq!(case.events.take().last().unwrap()["outcome"], "not_run");
    assert!(case.yes(&ask).is_empty());
    assert_eq!(case.calls(), ["screen"]);
}
