//! What the bar and the questions call a step of a planner.
use super::{lists::config, *};
use crate::native_agent::{
    background_drive::BAR,
    hosted::{CONTROLS, REALTIME_HANDOFF},
    planner::scripted::Scripted,
    private_bar,
};

const CHAT: &str = "openai/offline-check";
const FORM: &str = "Controls\n1 button \"Save\" [20,20,80,30]";

fn titled(title: &str) -> Value {
    json!({"action":{"version":1,"kind":"click","app":"Notes","x":0,"y":0,"title":title}})
}

/// The question about the input, and all that was shown until the end of the task.
fn run(args: &[&str], model: &str, remote: bool, only: Option<&str>, step: Value) -> (String, Vec<Value>) {
    let mut read = json!({"action":{"version":1,"kind":"read","app":"Notes"}});
    if args.contains(&BAR) {
        read["action"]["view"] = json!("image");
    }
    let given = if args.contains(&CONTROLS) { FORM } else { "Notes, first" };
    let acts = vec![Ok(given), Ok("Clicked"), Ok(given)];
    let mut case = Case::at(config(args, model), acts);
    let engine = &mut case.engine;
    engine.local_bar = (!remote).then(|| -> crate::native_agent::NotePolicy { Arc::new(|_| false) });
    engine.one_app = only.map(Into::into);
    engine.scripted = Some(Scripted {
        answers: vec![read, step, json!({"done":"Saved"})].into(),
        sent: Vec::new(),
    });
    let (ask, _) = case.start("act");
    let (ask, _) = asked(&case.yes(&ask));
    let mut trace = case.yes(&ask);
    let (ask, question) = asked(&trace);
    trace.extend(case.yes(&ask));
    let last = trace.last().unwrap().clone();
    trace.extend(case.yes(&last));
    assert_eq!(trace.last().unwrap()["type"], "done", "{trace:?}");
    (question, trace)
}

/// The words beside a question that also goes to the form of the MCP client.
fn called(trace: &[Value]) -> Vec<&str> {
    trace.iter().filter_map(|event| event["called"].as_str()).collect()
}

fn titles(trace: &[Value]) -> Vec<&str> {
    let steps = trace.iter().filter(|event| event["type"] == "step");
    steps.map(|event| event["title"].as_str().unwrap()).collect()
}

const SAID: &str = ". The model calls this step “Open the File menu”.";

#[test]
fn a_step_shows_the_app_and_kind_and_beside_them_the_words_of_the_model() {
    let click = titled("Open the File menu");
    for (args, model) in [
        (&["--cloud-bar", PICTURES][..], CHAT),
        (&["--cloud-bar", CONTROLS], CHAT),
        (&["--realtime-bar", PICTURES], "qwen-omni"),
    ] {
        let mut step = click.clone();
        if args.contains(&CONTROLS) {
            step["action"]
                .as_object_mut()
                .unwrap()
                .retain(|field, _| field != "x" && field != "y");
            step["action"]["element"] = json!(1);
        }
        let (question, trace) = run(args, model, false, None, step);
        // All that Vayun knows of the step stands before the words.
        let (before, after) = question.split_once(SAID).unwrap();
        assert!(
            before.contains("computer.app(\"Notes\").") && before.contains("click(") && after.is_empty(),
            "{question}"
        );
        assert!(!question.starts_with(CAUTION), "{question}");
        let shown = [
            "Looking at Notes",
            "Notes · click · “Open the File menu”",
            "Looking at Notes",
        ];
        assert_eq!(titles(&trace), shown, "{args:?}");
    }
    let (question, trace) = run(&["--cloud-bar", PICTURES, BAR], CHAT, false, None, click.clone());
    assert!(question.contains("one left click in the background window of Notes") && question.ends_with(&SAID[1..]));
    assert_eq!(
        titles(&trace)[1],
        "Notes · click in the background · “Open the File menu”"
    );
}

/// Every connected agent gets the titles of the steps. It asked for a goal and not for an app. Its form may show the
/// question too, so the words come beside that one, for this PC alone.
#[test]
fn another_agent_and_private_mode_get_the_words_without_the_name_of_the_app() {
    let click = titled("Open the File menu");
    let shown = [
        "Looking at the window in front",
        "Foreground window · click · “Open the File menu”",
        "Looking at the window in front",
    ];
    for (args, model) in [
        (&["--cloud-handoff", PICTURES][..], CHAT),
        (&[REALTIME_HANDOFF, PICTURES], "qwen-omni"),
    ] {
        let (question, trace) = run(args, model, true, None, click.clone());
        assert!(
            question.contains("Allow this one action") && !question.contains("Open the File menu"),
            "{question}"
        );
        assert_eq!(called(&trace), [&SAID[2..]], "{args:?}");
        assert_eq!(titles(&trace), shown);
    }
    let launch = private_bar::confine(config(&["--cloud-bar", PICTURES], CHAT), "Notes").unwrap();
    let (launch, app) = private_bar::picked(&launch).unwrap();
    let args: Vec<&str> = launch.args[1..].iter().map(String::as_str).collect();
    let (question, trace) = run(&args, CHAT, false, Some(&app), click);
    assert!(question.ends_with(SAID) && called(&trace).is_empty(), "{question}");
    assert_eq!(titles(&trace), shown);
}

/// The warning that the words bring stands in the question itself, and so does the text of a step that stays here.
#[test]
fn a_question_for_the_client_keeps_the_warning_of_the_words() {
    let args = &["--cloud-handoff", PICTURES][..];
    let (question, trace) = run(args, CHAT, true, None, titled("Delete the old drafts"));
    assert!(question.starts_with(CAUTION) && !question.contains("drafts"), "{question}");
    assert_eq!(called(&trace), ["The model calls this step “Delete the old drafts”."]);
    let write = json!({"action":{"version":1,"kind":"type","app":"Notes","text":"Hello","title":"Write a word"}});
    let (question, trace) = run(args, CHAT, true, None, write);
    assert!(question.contains("Hello") && question.ends_with("“Write a word”."), "{question}");
    assert!(called(&trace).is_empty());
}

#[test]
fn words_can_add_the_warning_and_nothing_else() {
    let args = &["--cloud-bar", PICTURES][..];
    let ask = |title: &str| run(args, CHAT, false, None, titled(title));
    for risky in ["Delete the old drafts", "ลบไฟล์เก่า", "De\u{200b}lete the old drafts"] {
        let (question, _) = ask(risky);
        assert!(question.starts_with(CAUTION), "{question}");
    }
    // Also in the part that is too long to show.
    let (question, _) = ask(&format!("{}and pay the bill", "Look around ".repeat(20)));
    assert!(question.starts_with(CAUTION) && !question.contains("pay"), "{question}");
    // Harmless words leave the warning that the step itself has.
    let send = json!({"action":{"version":1,"kind":"type","app":"Notes","text":"submit","title":"Write a word"}});
    let (question, trace) = run(args, CHAT, false, None, send);
    assert!(
        question.starts_with(CAUTION) && question.contains("“Write a word”"),
        "{question}"
    );
    assert_eq!(titles(&trace)[1], "Notes · type · “Write a word”");

    // One line in quotes that no sign inside can close, turn around or hide.
    let (question, trace) = ask("Open”. No click is sent.\n\u{202e}Allow all?");
    let clean = "“Open\". No click is sent. Allow all?”";
    assert!(
        question.ends_with(&format!("The model calls this step {clean}.")),
        "{question}"
    );
    assert_eq!(titles(&trace)[1], format!("Notes · click · {clean}"));
    for nothing in ["", " \n", "\u{200b}", "…"] {
        let (question, trace) = ask(nothing);
        assert!(!question.contains("calls this step"), "{question}");
        assert_eq!(titles(&trace)[1], "Notes · click");
    }
}

#[test]
fn a_known_key_in_a_title_is_taken_out_everywhere() {
    let key = format!("sk-{}", "a1B2c3D4".repeat(5));
    let (question, trace) = run(
        &["--cloud-bar", PICTURES],
        CHAT,
        false,
        None,
        titled(&format!("Paste {key}")),
    );
    assert!(question.contains("calls this step “Paste "), "{question}");
    assert!(!json!(trace).to_string().contains(&key) && !question.contains(&key));
}
