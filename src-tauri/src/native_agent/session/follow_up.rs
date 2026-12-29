//! Parse a single completed turn as plain context, never as a proposal.
//! The caller and worker both require an explicit mode for this new turn.
use super::{Recap, Scrubber, Value};
use crate::native_agent::{planner::limits::RECAP_BYTES, preview_goal};

// Shared with the bar selector. This checks the wire shape only. No
// credential, profile or previous task lookup belongs in the selector.
pub(super) fn fields(command: &Value) -> Option<[&str; 3]> {
    let [feature] = command["ui"].as_array()?.as_slice() else {
        return None;
    };
    let task = super::field(command, "task", 256)?;
    if feature != "confirm_picture"
        || command["dir"] != "command"
        || command["type"] != "follow_up"
        || task.trim() != task
        || !command.as_object()?.keys().all(|key| {
            matches!(
                key.as_str(),
                "dir" | "type" | "task" | "text" | "ui" | "previous_request" | "previous_summary"
            )
        })
    {
        return None;
    }
    // Short strings only. Fail before copying them into model history.
    #[cfg(all(windows, feature = "native-runtime"))]
    if crate::native_agent::locator::marked(command) {
        return None;
    }
    let goal = command["text"].as_str()?;
    let request = command["previous_request"].as_str()?;
    let summary = command["previous_summary"].as_str()?;
    let fields = [goal, request, summary];
    // What came before is counted apart, so a long answer leaves the new words all their room.
    (request.len() + summary.len() <= RECAP_BYTES && fields.iter().copied().all(preview_goal)).then_some(fields)
}

pub(super) fn parse(command: &Value, scrubber: &Scrubber) -> Option<Box<Recap>> {
    let [_, request, summary] = fields(command)?;
    if scrubber.text(request) != request || scrubber.text(summary) != summary {
        return None;
    }
    Some(Box::new(Recap {
        request: request.into(),
        summary: summary.into(),
    }))
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::RECAP_BYTES;
    use crate::native_agent::planner::limits::REQUEST_BYTES;
    use std::cell::RefCell;
    fn command() -> Value {
        json!({"dir":"command","type":"follow_up","task":"t","text":"What changed?",
               "previous_request":"Check the draft.", "previous_summary":"The draft says \"Ready\".",
               "ui":["confirm_picture"]})
    }

    #[test]
    fn new_local_turn_cannot_reuse_an_approval_or_omit_mode() {
        for mode in ["act", "dry", "guide"] {
            let events = RefCell::new(vec![]);
            let launch = Invocation {
                program: Default::default(),
                cwd: Default::default(),
                args: vec![
                    "--native-agent".into(),
                    if mode == "act" {
                        "--local-visual"
                    } else {
                        "--local-preview"
                    }
                    .into(),
                ],
                env: vec![
                    ("VAYUN_PROVIDER".into(), "ollama".into()),
                    ("VAYUN_MODEL".into(), "offline-check".into()),
                ],
            };
            let mut engine = Engine::new(launch, |line| {
                events.borrow_mut().push(serde_json::from_str::<Value>(&line).unwrap())
            });
            engine.key_available = |_| panic!("No credential");
            engine.captures = Some(Arc::new(|_, _| panic!("No capture lease")));
            let flag = Arc::new(AtomicBool::new(false));
            let pending = json!({"dir":"command","type":"set_mode","mode":mode});
            let stop = json!({"dir":"command","type":"stop","task":"t"});
            engine.accept(command(), &flag);
            assert_eq!(events.take()[0]["type"], "failed");
            let mut blocked = pending.clone();
            blocked["background"] = json!(true);
            engine.accept(blocked, &flag);
            engine.accept(command(), &flag);
            assert_eq!(events.take()[0]["type"], "failed");
            let mut last = Value::Null;
            for _ in 0..2 {
                engine.accept(pending.clone(), &flag);
                engine.accept(command(), &flag);
                let trace = events.take();
                assert_eq!(trace[0]["type"], "thinking");
                assert_eq!(trace[1]["type"], "task_model");
                assert_eq!(trace[2]["type"], "confirm");
                let question = trace[2]["question"].as_str().unwrap();
                assert!(question.contains("previous request and summary") && question.contains("ollama/offline-check"));
                assert!(!question.contains("draft"));
                assert!(trace[2]["id"].as_str().unwrap().starts_with("native-recap-"));
                assert_ne!(last, trace[2]["id"]);
                if !last.is_null() {
                    engine.accept(
                        json!({"dir":"command","type":"answer","id":last,"task":"t","allow":false}),
                        &flag,
                    );
                    assert!(events.take().is_empty());
                }
                last = trace[2]["id"].clone();
                assert!(engine.desktop.is_none());
                assert!(engine.task.as_ref().unwrap().observation.is_none());
                engine.accept(stop.clone(), &flag);
                assert_eq!(events.take()[0]["type"], "stopped");
                assert!(engine.task.is_none());
            }
        }
    }

    #[test]
    fn a_long_answer_leaves_the_new_words_all_their_room() {
        let scrubber = Scrubber::new();
        let mut message = command();
        message["text"] = json!("ก".repeat(REQUEST_BYTES / 3));
        message["previous_request"] = json!("a".repeat(REQUEST_BYTES));
        let left = RECAP_BYTES - REQUEST_BYTES;
        message["previous_summary"] = json!("b".repeat(left));
        assert_eq!(super::parse(&message, &scrubber).unwrap().summary.len(), left);
        message["previous_summary"] = json!("b".repeat(left + 1));
        assert!(super::parse(&message, &scrubber).is_none());
    }

    #[test]
    fn recap_refuses_overrides_large_data_pictures_and_profile_paths() {
        let scrubber = Scrubber::new();
        let parsed = super::parse(&command(), &scrubber).unwrap();
        assert_eq!(parsed.request, "Check the draft.");
        assert_eq!(parsed.summary, "The draft says \"Ready\".");
        for (field, value) in [
            ("mode", json!("act")),
            ("steer", json!(true)),
            ("early", json!(true)),
            ("background", json!(true)),
            ("provider", json!("custom")),
            ("app_notes", json!([])),
            ("ui", json!([])),
            ("remote", json!("s")),
            ("previous_request", json!("  ")),
            ("text", json!("a".repeat(REQUEST_BYTES + 1))),
            ("previous_request", json!("a".repeat(REQUEST_BYTES + 1))),
            ("previous_summary", json!({"action":"type"})),
            ("previous_summary", json!("data:image/png;base64,")),
            ("previous_summary", json!(r"C:\Users\Example\Desktop\draft.txt")),
        ] {
            let mut message = command();
            message[field] = value;
            assert!(super::parse(&message, &scrubber).is_none(), "{field}");
        }
    }
}
