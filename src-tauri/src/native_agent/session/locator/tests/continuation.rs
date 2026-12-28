//! A position is untrusted text context. It cannot serve as a desktop read
//! or authorize any input, even at the exact coordinates returned here.
use super::*;

const GOAL: &str = "Find Save as in Notes and explain it";

fn deliver(check: &mut Check, command: Value) {
    check.monitor.accept(
        &mut check.engine,
        Message {
            command,
            cancelled: check.token.clone(),
        },
    );
    let _ = check.monitor.timeout(&check.engine);
}

fn response(content: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"choices":[{"finish_reason":"stop",
        "message":{"role":"assistant","content":content.to_string()}}]}))
    .unwrap()
}

fn pending(stage: usize) -> Check {
    let mut check = Check::new();
    check.engine.planner_locator = true;
    check.engine.invocation.env[1].1 = "planner-fixture".into();
    check.engine.position_fixture = Some(|_, _| panic!("capture before explicit image approval"));
    let mut command = start();
    command["text"] = json!(GOAL);
    deliver(&mut check, command);
    let prompt = check.events.borrow().last().unwrap().clone();
    assert!(prompt["id"].as_str().unwrap().starts_with("native-visual-"));
    assert!(prompt["question"].as_str().unwrap().contains("ollama/planner-fixture"));
    check.engine.dry_response = Some(|body| {
        assert!(body["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("locate_for_plan"));
        response(json!({"locate_for_plan":{"app":"Notes","description":"Save as"}}))
    });
    check.send(json!({"dir":"command","type":"answer","task":"one","id":prompt["id"],"allow":true}));
    check.engine.dry_response = Some(|_| panic!("position shared without its own approval"));
    let process = check.answer();
    assert!(check.events.borrow().last().unwrap()["question"]
        .as_str()
        .unwrap()
        .contains("Save as"));
    if stage == 0 {
        return check;
    }
    let initial = check.engine.approval_timeout().unwrap();
    check.send(process.clone());
    let capture = check.answer();
    assert!(check.events.borrow().last().unwrap()["question"]
        .as_str()
        .unwrap()
        .contains("Capture"));
    assert_ne!(process["id"], capture["id"]);
    if stage == 1 {
        return check;
    }
    check.engine.position_fixture = Some(|query, token| {
        assert_eq!((query.app.as_str(), query.description.as_str()), ("Notes", "Save as"));
        assert!(input_monitor::armed() && !interrupted(token));
        Ok([11, 22])
    });
    check.send(capture.clone());
    check.engine.position_fixture = Some(|_, _| panic!("position cannot be captured again"));
    let share = check.answer();
    {
        let events = check.events.borrow();
        let question = events.last().unwrap()["question"].as_str().unwrap();
        assert!(question.contains("(11, 22)") && question.contains("ollama/planner-fixture"));
        assert!(question.contains("No image or OCR"));
    }
    assert_ne!(share["id"], process["id"]);
    assert_ne!(share["id"], capture["id"]);
    assert!(check.engine.approval_timeout().unwrap() <= initial);
    check.send(process);
    check.send(capture);
    assert_eq!(check.answer(), share);
    check
}

fn hint(body: &Value) {
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["role"], "system");
    assert!(messages[0]["content"].is_string());
    let user = &messages[1];
    assert_eq!(user["role"], "user");
    assert_eq!(user.as_object().unwrap().len(), 2);
    let content: Value = serde_json::from_str(user["content"].as_str().unwrap()).unwrap();
    assert_eq!(
        content,
        json!({"goal":GOAL,"recent_steps":[],
        "local_hint":{"app":"Notes","description":"Save as","position":[11,22]}})
    );
}

#[test]
fn approved_position_alone_can_return_to_the_original_local_planner_once() {
    let mut check = pending(2);
    check.engine.dry_response = Some(|body| {
        hint(body);
        response(json!({"done":"Save as creates a copy."}))
    });
    let share = check.answer();
    check.send(share.clone());
    assert!(check.engine.task.is_none());
    let count = check.events.borrow().len();
    check.send(share);
    let events = check.events.borrow();
    assert_eq!(events.len(), count);
    assert_eq!(events.iter().filter(|event| event["type"] == "confirm").count(), 4);
    assert_eq!(events.last().unwrap()["type"], "done");
    assert_eq!(events.last().unwrap()["summary"], "Save as creates a copy.");
}

#[test]
fn rejection_expiry_stop_or_a_lost_local_origin_discards_the_pending_hint() {
    for stage in 0..3 {
        let mut check = pending(stage);
        let mut denied = check.answer();
        denied["allow"] = json!(false);
        check.send(denied);
        check.closed();
    }
    for reason in ["expiry", "stop", "remote", "handoff", "private", "origin", "cancel"] {
        let mut check = pending(2);
        let stale = check.answer();
        match reason {
            "expiry" => {
                let wait = check.engine.approval_timeout().unwrap();
                check.engine.expire_approval(Instant::now() + wait);
            }
            "stop" => check.send(json!({"dir":"command","type":"stop","task":"one"})),
            _ => {
                match reason {
                    "remote" => check.engine.local_bar = None,
                    "handoff" => check.engine.visual_handoff = true,
                    "private" => check.engine.private = true,
                    "origin" => check.engine.planner_locator = false,
                    _ => check.token.store(true, Ordering::Release),
                }
                check.send(stale.clone());
            }
        }
        check.closed();
        check.send(stale);
        check.closed();
    }
}

#[test]
fn the_hint_cannot_authorize_a_click_or_a_read_of_another_app() {
    let click = |body: &Value| {
        hint(body);
        response(json!({"action":{"version":1,"kind":"click","app":"Notes","x":11,"y":22}}))
    };
    let foreign = |body: &Value| {
        hint(body);
        response(json!({"action":{"version":1,"kind":"read","app":"Mail","view":"image"}}))
    };
    for propose in [click as fn(&Value) -> Vec<u8>, foreign] {
        let mut check = pending(2);
        check.engine.dry_response = Some(propose);
        let share = check.answer();
        deliver(&mut check, share);
        check.closed();
        assert_eq!(
            check.events.borrow().iter().filter(|e| e["type"] == "confirm").count(),
            4
        );
    }
}

#[test]
fn even_a_read_of_the_same_app_needs_new_image_consent() {
    let mut check = pending(2);
    check.engine.dry_response = Some(|body| {
        hint(body);
        response(json!({"action":{"version":1,"kind":"read","app":"Notes","view":"image"}}))
    });
    let share = check.answer();
    deliver(&mut check, share.clone());
    let read = check.events.borrow().last().unwrap().clone();
    assert_eq!(read["type"], "confirm");
    assert!(read["id"].as_str().unwrap().starts_with("native-visual-"));
    assert_ne!(read["id"], share["id"]);
    let task = check.engine.task.as_ref().unwrap();
    assert!(task.planning() && task.observation.is_none());
    let Approval::Operation(op) = &task.waiting.as_ref().unwrap().kind else {
        panic!("expected a separately approved image read")
    };
    assert_eq!(op.data["kind"], "read");
    assert_eq!(op.data["app"], "Notes");
    assert_eq!(op.data["view"], "image");
    // Never approve a real desktop operation, including in a failing test.
    deliver(
        &mut check,
        json!({"dir":"command","type":"answer","task":"one","id":read["id"],"allow":false}),
    );
    check.closed();
}
