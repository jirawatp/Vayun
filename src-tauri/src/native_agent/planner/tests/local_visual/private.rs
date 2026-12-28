//! Fixed local responses only. No real provider or desktop.
use super::*;

fn spec() -> Invocation {
    let mut spec = launch("ollama");
    spec.args[1] = "--private-visual".into();
    spec.args.push("Notes".into());
    spec
}

#[test]
fn private_app_is_user_data_without_recap_notes_or_plan() {
    let mut config = spec();
    config.args[2] = "สมุดจด \"A\"".into();
    config.args.push("--reply-language=th".into());
    let mut planner = Planner::new(&config, GOAL).unwrap();
    planner.enable_bar_plans();
    assert_eq!(planner.batch_capacity(16), 0);
    let recap = Recap {
        request: "prior task".into(),
        summary: "prior summary".into(),
    };
    assert!(Planner::with_recap(&config, GOAL, Some(Box::new(recap))).is_err());
    planner.set_notes(Some(Box::new(json!({"Mail":["other"]}))));
    let reply = planner.next_with(None, None, &AtomicBool::new(false), async |_, _, request, _| {
        let Request::LocalVisual(bytes, None) = request else {
            panic!()
        };
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        let rules = body["messages"][0]["content"].as_str().unwrap();
        assert!(rules.contains("Thai") && rules.contains("private_app") && !rules.contains("สมุดจด"));
        let data: Value = serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
        assert_eq!(data, json!({"goal":GOAL,"recent_steps":[],"private_app":"สมุดจด \"A\""}));
        Ok(Turn::Done("done".into()))
    });
    assert!(matches!(reply, Ok(Turn::Done(_))));
}

#[test]
fn private_rejects_other_apps_before_history_even_with_an_approved_frame() {
    let mut planner = Planner::new(&spec(), GOAL).unwrap();
    let other = json!({"action":{"version":1,"app":"Mail","kind":"read","view":"image"}});
    assert!(matches!(wire(&mut planner, None, None, other.clone()), Err(INVALID)));
    assert!(planner.conversation.history.is_empty());
    assert_eq!(planner.remaining, 0);
    let mut planner = Planner::new(&spec(), GOAL).unwrap();
    let read = json!({"action":{"version":1,"app":"Notes","kind":"read"}});
    assert!(matches!(wire(&mut planner, None, None, read), Ok(Turn::Action(_))));
    assert!(planner.editable().is_none());
    assert!(matches!(
        wire(&mut planner, Some(LABEL), Some(image("Notes")), other),
        Err(INVALID)
    ));
    assert_eq!(planner.conversation.history.len(), 1);
    let mut planner = Planner::new(&spec(), GOAL).unwrap();
    let read = json!({"action":{"version":1,"app":"Notes","kind":"read","view":"image"}});
    wire(&mut planner, None, None, read).unwrap();
    let action = json!({"action":{"version":1,"app":"Notes","kind":"click","x":8,"y":2}});
    assert!(matches!(
        wire(&mut planner, Some(LABEL), Some(image("Mail")), action),
        Err("The approved image belongs to another app.")
    ));
}
