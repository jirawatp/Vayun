//! Whole tasks of a model that gets a picture of each window and its controls with it. Its answers are written here,
//! and a script stands in for Windows.
use super::*;
use crate::native_agent::{
    background_drive::{EDITOR_BAR, GESTURE_BAR, HANDOFF},
    hosted::REALTIME_HANDOFF,
    planner::scripted::Scripted,
    Backend, KEEP_ON, LISTS, NUMBERS, PIXELS,
};

const LOCAL: &str = "ollama/qwen3-vl:4b";
const CHAT: &str = "openai/offline-check";
const FORM: &str = "Controls\n1 button \"Save\" [20,20,80,30]\n2 text field \"Title\" [20,60,150,24], focused\n3 button \"Delete all\" [20,90,80,30]";
const LATER: &str = "Controls\n7 button \"Save\" [20,20,80,30], disabled";
const NAMED: &str = "the names, values and places of its controls";
const EACH: &str = "Each picture brings the names, values and places of the controls";

const ACTS: [(&[&str], &str); 10] = [
    (&["--local-visual"], LOCAL),
    (&["--private-visual", "Notes"], LOCAL),
    (&[GESTURE_BAR], LOCAL),
    (&[EDITOR_BAR], LOCAL),
    (&[HANDOFF], LOCAL),
    (&["--cloud-bar", PICTURES], CHAT),
    (&["--cloud-handoff", PICTURES], CHAT),
    (&["--cloud-bar", PICTURES, GESTURE_BAR], CHAT),
    (&["--realtime-bar", PICTURES], "qwen-omni"),
    (&[REALTIME_HANDOFF, PICTURES], "qwen-omni"),
];

fn config(args: &[&str], model: &str) -> Invocation {
    if model != "qwen-omni" {
        return launch(args, model, None);
    }
    let brain = crate::brain::Brain::QwenOmni;
    let mut config = launch(args, CHAT, None);
    config.env[0].1 = brain.id().into();
    config.env[1].1 = crate::native_agent::hosted::brain_model(brain).into();
    config
}

/// What `Backend` sets up for such a worker. `beside`: the rows that each picture brings.
fn case(args: &[&str], model: &str, answers: Vec<Value>, acts: Script, beside: &[&'static str]) -> Case {
    let mut case = Case::at(config(args, model), acts);
    let engine = &mut case.engine;
    if args.iter().any(|arg| arg.contains("handoff")) {
        engine.local_bar = None;
    }
    engine.background_handoff = background_drive::handoff(&engine.invocation);
    engine.numbers = true;
    engine.scripted = Some(Scripted {
        answers: answers.into(),
        sent: Vec::new(),
    });
    let script = engine.desktop.as_mut().and_then(|desktop| desktop.script.as_mut());
    script.unwrap().beside = beside.iter().copied().collect();
    case
}

fn read_notes() -> Value {
    json!({"action":{"version":1,"kind":"read","app":"Notes","view":"image"}})
}

fn click(element: u64) -> Value {
    json!({"action":{"version":1,"kind":"click","app":"Notes","element":element}})
}

/// Like the one above, for the local workers too, whose questions the page shows whole as well.
fn asked(events: &[Value]) -> (Value, String) {
    let ask = events.last().unwrap().clone();
    assert_eq!(ask["type"], "confirm", "{events:?}");
    let id = ask["id"].as_str().unwrap();
    assert!(
        ["native-private-", "native-visual-"]
            .iter()
            .any(|kind| id.starts_with(kind)),
        "{id}"
    );
    let question = ask["question"].as_str().unwrap().to_owned();
    (ask, question)
}

fn start(case: &mut Case) -> (Value, String) {
    asked(&case.send(json!({"type":"start","text":"Save the note","mode":"act","ui":["confirm_picture"]})))
}

fn finish() -> Value {
    json!({"done":"Saved"})
}

#[test]
fn the_questions_name_the_controls_and_a_yes_to_one_covers_no_other() {
    for (args, model) in ACTS {
        let mut case = case(
            args,
            model,
            vec![read_notes(), click(1), finish()],
            vec![Ok("Notes"), Ok("Clicked"), Ok("Notes")],
            &[FORM, LATER],
        );
        let (ask, question) = start(&mut case);
        for part in [EACH, "Password fields give no value", "keys are taken out"] {
            assert!(question.contains(part), "{args:?} {part}: {question}");
        }
        assert!(case.calls().is_empty() && case.engine.scripted.as_ref().unwrap().sent.is_empty());

        let (ask, question) = asked(&case.yes(&ask));
        assert!(question.starts_with("Capture the "), "{question}");
        for part in [NAMED, "Password fields give no value"] {
            assert!(question.contains(part), "{args:?} {part}: {question}");
        }
        assert!(case.calls().is_empty(), "nothing is read before the yes");

        // The question about an input names the control that the number stands for.
        let (ask, question) = asked(&case.yes(&ask));
        assert!(
            question.contains("button \"Save\" [20,20,80,30]"),
            "{args:?} {question}"
        );
        assert!(!question.starts_with(CAUTION), "{question}");
        let (ask, question) = asked(&case.yes(&ask));
        assert!(question.contains(NAMED), "{question}");
        let last = case.yes(&ask);
        assert_eq!(last.last().unwrap()["type"], "done", "{args:?} {last:?}");

        let sent = case.engine.scripted.take().unwrap().sent;
        assert_eq!(
            sent.iter().map(|sent| sent.picture).collect::<Vec<_>>(),
            [false, true, true]
        );
        let has = |at: usize, text: &str| sent[at].wire.contains(text);
        assert!(
            !has(0, "Delete all") && has(1, "Delete all") && !has(2, "Delete all"),
            "{args:?}"
        );
        assert!(!has(1, "disabled") && has(2, "disabled"));
        // No event has the name of a control that was not used.
        let log = json!(last).to_string();
        assert!(!log.contains("Delete all") && !log.contains("disabled"));
    }
}

#[test]
fn a_label_warns_also_when_the_model_gave_a_number() {
    for (args, model) in ACTS {
        let mut case = case(args, model, vec![read_notes(), click(3)], vec![Ok("Notes")], &[FORM]);
        let (ask, _) = start(&mut case);
        let (ask, _) = asked(&case.yes(&ask));
        let (_, question) = asked(&case.yes(&ask));
        assert!(
            question.starts_with(CAUTION) && question.contains("Delete all"),
            "{args:?} {question}"
        );
    }
}

#[test]
fn a_number_that_did_not_come_with_the_picture_sends_nothing() {
    for (args, model) in ACTS {
        // One that the list does not have: only another look is offered.
        let mut missing = case(args, model, vec![read_notes(), click(9)], vec![Ok("Notes")], &[FORM]);
        let (ask, _) = start(&mut missing);
        let (ask, _) = asked(&missing.yes(&ask));
        let (_, question) = asked(&missing.yes(&ask));
        assert!(
            question.contains("Capture the ") && question.contains(NAMED),
            "{args:?} {question}"
        );
        assert!(!missing.calls().contains(&"click".to_owned()));

        // A window that names nothing goes as a picture alone, and then a number means nothing.
        let mut alone = case(args, model, vec![read_notes(), click(1)], vec![Ok("Notes")], &[]);
        let (ask, _) = start(&mut alone);
        let (ask, _) = asked(&alone.yes(&ask));
        let trace = alone.yes(&ask);
        assert_eq!(trace.last().unwrap()["type"], "failed", "{args:?} {trace:?}");
        let sent = alone.engine.scripted.take().unwrap().sent;
        assert!(
            sent[1].picture && !sent[1].wire.contains(r#"\"window\":"#),
            "{}",
            sent[1].wire
        );
    }
}

#[test]
fn a_secret_in_a_label_is_gone_before_the_model_gets_it() {
    const SECRET: &str = "Controls\n1 button \"sk-abcdefghijklmnopqrstuvwxyz0123456789\" [20,20,80,30]";
    for (args, model) in [ACTS[0], ACTS[5], ACTS[8]] {
        let mut case = case(args, model, vec![read_notes(), finish()], vec![Ok("Notes")], &[SECRET]);
        let (ask, _) = start(&mut case);
        let (ask, _) = asked(&case.yes(&ask));
        case.yes(&ask);
        let sent = case.engine.scripted.take().unwrap().sent;
        assert!(sent[1].wire.contains("1 button"), "{}", sent[1].wire);
        assert!(!sent[1].wire.contains("sk-abc"), "{args:?}");
    }
}

/// With **Visible pixels only** no program is asked for a control, and no question speaks of them.
#[test]
fn pixels_only_and_a_worker_without_numbers_show_the_picture_alone() {
    for (args, model) in ACTS {
        for pixels in [true, false] {
            let mut case = case(args, model, vec![read_notes(), click(1)], vec![Ok("Notes")], &[FORM]);
            if pixels {
                case.engine.door = Door::Closed;
            } else {
                case.engine.numbers = false;
            }
            let (ask, question) = start(&mut case);
            assert!(!question.contains("controls"), "{question}");
            let (ask, question) = asked(&case.yes(&ask));
            assert!(!question.contains("controls"), "{question}");
            assert_eq!(case.yes(&ask).last().unwrap()["type"], "failed", "{args:?}");
            let sent = case.engine.scripted.take().unwrap().sent;
            assert!(!sent[1].wire.contains("Delete all"), "{args:?}");
        }
    }
}

#[test]
fn only_a_worker_that_shows_windows_starts_with_numbers() {
    let works = |args: &[&str]| {
        let bar = !args.iter().any(|arg| arg.contains("handoff"));
        let notes = bar.then(|| Arc::new(|_: &Value| false) as crate::native_agent::NotePolicy);
        Backend::start_scoped(&launch(args, LOCAL, None), |_| {}, || {}, None, notes).is_ok()
    };
    assert!(works(&[NUMBERS, "--local-visual"]));
    assert!(works(&[KEEP_ON, NUMBERS, PIXELS, "--local-visual"]));
    assert!(works(&[NUMBERS, GESTURE_BAR]));
    for args in [
        &[NUMBERS, "--local-act"][..],
        &[NUMBERS, LISTS, "--local-visual"],
        &[NUMBERS, KEEP_ON, "--local-visual"],
        &[NUMBERS, NUMBERS, "--local-visual"],
        &["--local-visual", NUMBERS],
        &[NUMBERS, "--local-dry"],
        &[NUMBERS],
    ] {
        assert!(!works(args), "{args:?}");
    }
}
