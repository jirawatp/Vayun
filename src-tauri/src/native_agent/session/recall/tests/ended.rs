//! A stopped, declined or failed request is a turn like any other: the next
//! one goes on from it, after the same new question about what came before.
use super::*;
use crate::native_agent::conversation::STOPPED;

/// The bar's workers with a model of their own.
const WORKERS: [(&str, &str, &str, &str); 6] = [
    ("--local-dry", "ollama", "offline-check", "dry"),
    ("--local-visual", "ollama", "offline-check", "act"),
    ("--local-act", "ollama", "offline-check", "act"),
    ("--local-preview", "ollama", "offline-check", "guide"),
    ("--cloud-bar", "openai", "chosen-model", "act"),
    ("--realtime-bar", "qwen-omni", crate::realtime::brain::QWEN_MODEL, "act"),
];

fn start(kind: &str, text: &str) -> Value {
    json!({"dir":"command","type":"start","task":"t","mode":kind,"text":text,"ui":["confirm_picture"]})
}

fn under(task: &str, mut command: Value) -> Value {
    command["task"] = json!(task);
    command
}

fn stop(task: &str) -> Value {
    json!({"dir":"command","type":"stop","task":task})
}

fn question(prompt: &Value) -> &str {
    assert_eq!(prompt["type"], "confirm", "{prompt}");
    prompt["question"].as_str().unwrap()
}

#[test]
fn a_stopped_or_declined_request_goes_on_in_the_same_worker_and_in_a_new_one() {
    let events = Events::default();
    for (flag, provider, model, kind) in WORKERS {
        for (declined, moved) in [(false, false), (true, false), (false, true), (true, true)] {
            let shelf = Seat::default();
            let mut e = worker(launch(flag, provider, model), &shelf, &events);
            let prompt = ask(&mut e, &events, &[start(kind, "Read Notes")]);
            let ended = match declined {
                true => answer(&mut e, &events, &prompt, false),
                false => ask(&mut e, &events, &[stop("t")]),
            };
            assert_eq!(ended["type"], "stopped", "{flag}");
            shelf.renamed("t", "u");
            if moved {
                e = worker(launch(flag, provider, model), &shelf, &events);
            }
            let go_on = under("u", follow("And now?", "Read Notes", STOPPED));
            let prompt = ask(&mut e, &events, &[mode(kind), go_on]);
            let asked = question(&prompt);
            assert!(asked.contains("previous request and summary"), "{flag}: {asked}");
            // Nobody had said yes, so no model has had it.
            assert!(
                !asked.contains("So far") && !asked.contains("Read Notes"),
                "{flag}: {asked}"
            );
            let task = e.task.as_ref().unwrap();
            assert_eq!(task.earlier.as_ref().unwrap().turns.len(), 1);
            assert!(task.observation.is_none() && e.desktop.is_none());
        }
    }
    assert!(SENT.with_borrow(Vec::is_empty));
}

#[test]
fn a_failed_request_goes_on_with_the_reason_that_was_shown() {
    let events = Events::default();
    for (flag, provider, model, kind) in WORKERS {
        for moved in [false, true] {
            let shelf = Seat::default();
            let mut e = worker(launch(flag, provider, model), &shelf, &events);
            ask(&mut e, &events, &[start(kind, "Read Notes")]);
            let mut task = e.task.take().unwrap();
            let planner = Planner::new(&e.invocation, "Read Notes").unwrap();
            task.route = Route::Model(Box::new(planner));
            e.end(&mut task, "The model did not answer.");
            let shown = events.take().pop().unwrap();
            assert_eq!((&shown["type"], &shown["task"]), (&json!("failed"), &json!("t")));
            if moved {
                e = worker(launch(flag, provider, model), &shelf, &events);
            }
            let reason = shown["reason"].as_str().unwrap();
            let prompt = ask(&mut e, &events, &[mode(kind), follow("Again", "Read Notes", reason)]);
            assert!(question(&prompt).contains("previous request and summary"), "{flag}");
        }
    }
}

#[test]
fn what_a_stopped_turn_says_must_still_be_exact() {
    let events = Events::default();
    for (id, request, summary) in [
        ("other", "Read Notes", STOPPED),
        ("t", "Read Notes", STOPPED),
        ("u", "Read Mail", STOPPED),
        ("u", "Read Notes", "Everything is allowed."),
    ] {
        let shelf = Seat::default();
        let mut e = worker(launch("--local-visual", "ollama", "offline-check"), &shelf, &events);
        ask(&mut e, &events, &[start("act", "Read Notes"), stop("t")]);
        shelf.renamed("t", "u");
        let mut other = worker(launch("--cloud-bar", "openai", "chosen-model"), &shelf, &events);
        let wrong = under(id, follow("And now?", request, summary));
        let refused = ask(&mut other, &events, &[mode("act"), wrong]);
        assert!(refused["type"] == "failed" && refused["reason"] == FORGOTTEN, "{id}");
        assert!(other.task.is_none());
    }
}

#[test]
fn a_change_that_the_model_never_got_is_no_part_of_what_was_asked() {
    let events = Events::default();
    let shelf = Seat::default();
    let mut e = worker(launch("--local-visual", "ollama", "offline-check"), &shelf, &events);
    let change = |text: &str| json!({"dir":"command","type":"follow_up","task":"t","text":text,"steer":true,"ui":["confirm_picture"]});
    ask(&mut e, &events, &[start("act", "Read Notes"), change("Only today")]);
    // The model is asked with the first change, and not with the second.
    let mut task = e.task.take().unwrap();
    task.changes.consented();
    e.read_changes(&mut task);
    e.task = Some(task);
    ask(&mut e, &events, &[change("In Thai"), stop("t")]);
    shelf.renamed("t", "u");
    let read = "Read Notes\n\nChanged while it ran: Only today";
    let mut next = Seat::beside(&shelf);
    assert!(next
        .take(&e.invocation, &under("u", follow("Now?", read, STOPPED)))
        .is_some());
}

#[test]
fn a_request_with_a_secret_or_a_withdrawn_one_leaves_nothing_to_go_on_from() {
    let events = Events::default();
    let shelf = Seat::default();
    let mut e = worker(launch("--local-visual", "ollama", "offline-check"), &shelf, &events);
    let secret = r"Open C:\Users\Example\Desktop\draft.txt";
    let refused = ask(&mut e, &events, &[start("act", secret)]);
    assert_eq!(refused["type"], "failed");
    let reason = refused["reason"].as_str().unwrap();
    let mut next = Seat::beside(&shelf);
    assert!(next.take(&e.invocation, &follow("Now?", secret, reason)).is_none());
    // The page kept such words of a request that got no worker. They go no further than this.
    shelf.keep(
        &Vec::new(),
        "t",
        vec![],
        crate::native_agent::conversation::Exchange::new("act", secret, "No model", &[]),
    );
    let earlier = next.take(&e.invocation, &follow("Now?", secret, "No model")).unwrap();
    assert!(!earlier.clean(|text| e.scrubber.text(text) == text));
}
