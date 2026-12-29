//! Whole tasks of a model that gets the controls of a window as text. Its answers are written here, and a script
//! stands in for Windows.
use super::*;
use crate::native_agent::{
    background_drive::{BAR, EDITOR_BAR, GESTURE_BAR, HANDOFF, HANDOFF_MULTI_EDITOR, MULTI_EDITOR_BAR},
    desktop::{UNANSWERED, UNREADABLE},
    hosted::{CONTROLS, REALTIME_HANDOFF},
    planner::scripted::Scripted,
    Backend, KEEP_ON, LISTS, TEXT_HANDOFF,
};

mod timings;

pub(in crate::native_agent::session) const LOCAL: &str = "ollama/llama3.2";
pub(in crate::native_agent::session) const CHAT: &str = "openai/offline-check";
pub(in crate::native_agent::session) const FORM: &str = "Controls\n1 button \"Save\" [20,20,80,30]\n2 text field \"Title\" [20,60,150,24], focused\n3 button \"Delete all\" [20,90,80,30]";
pub(in crate::native_agent::session) const LATER: &str = "Controls\n7 button \"Save\" [20,20,80,30], disabled";
const NAMED: &str = "the names, values and places of its controls";

/// The arguments, and whether another agent asked.
const ACTS: [(&[&str], &str); 13] = [
    (&["--local-act"], LOCAL),
    (&[TEXT_HANDOFF], LOCAL),
    (&[BAR], LOCAL),
    (&[GESTURE_BAR], LOCAL),
    (&[MULTI_EDITOR_BAR], LOCAL),
    (&[HANDOFF], LOCAL),
    (&[HANDOFF_MULTI_EDITOR], LOCAL),
    (&["--cloud-bar", CONTROLS], CHAT),
    (&["--cloud-handoff", CONTROLS], CHAT),
    (&["--cloud-bar", CONTROLS, MULTI_EDITOR_BAR], CHAT),
    (&["--cloud-handoff", CONTROLS, HANDOFF_MULTI_EDITOR], CHAT),
    (&["--realtime-bar", CONTROLS, GESTURE_BAR], "qwen-omni"),
    (&[REALTIME_HANDOFF, CONTROLS], "qwen-omni"),
];

pub(super) fn config(args: &[&str], model: &str) -> Invocation {
    if model != "qwen-omni" {
        return launch(args, model, None);
    }
    let brain = crate::brain::Brain::QwenOmni;
    let mut config = launch(args, CHAT, None);
    config.env[0].1 = brain.id().into();
    config.env[1].1 = crate::native_agent::hosted::brain_model(brain).into();
    config
}

/// What `Backend` sets up for a worker with these arguments, with the two scripts.
pub(in crate::native_agent::session) fn case(
    args: &[&str],
    model: &str,
    only: Option<&str>,
    answers: Vec<Value>,
    acts: Script,
) -> Case {
    let mut case = Case::at(config(args, model), acts);
    let engine = &mut case.engine;
    if args.iter().any(|arg| arg.contains("handoff")) {
        engine.local_bar = None;
    }
    engine.text_handoff = args[0] == TEXT_HANDOFF;
    engine.background_handoff = background_drive::handoff(&engine.invocation);
    engine.one_app = only.map(Into::into);
    engine.lists = model == LOCAL;
    engine.scripted = Some(Scripted {
        answers: answers.into(),
        sent: Vec::new(),
    });
    case
}

fn covered(args: &[&str]) -> bool {
    args.iter().any(|arg| arg.contains("background"))
}

pub(in crate::native_agent::session) fn read_notes() -> Value {
    json!({"action":{"version":1,"kind":"read","app":"Notes"}})
}

pub(in crate::native_agent::session) fn click(element: u64) -> Value {
    json!({"action":{"version":1,"kind":"click","app":"Notes","element":element}})
}

pub(in crate::native_agent::session) fn finish() -> Value {
    json!({"done":"Saved"})
}

#[test]
fn every_worker_asks_before_the_text_of_a_window_goes_to_its_model() {
    for (args, model) in ACTS {
        for only in [None, Some("Notes")] {
            let mut case = case(
                args,
                model,
                only,
                vec![read_notes(), click(1), finish()],
                vec![Ok(FORM), Ok("Clicked"), Ok(LATER)],
            );
            let (ask, question) = case.start("act");
            for part in [
                NAMED,
                "No pictures.",
                "Password fields give no value",
                "keys are taken out",
                "separate approval",
            ] {
                assert!(question.contains(part), "{args:?} {part}: {question}");
            }
            assert_eq!(
                question.contains("even if the window is covered"),
                covered(args),
                "{question}"
            );
            assert_eq!(question.contains("app “Notes”"), only.is_some(), "{args:?} {question}");
            assert_eq!(
                question.contains("MCP client receives"),
                case.engine.local_bar.is_none(),
                "{question}"
            );
            assert_eq!(question.contains("on this PC"), model == LOCAL, "{question}");
            assert!(
                !question.contains("image") && !question.contains("caption"),
                "{question}"
            );
            assert!(case.calls().is_empty() && case.engine.scripted.as_ref().unwrap().sent.is_empty());
            // In front and without Private mode the client's form may ask, up to the question that names a control.
            let form = case.engine.local_bar.is_none() && only.is_none() && !covered(args);
            let stays = |ask: &Value| ask["id"].as_str().unwrap().starts_with("native-private-");
            assert_eq!(stays(&ask), !form, "{args:?}");
            assert_eq!(question.contains("Client forms"), form, "{args:?}");

            let (ask, question) = asked(&case.yes(&ask));
            assert_eq!(stays(&ask), !form, "{args:?}");
            assert!(
                question.starts_with("Read the ") && question.contains(NAMED),
                "{question}"
            );
            assert!(
                question.contains("No pictures.") && question.contains("send its text to"),
                "{question}"
            );
            assert_eq!(
                question.contains("background window of Notes, even if covered"),
                covered(args)
            );
            assert!(case.calls().is_empty(), "nothing is read before the yes");

            // The question about an input names the control that the number stands for.
            let (ask, question) = asked(&case.yes(&ask));
            assert!(stays(&ask), "{args:?}");
            assert!(
                question.contains("button \"Save\" [20,20,80,30]"),
                "{args:?} {question}"
            );
            assert!(!question.starts_with(CAUTION), "{question}");
            // The check of the input is a read with a question of its own.
            let (ask, question) = asked(&case.yes(&ask));
            assert!(question.contains(NAMED), "{question}");
            let last = case.yes(&ask);
            assert_eq!(last.last().unwrap()["type"], "done", "{args:?} {last:?}");

            let calls: Vec<_> = case.calls().into_iter().filter(|call| call != "background").collect();
            assert_eq!(calls, ["list", "read", "click", "list", "read"], "{args:?}");
            assert_eq!(case.calls().len(), if covered(args) { 8 } else { 5 });
            let sent = case.engine.scripted.take().unwrap().sent;
            assert!(sent.len() == 3 && sent.iter().all(|sent| !sent.picture));
            let has = |at: usize, text: &str| sent[at].wire.contains(text);
            // Each list goes out once.
            assert!(!has(0, "Delete all") && has(1, "Delete all") && !has(2, "Delete all"));
            assert!(!has(1, "disabled") && has(2, "disabled"));
            let log = json!(last).to_string();
            assert!(!log.contains("Delete all") && !log.contains("disabled"));
        }
    }
}

#[test]
fn the_label_of_a_control_decides_about_the_warning() {
    for (args, model) in ACTS {
        let mut case = case(args, model, None, vec![read_notes(), click(3)], vec![Ok(FORM)]);
        let (ask, _) = case.start("act");
        let (ask, _) = asked(&case.yes(&ask));
        let (_, question) = asked(&case.yes(&ask));
        assert!(question.starts_with(CAUTION), "{args:?} {question}");
        assert!(question.contains("Delete all"), "{question}");
    }
}

#[test]
fn a_number_that_the_last_list_does_not_have_asks_for_nothing() {
    for (args, model) in ACTS {
        let mut case = case(args, model, None, vec![read_notes(), click(9)], vec![Ok(FORM)]);
        let (ask, _) = case.start("act");
        let (ask, _) = asked(&case.yes(&ask));
        // Only another look at the window is offered.
        let (_, question) = asked(&case.yes(&ask));
        assert!(
            question.contains(NAMED) && !question.contains("Allow"),
            "{args:?} {question}"
        );
        assert_eq!(case.calls().last().unwrap(), "read");
    }
}

#[test]
fn an_edit_behind_other_windows_names_the_field_and_a_new_list() {
    let write = |text: &str| json!({"action":{"version":1,"kind":"type","app":"Notes","element":2,"text":text}});
    for (args, model) in ACTS
        .into_iter()
        .filter(|(args, _)| args.last().unwrap().contains("editor"))
    {
        let mut case = case(
            args,
            model,
            None,
            vec![read_notes(), write("note"), finish()],
            vec![Ok(FORM), Ok("Typed"), Ok(LATER)],
        );
        let (ask, question) = case.start("act");
        assert!(
            question.contains("three distinct edits of an already focused text box"),
            "{question}"
        );
        let (ask, question) = asked(&case.yes(&ask));
        assert!(question.contains("already focused, unmasked text box"), "{question}");
        let (ask, question) = asked(&case.yes(&ask));
        for part in [
            "this one edit",
            "text field \"Title\"",
            "in a new list of its controls",
            "note",
        ] {
            assert!(question.contains(part), "{part}: {question}");
        }
        assert!(!question.contains("by image"));
        let (ask, _) = asked(&case.yes(&ask));
        assert_eq!(case.yes(&ask).last().unwrap()["type"], "done");
        // What was typed is not repeated to the model as if it were the content.
        let sent = case.engine.scripted.take().unwrap().sent;
        assert!(sent[2].wire.contains(r#"\"kind\":\"type\""#) && !sent[2].wire.contains(r#"\"text\":\"note\""#));
    }
    for args in [&[BAR][..], &[GESTURE_BAR]] {
        let mut case = case(args, LOCAL, None, vec![read_notes(), write("note")], vec![Ok(FORM)]);
        let (ask, _) = case.start("act");
        let (ask, _) = asked(&case.yes(&ask));
        assert_eq!(case.yes(&ask).last().unwrap()["type"], "failed", "{args:?}");
    }
    let (args, model) = (&[EDITOR_BAR][..], LOCAL);
    let mut one = case(args, model, None, Vec::new(), Vec::new());
    assert!(one.start("act").1.contains("at most one edit"));
}

#[test]
fn a_covered_window_without_controls_or_text_ends_the_task() {
    for (args, model) in ACTS.into_iter().filter(|(args, _)| covered(args)) {
        for found in [Err(UNREADABLE), Ok("Controls")] {
            let mut case = case(args, model, None, vec![read_notes()], vec![found]);
            let (ask, _) = case.start("act");
            let (ask, _) = asked(&case.yes(&ask));
            let trace = case.yes(&ask);
            assert_eq!(trace.last().unwrap()["reason"], UNREADABLE, "{args:?} {trace:?}");
            assert!(case.engine.task.is_none());
            // Nothing takes its place, such as the real mouse or a picture.
            assert_eq!(case.calls(), ["background", "list", "read"]);
            assert_eq!(case.engine.scripted.take().unwrap().sent.len(), 1);
        }
    }
}

#[test]
fn a_failed_check_after_an_input_never_sends_it_again() {
    for (args, model) in ACTS.into_iter().filter(|(args, _)| covered(args)) {
        let mut case = case(
            args,
            model,
            None,
            vec![read_notes(), click(1)],
            vec![Ok(FORM), Ok("Clicked"), Err(UNREADABLE)],
        );
        let (mut ask, _) = case.start("act");
        for _ in 0..3 {
            (ask, _) = asked(&case.yes(&ask));
        }
        let trace = case.yes(&ask);
        assert_eq!(trace.last().unwrap()["type"], "failed", "{args:?} {trace:?}");
        assert_eq!(case.calls().iter().filter(|call| *call == "click").count(), 1);
    }
}

#[test]
fn after_an_app_that_gives_no_answer_the_model_looks_first() {
    for (args, model) in ACTS.into_iter().filter(|(args, _)| !covered(args)) {
        let mut case = case(
            args,
            model,
            None,
            vec![read_notes(), click(1), finish()],
            vec![Ok(FORM), Err(UNANSWERED), Ok(LATER)],
        );
        let (mut ask, mut question) = case.start("act");
        for _ in 0..3 {
            (ask, question) = asked(&case.yes(&ask));
        }
        // It is asked for a new read, before the model gets another turn.
        assert!(question.starts_with("Read the "), "{args:?} {question}");
        assert_eq!(case.engine.scripted.as_ref().unwrap().sent.len(), 2);
        assert_eq!(case.yes(&ask).last().unwrap()["type"], "done", "{args:?}");
        let sent = case.engine.scripted.take().unwrap().sent;
        assert!(sent[2].wire.contains("did not answer about this control"));
        let calls = desktop_calls(&case, "click");
        assert_eq!(calls, 1, "{args:?}");
    }
}

fn desktop_calls(case: &Case, kind: &str) -> usize {
    case.calls().iter().filter(|call| *call == kind).count()
}

#[test]
fn a_window_behind_another_is_asked_for_in_the_same_words() {
    for (args, model) in ACTS.into_iter().filter(|(args, _)| !covered(args)) {
        let mut case = case(
            args,
            model,
            None,
            vec![read_notes(), finish()],
            vec![Err(BEHIND), Ok(FORM)],
        );
        let (ask, _) = case.start("act");
        let (ask, _) = asked(&case.yes(&ask));
        let (ask, question) = asked(&case.yes(&ask));
        for part in ["Bring its window forward", "no picture", NAMED] {
            assert!(question.contains(part), "{args:?} {part}: {question}");
        }
        let last = case.yes(&ask);
        assert_eq!(last.last().unwrap()["type"], "done", "{args:?} {last:?}");
        assert!(case.engine.scripted.take().unwrap().sent[1].wire.contains("Delete all"));
    }
}

#[test]
fn a_no_a_pause_a_stop_or_private_mode_keeps_the_text_here() {
    for (args, model) in ACTS {
        for control in ["no", "stop", "private_mode", "pause", "hands"] {
            let mut case = case(args, model, None, vec![read_notes()], Vec::new());
            let (first, _) = case.start("act");
            let (asking, _) = asked(&case.yes(&first));
            match control {
                "no" => drop(case.send(json!({"type":"answer","id":asking["id"],"allow":false}))),
                "private_mode" => drop(case.send(json!({"type":control,"on":true}))),
                "hands" => case.engine.pause_for_input(),
                _ => drop(case.send(json!({"type":control}))),
            }
            case.events.take();
            // The old question is void, whatever ended it.
            assert!(case.yes(&asking).iter().all(|event| event["type"] != "confirm"));
            let paused = matches!(control, "pause" | "hands");
            assert_eq!(case.engine.task.is_some(), paused, "{args:?} {control}");
            if paused {
                let (again, question) = asked(&case.send(json!({"type":"resume"})));
                assert!(again["id"] != asking["id"] && question.contains(NAMED), "{question}");
            }
            assert!(case.calls().is_empty());
            assert_eq!(case.engine.scripted.take().unwrap().sent.len(), 1);
        }
    }
}

#[test]
fn private_mode_keeps_every_list_to_its_app() {
    for (args, model) in ACTS {
        for bad in [
            json!({"action":{"version":1,"kind":"read","app":"Mail"}}),
            json!({"action":{"version":1,"kind":"list_apps"}}),
            json!({"action":{"version":1,"kind":"open","app":"Mail"}}),
        ] {
            let mut case = case(args, model, Some("Notes"), vec![bad.clone()], Vec::new());
            let (ask, _) = case.start("act");
            let trace = case.yes(&ask);
            assert_eq!(trace.last().unwrap()["type"], "failed", "{args:?} {bad}");
            assert!(case.calls().is_empty() && !json!(trace).to_string().contains("Mail"));
        }
        // The session does not rely on the planner for it.
        let engine = case(args, model, Some("Notes"), Vec::new(), Vec::new()).engine;
        let view = |app: &str, view: &str| json!({"version":1,"kind":"read","app":app,"view":view});
        assert!(engine.within_scope(&view("Notes", "tree")), "{args:?}");
        for other in [view("Mail", "tree"), view("Notes", "image"), view("Notes", "both")] {
            assert!(!engine.within_scope(&other), "{args:?} {other}");
        }
        let mut full = view("Notes", "tree");
        full["full"] = json!(true);
        assert!(!engine.within_scope(&full));
        assert!(engine.within_scope(&click(1)["action"]));
        let mut elsewhere = click(1);
        elsewhere["action"]["app"] = json!("Mail");
        assert!(!engine.within_scope(&elsewhere["action"]));
    }
}

#[test]
fn keys_in_a_window_are_gone_before_its_text_leaves() {
    let key = format!("sk-{}", "a1B2".repeat(8));
    let form: &'static str = format!("Controls\n1 text field \"{key}\" [0,0,9,9], value \"{key}\"").leak();
    for (args, model) in ACTS {
        let mut case = case(args, model, None, vec![read_notes(), finish()], vec![Ok(form)]);
        let (ask, _) = case.start("act");
        let (ask, _) = asked(&case.yes(&ask));
        assert_eq!(case.yes(&ask).last().unwrap()["type"], "done");
        let sent = case.engine.scripted.take().unwrap().sent;
        assert!(
            sent[1].wire.contains("text field") && !sent[1].wire.contains(&key),
            "{args:?}"
        );
    }
}

/// With pixels only, no question of any worker promises names or values of
/// controls, and each says what goes instead.
#[test]
fn no_question_speaks_of_controls_with_visible_pixels_only() {
    const SEEN: &str = "only the text recognized in its picture on this PC";
    const LINE: &str = "Controls\n1 line \"Save\" [20,20,80,30]";
    let mut asked_with = 0;
    for (args, model) in ACTS.into_iter().filter(|(args, _)| !covered(args)) {
        let mut case = case(
            args,
            model,
            None,
            vec![read_notes(), click(1), finish()],
            vec![Ok(LINE), Ok("Clicked"), Ok(LINE)],
        );
        case.engine.door = crate::accessibility::Door::Closed;
        let (first, question) = case.start("act");
        let (read, reading) = asked(&case.yes(&first));
        let (press, pressing) = asked(&case.yes(&read));
        let (check, checking) = asked(&case.yes(&press));
        assert!(pressing.contains("line \"Save\""), "{pressing}");
        for question in [question, reading, checking] {
            assert!(
                question.contains(SEEN) && question.contains("No pictures."),
                "{args:?} {question}"
            );
            assert!(
                !question.contains("control") && !question.contains("Password fields"),
                "{args:?} {question}"
            );
            asked_with += 1;
        }
        assert_eq!(case.yes(&check).last().unwrap()["type"], "done");
    }
    assert!(asked_with >= 9);
    // A suggestion only, a follow-up and a window that has to come forward.
    let mut case = case(&["--local-preview"], LOCAL, None, vec![], vec![]);
    case.engine.door = crate::accessibility::Door::Closed;
    let (_, question) = case.start("guide");
    assert!(question.contains(SEEN) && !question.contains("control"), "{question}");
    assert!(case
        .engine
        .list_sharing()
        .is_some_and(|text| text.contains(SEEN) && !text.contains("control")));
}

#[test]
fn a_guide_reads_a_list_for_each_step_and_sends_no_input() {
    let step = json!({"app":"Notes","step":{"title":"Click Delete all","element":2}});
    for (args, model) in [
        (&["--local-preview"][..], LOCAL),
        (&[TEXT_HANDOFF], LOCAL),
        (&["--cloud-bar", GUIDE, CONTROLS], CHAT),
        (&["--cloud-handoff", GUIDE, CONTROLS], CHAT),
    ] {
        let mut case = case(args, model, None, vec![read_notes(), step.clone()], vec![Ok(FORM)]);
        let (ask, question) = case.start("guide");
        assert!(question.contains(NAMED) && question.contains("No input."), "{question}");
        assert!(!question.contains("caption"), "{question}");
        let (ask, question) = asked(&case.yes(&ask));
        assert!(question.contains(NAMED), "{question}");
        let trace = case.yes(&ask);
        assert_eq!(trace.last().unwrap()["title"], "Click Delete all", "{args:?} {trace:?}");
        assert!(trace.iter().all(|event| event["type"] != "confirm"));
        assert_eq!(case.calls(), ["list", "read"]);
        let sent = case.engine.scripted.take().unwrap().sent;
        assert!(sent[1].wire.contains("Delete all"));
    }
}

#[test]
fn a_follow_up_says_again_what_the_model_reads() {
    for (args, model) in [(&["--local-act"][..], LOCAL), (&[MULTI_EDITOR_BAR], LOCAL)] {
        let mut case = case(args, model, None, vec![finish()], Vec::new());
        case.engine.invocation = config(args, model);
        let mut choose = json!({"dir":"command","type":"set_mode","mode":"act"});
        if covered(args) {
            choose["background"] = json!(true);
        }
        case.engine.accept(choose, &Arc::new(AtomicBool::new(false)));
        let trace = case.send(json!({"type":"follow_up","text":"And now?","ui":["confirm_picture"],
            "previous_request":"Save the note","previous_summary":"Saved"}));
        let (ask, question) = asked(&trace);
        assert!(
            question.contains("previous request and summary") && question.contains(NAMED),
            "{question}"
        );
        assert_eq!(
            question.contains("even if the window is covered"),
            covered(args),
            "{question}"
        );
        assert!(
            !question.contains("image") && !question.contains("caption"),
            "{question}"
        );
        assert_eq!(case.yes(&ask).last().unwrap()["type"], "done");
    }
}

#[test]
fn only_a_worker_for_text_starts_with_lists() {
    let starts = |args: &[&str], model: &str| {
        let launch = config(args, model);
        let emit = |_: String| panic!("no event before a command");
        if args.contains(&TEXT_HANDOFF) {
            Backend::start_text_handoff(&launch, emit, || {}).is_ok()
        } else if args.iter().any(|arg| arg.contains("handoff")) {
            Backend::start_visual_handoff(&launch, emit, || {}).is_ok()
        } else {
            Backend::start_scoped(&launch, emit, || {}, None, Some(Arc::new(|_| false))).is_ok()
        }
    };
    for good in [
        &[LISTS, "--local-act"][..],
        &[KEEP_ON, LISTS, "--local-act"],
        &[LISTS, "--local-preview"],
        &[LISTS, "--local-dry"],
        &[LISTS, "--private-text", "Notes"],
        &[LISTS, "--private-guide", "Notes"],
        &[LISTS, MULTI_EDITOR_BAR],
        &[LISTS, HANDOFF],
        &[LISTS, TEXT_HANDOFF],
        &[LISTS, TEXT_HANDOFF, "Notes"],
    ] {
        assert!(starts(good, LOCAL), "{good:?}");
    }
    for bad in [
        &["--local-act", LISTS][..],
        &[LISTS, LISTS, "--local-act"],
        &[LISTS, KEEP_ON, "--local-act"],
        &[LISTS, "--local-visual"],
        &[LISTS, "--private-visual", "Notes"],
        &[LISTS],
    ] {
        assert!(!starts(bad, LOCAL), "{bad:?}");
    }
    assert!(starts(&["--cloud-bar", CONTROLS], CHAT) && !starts(&[LISTS, "--cloud-bar"], CHAT));
    for bad in [
        &["--cloud-bar", CONTROLS, PICTURES][..],
        &["--cloud-bar", PICTURES, CONTROLS],
        &["--local-act", CONTROLS],
    ] {
        assert!(
            !starts(bad, if bad[0] == "--local-act" { LOCAL } else { CHAT }),
            "{bad:?}"
        );
    }
}
