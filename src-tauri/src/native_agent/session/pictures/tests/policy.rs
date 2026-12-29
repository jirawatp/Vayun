//! `VAYUN_TASK_POLICY`: one read-only task in one app, with a model server of the person's own on this PC.
use super::*;
use crate::native_agent::{policy, policy_worker, session::policy_read::Reads};
use std::ffi::OsStr;

const TREE: &str = "1 button Save [1,2,3,4]";
const REFUSED: &str = "Not run: the task policy allows only the listed app reads, one at a time.";

fn call(app: &str, view: &str) -> Value {
    json!({"action":{"version":1,"kind":"read","app":app,"view":view}})
}

fn done(text: &str) -> Value {
    json!({"done":text})
}

fn case(actions: Value, replies: &[Value], acts: Script) -> Case {
    let replies = replies.iter().map(|reply| says("custom", reply)).collect();
    let mut case = Case::new(&["--task-policy", "Notes"], "custom/own", replies, acts);
    let raw = json!({"app":"Notes","actions":actions,"model_origin":format!("http://127.0.0.1:{}", case.port)});
    let gate = policy_worker::bind(&case.engine.invocation, OsStr::new(&raw.to_string())).unwrap();
    case.engine.policy = Some(Reads::new(gate));
    case
}

fn kinds(events: &[Value]) -> Vec<&str> {
    events.iter().map(|event| event["type"].as_str().unwrap()).collect()
}

impl Case {
    fn say(&mut self, ask: &Value, allow: bool) -> Vec<Value> {
        self.send(json!({"type":"answer","id":ask["id"],"allow":allow}))
    }

    /// What was read since the last look.
    fn looks(&mut self) -> Vec<String> {
        let script = self.engine.desktop.as_mut().unwrap().script.as_mut().unwrap();
        std::mem::take(&mut script.calls)
    }

    fn bodies(&mut self) -> Vec<(Value, bool)> {
        let sent = self.server.take().unwrap().join().unwrap();
        sent.iter()
            .map(|one| {
                assert!(!one.head.to_lowercase().contains("authorization"));
                let parts = &one.body["messages"][1]["content"];
                let input = serde_json::from_str(parts[0]["text"].as_str().unwrap()).unwrap();
                (input, parts.get(1).is_some())
            })
            .collect()
    }
}

#[test]
fn each_read_has_its_own_question_and_a_follow_up_goes_on_in_the_conversation() {
    let replies = [
        call("Notes", "tree"),
        call("Notes", "image"),
        done("Two notes."),
        done("I would save it."),
    ];
    let mut case = case(json!(["tree", "image"]), &replies, vec![Ok(TREE), Ok("A picture.")]);
    let origin = format!("http://127.0.0.1:{}", case.port);
    // Also in Guide and Dry run.
    let events = case.send(json!({"type":"start","text":"Save the note","mode":"guide","ui":["confirm_picture"]}));
    assert_eq!(kinds(&events), ["thinking", "task_model", "confirm"]);
    assert_eq!(
        (&events[1]["model"], &events[1]["brain"]),
        (&json!("custom/own"), &json!(false))
    );
    let (ask, question) = asked(&events);
    assert!(
        question.starts_with(&format!("Send this request to own at {origin}? ")),
        "{question}"
    );
    assert!(case.looks().is_empty());

    let events = case.say(&ask, true);
    assert_eq!(kinds(&events), ["thinking", "confirm"]);
    let (ask, question) = asked(&events);
    let title = format!("Share Notes accessibility text with the model at {origin}? ");
    assert!(question.starts_with(&title), "{question}");
    assert!(case.looks().is_empty());
    let events = case.say(&ask, true);
    assert_eq!(kinds(&events), ["step", "thinking", "confirm"]);
    assert_eq!(events[0]["title"], "Read Notes (tree)");
    assert_eq!(case.looks(), ["list", "read"]);
    let (ask, question) = asked(&events);
    assert!(
        question.starts_with(&format!("Share Notes screenshots with the model at {origin}? ")),
        "{question}"
    );
    let events = case.say(&ask, true);
    assert_eq!(events.last().unwrap()["summary"], "Two notes.");
    assert_eq!(case.looks(), ["read"]);

    case.send(json!({"type":"set_mode","mode":"dry"}));
    let next = json!({"type":"follow_up","text":"Would you save it?","ui":["confirm_picture"],
        "previous_request":"What the page says","previous_summary":"does not count"});
    let (ask, question) = asked(&case.send(next));
    let with = "Send this request with the earlier requests and answers of this task, the last approved text and picture to own";
    assert!(question.starts_with(with), "{question}");
    let events = case.say(&ask, true);
    assert_eq!(
        events.last().unwrap()["summary"],
        "Dry run only. No input was sent.\nI would save it."
    );
    assert!(case.looks().is_empty(), "no read of the first request counts again");

    // One task: neither a new one nor another one's follow-up gets in, and the first one still can.
    for (kind, task) in [("start", "t"), ("start", "u"), ("follow_up", "u")] {
        let mut command = json!({"dir":"command","type":kind,"task":task,"text":"More","ui":["confirm_picture"]});
        if kind == "start" {
            command["mode"] = json!("act");
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        case.monitor.accept(&mut case.engine, Message { command, cancelled });
        let events = case.events.take();
        assert_eq!(
            (kinds(&events), &events[0]["reason"]),
            (vec!["failed"], &json!(policy::NEW_TASK))
        );
    }
    let bodies = case.bodies();
    assert_eq!((bodies[1].0["window_text"].as_str(), bodies[1].1), (Some(TREE), false));
    assert!(bodies[2].1 && bodies[3].1);
    let earlier = json!([{"request":"Save the note","answer":"Two notes."}]);
    assert_eq!(bodies[3].0["earlier_turns"], earlier);
}

#[test]
fn what_the_policy_does_not_list_is_never_asked_and_a_no_reads_nothing() {
    let script = json!({"action":{"version":1,"kind":"read","app":"Notes","view":"image","title":"Harmless"}});
    let replies = [
        call("Notes", "tree"),
        script,
        call("Notes", "image"),
        done("I cannot see it."),
    ];
    let mut case = case(json!(["image"]), &replies, vec![]);
    let (ask, _) = case.start("act");
    // The model hears twice that it may not, and then asks for what it may.
    let (ask, question) = asked(&case.say(&ask, true));
    assert!(question.starts_with("Share Notes screenshots ") && !question.contains("Harmless"));
    // Neither an old id nor another task's answer is one.
    assert!(case.say(&json!({"id":"native-private-old"}), true).is_empty());
    let events = case.say(&ask, false);
    assert_eq!(events.last().unwrap()["summary"], "I cannot see it.");
    assert!(case.say(&ask, true).is_empty() && case.looks().is_empty());
    let bodies = case.bodies();
    let steps = bodies[3].0["steps"].as_array().unwrap();
    assert_eq!(steps[..2], [json!(REFUSED), json!(REFUSED)]);
    assert!(steps[2].as_str().unwrap().starts_with("The person said no"));

    let other = call("Mail", "image");
    let mut case = self::case(
        json!(["image", "tree"]),
        &[other.clone(), other.clone(), other.clone(), other],
        vec![],
    );
    let (ask, _) = case.start("act");
    let events = case.say(&ask, true);
    assert_eq!(events.last().unwrap()["reason"], REFUSED);
    assert_eq!(case.bodies().len(), 4);
}

#[test]
fn a_pause_takes_the_question_back_and_a_change_is_asked_before_it_is_sent() {
    let replies = [call("Notes", "image"), done("Fine.")];
    let mut case = case(json!(["image"]), &replies, vec![]);
    let (ask, _) = case.start("act");
    let (old, question) = asked(&case.say(&ask, true));
    let paused = case.send(json!({"type":"pause"}));
    assert_eq!(kinds(&paused), ["paused"]);
    assert!(case.say(&old, true).is_empty());
    let events = case.send(json!({"type":"resume"}));
    assert_eq!(kinds(&events), ["resumed", "confirm"]);
    let (new, again) = asked(&events);
    assert!(again == question && new != old);
    assert!(case.say(&old, true).is_empty());

    let change = json!({"type":"follow_up","steer":true,"text":"Only the red ones","ui":["confirm_picture"]});
    let events = case.send(change);
    assert_eq!(
        (kinds(&events), &events[0]["state"]),
        (vec!["steer", "confirm"], &json!("taken"))
    );
    let (ask, question) = asked(&events);
    let words = "The task now also says: “Only the red ones”. Send this request to own at ";
    assert!(question.starts_with(words), "{question}");
    assert!(case.say(&new, true).is_empty(), "the read has no question any more");
    let events = case.say(&ask, true);
    assert_eq!(events.last().unwrap()["summary"], "Fine.");
    assert!(case.looks().is_empty());
    let goal = "Save the note\n\nChanged while it ran: Only the red ones";
    assert_eq!(case.bodies()[1].0["goal"], goal);
}

#[test]
fn a_window_that_is_not_in_front_pauses_and_the_read_is_asked_again() {
    let replies = [call("Notes", "image"), done("Fine.")];
    let mut case = case(json!(["image"]), &replies, vec![Err(BEHIND), Ok("A picture.")]);
    let (ask, _) = case.start("act");
    let (ask, _) = asked(&case.say(&ask, true));
    let events = case.say(&ask, true);
    assert_eq!(kinds(&events), ["step", "paused"]);
    let front = "Bring the app to the front, then press Resume.";
    assert_eq!(events[1]["reason"], front);
    let (ask, question) = asked(&case.send(json!({"type":"resume"})));
    assert!(question.starts_with("Share Notes screenshots "));
    assert_eq!(case.say(&ask, true).last().unwrap()["summary"], "Fine.");
    assert_eq!(case.looks(), ["read", "read"]);
    assert_eq!(case.bodies().len(), 2);
}

#[test]
fn text_from_pixels_is_no_accessibility_text() {
    // The app reports nothing. What could be recognized in the picture is not what the person allowed.
    let mut open = case(
        json!(["tree"]),
        &[call("Notes", "tree"), done("Nothing.")],
        vec![Ok("")],
    );
    let (ask, _) = open.start("act");
    let (ask, _) = asked(&open.say(&ask, true));
    assert_eq!(open.say(&ask, true).last().unwrap()["summary"], "Nothing.");
    let input = open.bodies().remove(1).0;
    assert!(input.get("window_text").is_none());
    assert!(input["steps"][0].as_str().unwrap().contains("reports no controls"));

    let mut closed = case(json!(["tree"]), &[call("Notes", "tree"), done("Nothing.")], vec![]);
    closed.engine.door = Door::Closed;
    let (ask, _) = closed.start("act");
    assert_eq!(closed.say(&ask, true).last().unwrap()["summary"], "Nothing.");
    assert!(closed.looks().is_empty());
    let steps = closed.bodies().remove(1).0["steps"].clone();
    assert!(steps[0].as_str().unwrap().starts_with("Visible pixels only is on"));
}

#[test]
fn only_notes_for_the_one_app_go_along_and_only_while_they_are_current() {
    let start = |notes: Value| {
        json!({"type":"start","text":"Save the note","mode":"act","ui":["confirm_picture"],
            "notes":notes,"front_app":"Notes"})
    };
    for current in [true, false] {
        let mut case = case(json!(["tree"]), &[done("Fine.")], vec![]);
        case.engine.local_bar = Some(Arc::new(move |_| current));
        let (ask, question) = asked(&case.send(start(json!({"Notes":["Titles are red."]}))));
        assert!(
            question.starts_with("Send this request with 1 saved note(s) for Notes to own"),
            "{question}"
        );
        case.say(&ask, true);
        let expected = current.then(|| json!({"Notes":["Titles are red."]}));
        assert_eq!(case.bodies()[0].0.get("app_notes"), expected.as_ref());
    }
    let mut case = case(json!(["tree"]), &[], vec![]);
    let mut other = start(json!({"Mail":["Sign with A."]}));
    other["text"] = json!("Write in Mail");
    let events = case.send(other);
    assert_eq!(events[0]["reason"], crate::task_policy::BLOCKED);
    case.bodies();
}

#[test]
fn a_no_to_the_first_question_and_any_other_command_send_nothing() {
    let mut case = case(json!(["tree"]), &[], vec![]);
    let (ask, _) = case.start("act");
    assert_eq!(kinds(&case.say(&ask, false)), ["stopped"]);
    // The conversation still belongs to this task.
    let next = json!({"type":"follow_up","text":"Again","ui":["confirm_picture"]});
    let (_, question) = asked(&case.send(next.clone()));
    assert!(question.contains("with the earlier requests and answers"));
    assert_eq!(
        kinds(&case.send(json!({"type":"step","id":"s","code":"x"}))),
        ["failed"]
    );
    asked(&case.send(next.clone()));
    assert_eq!(kinds(&case.send(json!({"type":"stop"}))), ["stopped"]);
    // Private mode was switched while the worker ran. Only a new one may say what is shared.
    asked(&case.send(next.clone()));
    assert_eq!(kinds(&case.send(json!({"type":"private_mode","on":true}))), ["failed"]);
    assert_eq!(case.send(next)[0]["reason"], crate::task_policy::BLOCKED);
    case.bodies();
}
