//! A change typed at this computer reaches a task whoever asked for it. It
//! brings nothing along that the worker was refused at the start.
use super::*;
use crate::native_agent::{background_drive, HANDOFF_PLAN, TEXT_HANDOFF};

fn worker(args: &[&str], model: &str) -> Invocation {
    let mut env: Vec<(String, String)> = crate::model_ref::ModelRef::parse(model).unwrap().env().into();
    if model.starts_with("custom") {
        env.push(("VAYUN_API_BASE".into(), "http://127.0.0.1:9/v1".into()));
    }
    Invocation {
        program: Default::default(),
        cwd: "absent-test-runtime".into(),
        args: std::iter::once(&"--native-agent")
            .chain(args)
            .map(|arg| (*arg).to_owned())
            .collect(),
        env,
    }
}

fn change() -> Value {
    json!({"dir":"command","type":"follow_up","task":"one","text":"Use Mail","steer":true,"ui":["confirm_picture"],
        "notes":{"Mail":["Synthetic private preference"],"Notes":["one private preference","two"]},"front_app":"Mail"})
}

#[test]
fn a_change_from_this_computer_reaches_every_planner_and_no_mcp_task_gets_notes_with_it() {
    let local = "ollama/offline-check";
    for (remote, args, model, mode) in [
        (true, &[TEXT_HANDOFF][..], local, "act"),
        (true, &["--local-visual", HANDOFF_PLAN], local, "act"),
        (true, &[background_drive::HANDOFF], local, "act"),
        (true, &["--local-dry"], local, "dry"),
        (true, &["--cloud-handoff"], "custom/offline-check", "act"),
        (false, &[background_drive::BAR], local, "act"),
        (false, &["--private-visual", "Notes"], local, "act"),
        (false, &["--private-text", "Notes"], local, "act"),
        (false, &["--private-guide", "Notes"], local, "guide"),
    ] {
        let (agent, rx) = test_agent(|| panic!("unexpected process"));
        let chosen = worker(args, model);
        let agent = if remote {
            agent.with_handoff(move |_| Some(chosen.clone()))
        } else {
            agent.with_overlay(move |_, _| Some(chosen.clone()))
        };
        let agent = agent.with_note_policy(|_| panic!("no note may be asked about"));
        let start = json!({"dir":"command","type":"start","task":"one","mode":mode,"text":"Draft A",
            "ui":["confirm_picture"]})
        .to_string();
        if remote {
            agent.send_remote(&start);
        } else {
            agent.send(&start);
        }
        let next = |kind: &str| loop {
            let event = rx.recv_timeout(Duration::from_secs(3)).unwrap();
            if !matches!(event["type"].as_str(), Some("thinking" | "task_model")) {
                assert_eq!(
                    (&event["task"], &event["type"]),
                    (&json!("one"), &json!(kind)),
                    "{args:?}: {event}"
                );
                return event;
            }
        };
        let first = next("confirm");
        // The other program cannot change it, and its try changes nothing.
        agent.send_remote(&change().to_string());
        assert_eq!(next("steer")["state"], "not_taken");
        let mut typed = change();
        if remote {
            // Core knows only the person's own language.
            typed["language"] = json!("th");
        }
        agent.send(&typed.to_string());
        assert_eq!(next("steer")["state"], "taken", "{args:?}");
        let asked = next("confirm");
        assert_ne!(asked["id"], first["id"]);
        let question = asked["question"].as_str().unwrap();
        assert!(question.contains("“Use Mail”"), "{question}");
        let count = match (remote, args[0] == background_drive::BAR) {
            (true, _) => None,
            (_, true) => Some("Include 1 saved app note(s) for apps named in this request"),
            _ => Some("Include 2 saved app note(s) for the selected app “Notes”"),
        };
        match count {
            Some(count) => assert!(question.contains(count), "{args:?}: {question}"),
            None => assert!(!question.contains("note"), "{args:?}: {question}"),
        }
        assert!(!question.contains("private preference"));
        for (question, allow) in [(&first, true), (&asked, false)] {
            let answer = json!({"dir":"command","type":"answer","task":"one","id":question["id"],"allow":allow});
            agent.send(&answer.to_string());
        }
        next("stopped");
        assert!(!agent.is_busy());
        // Nobody reads one that comes after the end, and nothing starts.
        agent.send(&typed.to_string());
        assert_eq!(next("steer")["state"], "not_taken");
        assert!(!agent.is_busy() && rx.try_recv().is_err());
    }
}
