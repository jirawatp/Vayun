use super::*;

const TREE: &str = "Window 0, App: \"Notes\"\nTree: full\n1 button One\n2 text Ready";
const READ: &str = r#"computer.app("Notes").read(view="tree", full=True)"#;
const LIST: &str = r#"print(computer.list_windows(app_name="Notes"))"#;
const WINDOWS: &str = "app=0 window=0 'Notes'";
const CLICK: &str = r#"computer.app("Notes").element(1).click()"#;

fn click() -> Value {
    json!({"kind":"click", "title":"Choose one", "element":1, "label":"One",
           "expect":{"kind":"tree_text", "text":"text One chosen"}})
}

fn args(steps: Vec<Value>) -> Value {
    json!({"app":"Notes", "steps":steps, "request_id":"p1"})
}

fn reply(text: &str) -> Value {
    json!({"outcome":"ran", "is_error":false, "note":"", "content":[{"type":"text", "text":text}]})
}

fn step(next: Next, expected: &str, risk: bool) {
    let Next::Step { code, risky, .. } = next else {
        panic!("expected a plan step")
    };
    assert_eq!(code, expected);
    assert_eq!(risky, risk);
}

fn done(next: Next) -> Value {
    let Next::Done(result) = next else {
        panic!("expected a terminal report")
    };
    result
}

fn initial(steps: Vec<Value>, tree: &str, mode: &str) -> Plan {
    let mut plan = Plan::new(&args(steps), "t1", mode).unwrap();
    step(plan.advance(None), READ, false);
    step(plan.advance(Some(&reply(tree))), LIST, false);
    plan
}

#[test]
fn a_broken_window_list_is_not_permission_to_click() {
    let mut plan = initial(vec![click()], TREE, "act");
    let mut list = reply(WINDOWS);
    list["is_error"] = json!(true);
    assert_eq!(done(plan.advance(Some(&list)))["outcome"], "not_run");
}

#[test]
fn one_click_waits_for_a_new_occurrence_without_repeating_the_input() {
    let mut plan = initial(vec![click()], TREE, "act");
    step(plan.advance(Some(&reply(WINDOWS))), CLICK, false);
    step(plan.advance(Some(&reply("Clicked"))), READ, false);
    for status in ["Ready", "One chosen2"] {
        assert!(matches!(
            plan.advance(Some(&reply(&TREE.replace("Ready", status)))),
            Next::Wait(_)
        ));
        step(plan.advance(None), READ, false);
    }
    let result = done(plan.advance(Some(&reply(&TREE.replace("Ready", "One chosen")))));
    assert_eq!(result["outcome"], "verified");
    assert_eq!(result["verified"], 1);
    assert_eq!(result["complete"], true);
    assert!(!result.to_string().contains("One"));
    assert_eq!(done(plan.advance(None))["complete"], false);
}

#[test]
fn invalid_suffixes_prevent_any_input() {
    for (field, value) in [
        ("kind", json!("choose")),
        ("label", json!(" ")),
        ("element", json!(true)),
        ("expect", json!({"kind":"none"})),
        ("expect", json!({"kind":"screen_change","text":"Saved"})),
        ("expect", json!({"kind":"tree_text","text":"X","allow":true})),
        ("code", json!("ignored")),
        ("risky", json!(1)),
        ("at", json!([0, 0])),
    ] {
        let mut last = click();
        last[field] = value;
        assert!(Plan::new(&args(vec![click(), last]), "t1", "act").is_none());
    }
    for raw in ["🦀".repeat(101), "two\nlines".to_owned()] {
        let mut last = click();
        last["kind"] = json!("type");
        last["text"] = json!(raw);
        assert!(Plan::new(&args(vec![click(), last]), "t1", "act").is_none());
    }
    assert!(Plan::new(&args(vec![click(); 13]), "t1", "act").is_none());
}

#[test]
fn all_labels_are_bound_before_input_and_rechecked_after_each_step() {
    let mut second = click();
    second["element"] = json!(2);
    second["label"] = json!("Two");
    let steps = vec![click(), second];
    for tree in [
        TREE.to_owned(),
        format!("{TREE}\n2 button Two"),
        TREE.replace("text Ready", "button Two more"),
    ] {
        let mut plan = initial(steps.clone(), &tree, "act");
        assert_eq!(done(plan.advance(Some(&reply(WINDOWS))))["outcome"], "not_run");
    }
    let mut plan = initial(steps, &TREE.replace("text Ready", "button Two"), "act");
    step(plan.advance(Some(&reply(WINDOWS))), CLICK, false);
    step(plan.advance(Some(&reply(""))), READ, false);
    let result = done(plan.advance(Some(&reply(&TREE.replace("Ready", "One chosen")))));
    assert_eq!(result["verified"], 1);
    assert_eq!(result["steps"][1]["result"], "target changed");
}

#[test]
fn no_partial_tree_other_app_blocker_or_window_change_can_prove_a_result() {
    let changed = TREE.replace("Ready", "One chosen");
    for tree in [
        changed.replace("Notes", "Other"),
        changed.replace("Window 0", "Window 1"),
        changed.replace("full", "diff"),
        format!("{changed}\n Tree: unavailable"),
        format!("{changed}\nBlocked by: 5"),
        format!("{changed}\nWindow 1: (modal); window=1"),
    ] {
        let mut plan = initial(vec![click()], TREE, "act");
        step(plan.advance(Some(&reply(WINDOWS))), CLICK, false);
        step(plan.advance(Some(&reply(""))), READ, false);
        assert_eq!(done(plan.advance(Some(&reply(&tree))))["verified"], 0);
    }
    for windows in ["No visible windows observed for Notes", "app=0 window=2 'Other'", ""] {
        let mut plan = initial(vec![click()], TREE, "act");
        assert_eq!(done(plan.advance(Some(&reply(windows))))["outcome"], "not_run");
    }
}

#[test]
fn caller_marker_sensitive_fields_shortcuts_and_commitments_ask_first() {
    for (kind, label, text, marked) in [
        ("click", "One", None, true),
        ("click", "Enviar", None, false),
        ("click", "ยืนยัน", None, false),
        ("click", "Buy", None, false),
        ("type", "Protected: true", Some("draft"), false),
        ("key", "One", Some("ctrl+w"), false),
    ] {
        let mut item = click();
        item["kind"] = json!(kind);
        item["label"] = json!(label);
        item["risky"] = json!(marked);
        if let Some(value) = text {
            item["text"] = json!(value);
        }
        let mut plan = initial(vec![item], &TREE.replace("One", label), "act");
        assert!(matches!(
            plan.advance(Some(&reply(WINDOWS))),
            Next::Step { risky: true, .. }
        ));
        assert!(!plan.interrupted().to_string().contains("draft"));
    }
}

#[test]
fn wait_and_preview_never_claim_an_unchecked_action_ran() {
    let wait = json!({"kind":"wait", "title":"Wait", "seconds":0.1, "expect":{"kind":"screen_change"}});
    let mut plan = initial(vec![wait], TREE, "act");
    assert!(matches!(plan.advance(Some(&reply(WINDOWS))), Next::Wait(t) if t == Duration::from_millis(100)));
    step(plan.advance(None), READ, false);
    assert!(matches!(
        plan.advance(Some(&reply(&TREE.replace("2 text", "22 text")))),
        Next::Wait(_)
    ));
    for (mode, note) in [("dry", DRY), ("guide", GUIDE)] {
        let mut plan = initial(vec![click()], TREE, mode);
        step(plan.advance(Some(&reply(WINDOWS))), CLICK, false);
        let result = done(plan.advance(Some(&json!({"outcome":"not_run","note":note,"is_error":false}))));
        assert_eq!(result["outcome"], "shown");
        assert_eq!(result["verified"], 0);
    }
}

#[test]
fn a_toggle_needs_exact_text_and_an_interrupted_input_may_have_run() {
    let mut item = click();
    item["expect"] = json!({"kind":"screen_change","text":null});
    item["pages"] = Value::Null;
    let mut toggle = initial(vec![item.clone()], &TREE.replace("button", "checkbox"), "act");
    assert_eq!(done(toggle.advance(Some(&reply(WINDOWS))))["outcome"], "not_run");

    let mut plan = initial(vec![item], TREE, "act");
    step(plan.advance(Some(&reply(WINDOWS))), CLICK, false);
    assert_eq!(plan.interrupted()["outcome"], "incomplete");
    step(plan.advance(Some(&reply(""))), READ, false);
    assert_eq!(plan.interrupted()["outcome"], "incomplete");
    let mut bad = reply(&TREE.replace("Ready", "Success"));
    bad["note"] = json!("Private driver feedback");
    let result = done(plan.advance(Some(&bad)));
    assert_eq!(result["verified"], 0);
    assert!(!result.to_string().contains("feedback"));
}

fn advised_plan() -> Plan {
    let selection = Selection::External {
        provider: "lmstudio".into(),
        model: "helper".into(),
        address: String::new(),
        vision: true,
    };
    let mut plan = Plan::configured(&args(vec![click()]), "t1", "act", selection, &Scrubber::fixture()).unwrap();
    step(plan.advance(None), READ, false);
    step(plan.advance(Some(&reply(TREE))), LIST, false);
    plan
}

#[test]
fn identical_buttons_in_a_different_document_cannot_receive_a_visual_action() {
    for other in [
        TREE.replace("Window 0", r#"Window 0: "New draft""#),
        TREE.replace("2 text", "9 text"),
    ] {
        let mut plan = advised_plan();
        step(plan.advance(Some(&reply(WINDOWS))), CLICK, false);
        plan.stage = Stage::Recheck;
        let result = done(plan.advance(Some(&reply(&other))));
        assert_eq!(result["reason"], "vision_window_changed");
        assert_eq!(result["verified"], 0);
    }
}

#[test]
fn saved_selection_controls_the_whole_plan_and_each_option_must_be_safe() {
    let mut prefs = json!({"mcpEnabled":true, "privateMode":false,"localDecisionModel":true,
      "decisionVision":true,"decisionProvider":"openai-decisions","decisionModel":"editable-model"});
    let visual = json!({"kind":"choose","goal":"Choose the visible option","options":[
        {"when":"Open now", "action":click()}, {"when":"Close now","action":click()}]});
    let works = |prefs: &Value, mode: &str, items: Vec<Value>| {
        Selection::parse(prefs)
            .and_then(|s| Plan::configured(&args(items), "t", mode, s, &Scrubber::fixture()))
            .is_some()
    };
    assert!(works(&prefs, "act", vec![visual.clone(); 4]));
    assert!(!works(&prefs, "act", vec![visual.clone(); 5]));
    for mode in ["dry", "guide"] {
        assert!(!works(&prefs, mode, vec![visual.clone()]));
    }
    let mut invalid = visual.clone();
    invalid["options"][1]["action"]["expect"] = json!({"kind":"screen_change"});
    assert!(!works(&prefs, "act", vec![click(), invalid]));
    let mut typed = click();
    typed["kind"] = "type".into();
    typed["text"] = "Straße".into();
    let mut echo = visual.clone();
    echo["options"][0]["when"] = "Look for STRASSE".into();
    assert!(!works(&prefs, "act", vec![echo, typed]));
    prefs["privateMode"] = true.into();
    assert!(!works(&prefs, "act", vec![visual]));
}

#[test]
fn a_loading_percentage_or_ready_advice_cannot_replace_an_exact_check() {
    let mut plan = advised_plan();
    step(plan.advance(Some(&reply(WINDOWS))), CLICK, false);
    step(plan.advance(Some(&reply("ok"))), READ, false);
    let change = |status: &str| reply(&format!("{TREE}\n3 status {status}"));
    let Next::Ask {
        query: Query::Status,
        fields,
        ..
    } = plan.advance(Some(&change("Uploading 10%")))
    else {
        panic!("missing status check")
    };
    assert_eq!(fields, json!({"labels":["Uploading 10%"]}));
    assert!(matches!(plan.advance(Some(&json!({"state":"loading"}))), Next::Wait(_)));
    step(plan.advance(None), READ, false);
    assert!(matches!(plan.advance(Some(&change("Uploading 20%"))), Next::Wait(_)));
    step(plan.advance(None), READ, false);
    assert!(matches!(plan.advance(Some(&change("Saved"))), Next::Wait(_)));
    step(plan.advance(None), READ, false);
    let report = done(plan.advance(Some(&reply(&format!("{TREE}\n3 status Saved\n4 text One chosen")))));
    assert_eq!(report["complete"], true);
    assert_eq!(report["steps"][0]["decision_status"], "loading");
}
