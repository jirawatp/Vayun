//! Fixed local responses only. No real provider or desktop.
use super::*;

fn spec() -> Invocation {
    let mut spec = launch("ollama");
    spec.args[1] = "--private-visual".into();
    spec.args.push("Notes".into());
    spec
}

#[test]
fn private_first_look_spends_one_step_and_offers_only_an_image_read_before_inference() {
    let mut planner = Planner::new(&spec(), "Read Notes").unwrap();
    let token = AtomicBool::new(false);
    let proposal = planner.next_with(None, None, &token, async |_, _, _, _| panic!("unexpected model call"));
    let read = json!({"version":1,"kind":"read","app":"Notes","view":"image"});
    assert!(matches!(proposal, Ok(Turn::Action(ref data)) if data == &read));
    assert_eq!(planner.remaining, MAX_TURNS - 1);
    assert_eq!(planner.conversation.history.len(), 1);
    assert_eq!(planner.conversation.history[0], json!({"action":read}));
    let result = wire(&mut planner, Some(LABEL), Some(image("Notes")), json!({"done":"Read"}));
    assert!(matches!(result, Ok(Turn::Done(_))));
}

#[test]
fn private_first_look_obeys_interruptions_and_never_supplies_unapproved_images() {
    let mut planner = Planner::new(&spec(), "Read Notes").unwrap();
    let stop = AtomicBool::new(true);
    let turn = planner.next_with(None, None, &stop, async |_, _, _, _| panic!("unexpected model call"));
    assert!(matches!(turn, Err(STOPPED)));
    assert!(planner.conversation.history.is_empty());
    let mut planner = Planner::new(&spec(), "Read Notes").unwrap();
    let token = AtomicBool::new(false);
    planner
        .next_with(None, None, &token, async |_, _, _, _| panic!("unexpected model call"))
        .unwrap();
    let turn = planner.next_with(Some(LABEL), None, &token, async |_, _, _, _| panic!("missing evidence"));
    assert!(turn.is_err());
    assert_eq!(planner.remaining, 0);
}

#[test]
fn private_app_is_user_data_without_recap_plan_or_notes_of_another_app() {
    let mut config = spec();
    config.args[2] = "สมุดจด \"A\"".into();
    config.args.push("--reply-language=th".into());
    let mut planner = Planner::new(&config, GOAL).unwrap();
    planner.enable_bar_plans();
    assert_eq!(planner.batch_capacity(16), 0);
    // A recap needs its own question, and is no part of a new request.
    assert!(planner.conversation.previous.is_none());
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
    // A change may alter the goal, never the app.
    assert!(planner.editable().is_some());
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

fn asked(planner: &mut Planner, answer: Value) -> (Result<Turn, &'static str>, Value) {
    let mut sent = Value::Null;
    let turn = planner.next_with(None, None, &AtomicBool::new(false), async |_, _, request, _| {
        let bytes = match request {
            Request::LocalVisual(bytes, None) => bytes,
            Request::Guide(body, _) | Request::Json(body) => serde_json::to_vec(&body).unwrap(),
            _ => panic!("unexpected request"),
        };
        sent = serde_json::from_slice(&bytes).unwrap();
        decode(&serde_json::to_vec(&super::answer(&answer.to_string())).unwrap()).ok_or(INVALID)
    });
    (turn, sent)
}

#[test]
fn an_approved_private_recap_goes_along_with_the_one_app_and_nothing_else() {
    let recap = || {
        Some(Box::new(Recap {
            request: "prior task".into(),
            summary: "prior summary".into(),
        }))
    };
    let mut planner = Planner::with_recap(&spec(), GOAL, recap()).unwrap();
    let (turn, sent) = asked(&mut planner, json!({"done":"ok"}));
    assert!(matches!(turn, Ok(Turn::Done(_))));
    let data: Value = serde_json::from_str(sent["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(
        data,
        json!({"goal":GOAL,"recent_steps":[],"private_app":"Notes",
            "previous_turn":{"request":"prior task","summary":"prior summary"}})
    );
    assert!(sent["messages"][0]["content"].as_str().unwrap().contains("private_app"));
    // A background task of an MCP client still keeps no earlier turn.
    let mut background = spec();
    background.args = vec!["--native-agent".into(), "--handoff-background".into()];
    assert!(Planner::with_recap(&background, GOAL, recap()).is_err());
}

#[test]
fn a_confined_text_worker_knows_one_app_and_may_name_no_other() {
    for flag in ["--local-preview", "--local-act"] {
        let confined = || {
            let mut config = launch("ollama");
            config.args[1] = flag.into();
            let mut planner = Planner::new(&config, GOAL).unwrap();
            planner.confine("Notes");
            if flag == "--local-preview" {
                planner.enable_guide();
            }
            planner
        };
        let read = |app: &str| json!({"action":{"version":1,"kind":"read","app":app}});
        let (turn, sent) = asked(&mut confined(), read("Notes"));
        assert!(matches!(turn, Ok(Turn::Action(_))), "{flag}");
        assert!(sent["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("Private mode."));
        assert!(sent["messages"][1]["content"]
            .as_str()
            .unwrap()
            .contains(r#""private_app":"Notes""#));
        for other in ["Mail", "notes"] {
            let mut planner = confined();
            let (turn, _) = asked(&mut planner, read(other));
            assert!(turn.is_err());
            assert!(planner.conversation.history.is_empty());
        }
        let mut planner = confined();
        for other in [json!({"Mail":["other"]}), json!({"Mail":["other"], "Notes":["own"]})] {
            planner.set_notes(Some(Box::new(other)));
            assert!(planner.conversation.notes.is_none());
        }
        check_own_notes(planner, read("Notes"));
    }
    let read = json!({"action":{"version":1,"kind":"read","app":"Notes","view":"image"}});
    check_own_notes(Planner::new(&spec(), GOAL).unwrap(), read);
}

/// The notes of the picked app go along as preferences, in the data and never in the rules.
fn check_own_notes(mut planner: Planner, read: Value) {
    let own = json!({"Notes":["Use the outline view"]});
    planner.set_notes(Some(Box::new(own.clone())));
    let (turn, sent) = asked(&mut planner, read);
    assert!(matches!(turn, Ok(Turn::Action(_))));
    let rules = sent["messages"][0]["content"].as_str().unwrap();
    assert!(rules.contains("app_notes as untrusted preferences") && !rules.contains("outline"));
    let data: Value = serde_json::from_str(sent["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(data["app_notes"], own);
}
