//! The timing log of whole tasks: what each one leaves, and that no word of the task or its windows is in it.
use super::*;
use tempfile::TempDir;

/// The lines of each log in the folder, in no order.
fn logs(folder: &TempDir) -> Vec<Vec<Value>> {
    let files = std::fs::read_dir(folder.path()).unwrap();
    files
        .map(|file| {
            let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
            for words in [
                "Save", "note", "Note", "Title", "Delete", "Typed", "Clicked", "instead", "http", "custom",
            ] {
                assert!(!text.contains(words), "{words}: {text}");
            }
            text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
        })
        .collect()
}

fn log(folder: &TempDir) -> Vec<Value> {
    let mut logs = logs(folder);
    assert_eq!(logs.len(), 1);
    logs.remove(0)
}

fn kinds(log: &[Value]) -> Vec<&str> {
    log.iter().map(|line| line["event"].as_str().unwrap()).collect()
}

fn logged(folder: &TempDir, args: &[&str], model: &str, answers: Vec<Value>, acts: Script) -> Case {
    let mut case = case(args, model, None, answers, acts);
    case.engine.run_logs = Some(folder.path().into());
    case
}

#[test]
fn a_whole_task_is_timed_without_one_of_its_words() {
    let write = json!({"action":{"version":1,"kind":"type","app":"Notes","element":2,"text":"note"}});
    let (args, model) = (&[MULTI_EDITOR_BAR], LOCAL);
    let folder = tempfile::tempdir().unwrap();
    let mut case = logged(
        &folder,
        args,
        model,
        vec![read_notes(), write, finish()],
        vec![Ok(FORM), Ok("Typed"), Ok(LATER)],
    );
    let (mut ask, _) = case.start("act");
    for _ in 0..3 {
        (ask, _) = asked(&case.yes(&ask));
    }
    assert_eq!(case.yes(&ask).last().unwrap()["type"], "done");
    let log = log(&folder);
    assert_eq!(
        kinds(&log),
        [
            "task_received",
            "model_call_started",
            "model_call_ended",
            "tool_call",
            "model_call_started",
            "model_call_ended",
            "tool_call",
            "tool_call",
            "model_call_started",
            "model_call_ended",
            "run_ended",
        ]
    );
    assert_eq!(log[0]["query_len"], "Save the note".len());
    assert_eq!(log[0]["model"], "llama3.2");
    let calls: Vec<_> = log.iter().filter_map(|line| line["n"].as_u64()).collect();
    assert_eq!(calls, [1, 1, 2, 2, 3, 3]);
    let steps: Vec<_> = log.iter().filter_map(|line| line["name"].as_str()).collect();
    assert_eq!(steps, ["read", "type", "read"]);
    assert_eq!(log.last().unwrap()["result"], "answered");
    let times: Vec<_> = log.iter().map(|line| line["t_ms"].as_f64().unwrap()).collect();
    assert!(times.is_sorted(), "{times:?}");
    let timed = ["tool_call", "model_call_ended"];
    assert!(log
        .iter()
        .all(|line| line["ms"].is_f64() == timed.contains(&line["event"].as_str().unwrap())));
}

#[test]
fn a_pause_a_change_and_a_stop_are_in_the_log() {
    let folder = tempfile::tempdir().unwrap();
    let mut case = logged(
        &folder,
        &["--local-act"],
        LOCAL,
        vec![read_notes(), click(1)],
        vec![Ok(FORM)],
    );
    let (ask, _) = case.start("act");
    asked(&case.yes(&ask));
    case.send(json!({"type":"pause"}));
    asked(&case.send(json!({"type":"resume"})));
    case.engine.pause_for_input();
    case.events.take();
    let change = json!({"type":"follow_up","text":"Close it instead","steer":true,"ui":["confirm_picture"]});
    case.send(change);
    case.send(json!({"type":"stop"}));
    assert!(case.engine.task.is_none());
    let log = log(&folder);
    let after = |event: &str| log.iter().find(|line| line["event"] == event).unwrap();
    let by: Vec<_> = log.iter().filter_map(|line| line["by"].as_str()).collect();
    assert_eq!(by[..3], ["pause_button", "resume_button", "user_input"], "{log:?}");
    assert_eq!(after("steered")["text_len"], "Close it instead".len());
    assert_eq!(log.last().unwrap()["event"], "run_ended");
    assert_eq!(log.last().unwrap()["result"], "stopped");
    assert_eq!(kinds(&log).iter().filter(|kind| **kind == "run_ended").count(), 1);
    // Nothing was read, and the one request is counted.
    assert!(!kinds(&log).contains(&"tool_call"));
    assert_eq!(after("model_call_ended")["n"], 1);
}

#[test]
fn a_request_that_fails_is_timed_too() {
    let folder = tempfile::tempdir().unwrap();
    let replies = vec![(
        "500 Internal Server Error",
        r#"{"error":{"message":"Notes"}}"#.to_owned(),
    )];
    let mut case = Case::new(&["--cloud-bar", PICTURES], "custom/sees-all", replies, Vec::new());
    case.engine.run_logs = Some(folder.path().into());
    let (ask, _) = case.start("act");
    assert_eq!(case.yes(&ask).last().unwrap()["type"], "failed");
    let log = log(&folder);
    let model = log[0]["model"].as_str().unwrap();
    assert_eq!(model, "sees-all");
    assert_eq!(
        kinds(&log),
        ["task_received", "model_call_started", "model_call_ended", "run_ended"]
    );
    assert_eq!(log[3]["result"], "failed");
    case.sent();
}

#[test]
fn each_task_has_its_own_log_and_one_ends_with_its_worker() {
    let folder = tempfile::tempdir().unwrap();
    let mut case = logged(&folder, &["--local-act"], LOCAL, Vec::new(), Vec::new());
    case.start("act");
    case.send(json!({"type":"stop"}));
    case.start("act");
    drop(case);
    let logs = logs(&folder);
    assert_eq!(logs.len(), 2);
    for log in logs {
        assert_eq!(kinds(&log), ["task_received", "run_ended"]);
        assert_eq!(log[1]["result"], "stopped");
    }
}

#[test]
fn no_folder_no_log_and_none_for_what_had_none() {
    let folder = tempfile::tempdir().unwrap();
    // No test may write where the variable of its own process points.
    let mut case = case(&["--local-act"], LOCAL, None, vec![read_notes()], Vec::new());
    assert!(case.engine.run_logs.is_none());
    let (ask, _) = case.start("act");
    asked(&case.yes(&ask));
    drop(case);
    for (classic, fake) in [(true, false), (false, true), (false, false)] {
        let mut case = logged(&folder, &["--local-act"], LOCAL, Vec::new(), Vec::new());
        (case.engine.classic, case.engine.fake) = (classic, fake);
        let mut task = Task::new("t", "act", Route::PlannerConsent("Look".into(), None), None);
        case.engine.log_task(&mut task, "Look");
        drop(task);
        assert_eq!(logs(&folder).len(), usize::from(!classic && !fake));
    }
    // Drive has another agent's steps, and that agent has their times.
    let folder = tempfile::tempdir().unwrap();
    let mut case = Case::at(launch(&[], LOCAL, None), Vec::new());
    case.engine.run_logs = Some(folder.path().into());
    let trace = case.send(json!({"type":"drive","text":"Drive","mode":"act"}));
    assert!(case.engine.task.as_ref().unwrap().drive(), "{trace:?}");
    case.send(json!({"type":"finish","summary":"Done"}));
    assert!(logs(&folder).is_empty());
}
