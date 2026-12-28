use super::*;

mod controls;
mod pixels;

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
    // The native workers confirm the one approved window in either form.
    for windows in ["app=0 window=0 foreground", "app=0 window=0 background"] {
        let mut plan = initial(vec![click()], TREE, "act");
        step(plan.advance(Some(&reply(windows))), CLICK, false);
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
fn decisions_status_budget_keeps_the_second_read_mandatory() {
    let mut plan = advised_plan();
    if let Selection::External { provider, .. } = &mut plan.selection {
        *provider = "openai-decisions".into();
    }
    step(plan.advance(Some(&reply(WINDOWS))), CLICK, false);
    step(plan.advance(Some(&reply("ok"))), READ, false);
    let image = reply(&format!("{TREE}\n3 status Saved\n4 text One chosen"));
    let Next::Ask {
        query: Query::Status,
        until,
        ..
    } = plan.advance(Some(&image))
    else {
        panic!("missing status check")
    };
    let remaining = until.saturating_duration_since(Instant::now());
    assert!(remaining > Duration::from_secs(4) && remaining <= Duration::from_secs(6));
    step(plan.advance(Some(&json!({"state":"ready"}))), READ, false);
    assert!(matches!(plan.advance(Some(&reply(TREE))), Next::Wait(_)));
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

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
const DIGEST: &str = "431ced6916a2a21a156e38701afe55bbd7f88969fbbfc56d7fe099d47f265460";
const OTHER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const IMAGE: &str = r#"computer.app("Notes").read(view="image")"#;

fn visual(digest: &str) -> String {
    format!("Window 0, App: \"Notes\"; Visual: {digest}\nTree: full\n1 visual One\n2 status Ready")
}

#[test]
fn native_rows_bind_only_their_visible_text_without_parsing_control_syntax() {
    let mut item = click();
    item["expect"] = json!({"kind":"tree_text","text":"One chosen"});
    // The second OCR line contained a segment separator and was omitted.
    let tree = visual(DIGEST).replace("2 status Ready", "3 status Ready");
    let mut plan = initial(vec![item.clone()], &tree, "act");
    step(plan.advance(Some(&reply(WINDOWS))), CLICK, false);
    step(plan.advance(Some(&reply(""))), READ, false);
    let after = visual(OTHER).replace("2 status Ready", "2 visual One chosen");
    let result = done(plan.advance(Some(&reply(&after))));
    assert_eq!(result["complete"], true);
    assert!(!result.to_string().contains(DIGEST));
    for wrong in [
        TREE.replace("button One", "visual One"),
        tree.replace("visual One", "visual button One"),
    ] {
        let mut wrong_plan = initial(vec![item.clone()], &wrong, "act");
        assert_eq!(
            done(wrong_plan.advance(Some(&reply(WINDOWS))))["reason"],
            "element_label"
        );
    }
    item["label"] = "Buy".into();
    let mut risky = initial(vec![item], &tree.replace("One", "Buy"), "act");
    step(risky.advance(Some(&reply(WINDOWS))), CLICK, true);
}

#[test]
fn a_key_after_tab_is_marked_where_nothing_reports_the_focus() {
    let keys = ["tab", "return"].map(|text| {
        json!({"kind":"key","text":text,"title":"Press it","element":1,"label":"One",
            "expect":{"kind":"screen_change"}})
    });
    let code = |text: &str| format!(r#"computer.app("Notes").element(1).press_key("{text}")"#);
    let other = TREE.replace("Ready", "Changed");
    // A control in a tree takes its own keys. A line in a picture may stand beside any field.
    for (before, after, risky) in [(visual(DIGEST), visual(OTHER), true), (TREE.to_owned(), other, false)] {
        let mut plan = initial(keys.to_vec(), &before, "act");
        step(plan.advance(Some(&reply(WINDOWS))), &code("tab"), false);
        step(plan.advance(Some(&reply(""))), READ, false);
        step(plan.advance(Some(&reply(&after))), &code("return"), risky);
    }
}

#[test]
fn native_status_roles_are_closed_and_malformed_visual_headers_never_become_legacy() {
    let tree = visual(DIGEST);
    for label in ["Ready", "SAVED", "Loading", "Error", "พร้อม", "กำลังโหลด"] {
        assert!(visual_status(label));
        let text = tree.replace("Ready", label);
        assert!(Observation::read(&reply(&text), "Notes", true).is_some());
    }
    for label in [
        "",
        "Saved files",
        " Ready",
        "Ready!",
        "Ready | 3 status Loading",
        "Private",
    ] {
        assert!(!visual_status(label));
        assert!(Observation::read(&reply(&tree.replace("Ready", label)), "Notes", true).is_none());
    }
    for wrong in [
        tree.replace(DIGEST, &DIGEST.to_uppercase()),
        tree.replace(DIGEST, &DIGEST[1..]),
        tree.replace(DIGEST, &"g".repeat(64)),
        tree.replace("Visual:", "visual:"),
        tree.replace("Visual:", "Visual"),
        tree.replace("Visual:", "extra; Visual:"),
        tree.replace("Window 0", "Window 0: \"Other\""),
        tree.replace("2 status", "1 status"),
        tree.replace("2 status", "257 status"),
        tree.replace("2 status", "2 visual"),
        tree.replace("visual One", "visual One | 3 button Submit"),
        tree.replace("1 visual", "1 button"),
        tree.replace("1 visual", "1 visual\n2 visual"),
        tree.replace("Tree: full", "Tree: diff"),
        format!("{tree}\nBlocked by: 2"),
    ] {
        assert!(Observation::read(&reply(&wrong), "Notes", false).is_none());
    }
}

#[test]
fn screen_change_checks_the_native_image_without_downgrading_to_a_legacy_tree() {
    let mut item = click();
    item["expect"] = json!({"kind":"screen_change"});
    let tree = visual(DIGEST);
    let start = |before: &str| {
        let mut plan = initial(vec![item.clone()], before, "act");
        step(plan.advance(Some(&reply(WINDOWS))), CLICK, false);
        step(plan.advance(Some(&reply(""))), READ, false);
        plan
    };
    let mut plan = start(&tree);
    assert!(matches!(
        plan.advance(Some(&reply(&tree.replace("Ready", "Saved")))),
        Next::Wait(_)
    ));
    step(plan.advance(None), READ, false);
    assert_eq!(done(plan.advance(Some(&reply(&visual(OTHER)))))["verified"], 1);
    for (before, after) in [(tree.as_str(), TREE), (TREE, tree.as_str())] {
        let mut plan = start(before);
        assert_eq!(done(plan.advance(Some(&reply(after))))["verified"], 0);
    }
}

fn visual_choice(tree: &str) -> Plan {
    let options = json!({"kind":"choose","goal":"Pick the visible option","options":[
        {"when":"Open now", "action":click()}, {"when":"Wait until ready","action":click()}]});
    let selection = Selection::External {
        provider: "lmstudio".into(),
        model: "helper".into(),
        address: String::new(),
        vision: true,
    };
    let mut plan = Plan::configured(&args(vec![options]), "t", "act", selection, &Scrubber::fixture()).unwrap();
    step(plan.advance(None), READ, false);
    step(plan.advance(Some(&reply(tree))), LIST, false);
    step(plan.advance(Some(&reply(WINDOWS))), IMAGE, false);
    plan
}

#[test]
fn vision_requires_the_same_window_and_png_before_sharing_and_before_input() {
    let caption = "Image: window 1x1 px\nWindow 0, App: \"Notes\"\nWindow state (independent samples during capture): onScreen=true; ownerForeground=true.";
    let photo = |text: &str| {
        json!({
            "dir":"reply","type":"step_result","outcome":"ran","is_error":false,"note":"",
            "content":[{"type":"text","text":text},{"type":"image","mimeType":"image/png","data":PNG}]
        })
    };
    let frame = photo(caption);
    let tree = visual(DIGEST);
    let wrong_window = photo(&caption.replace("Window 0", "Window 1"));
    for (source, image) in [(visual(OTHER), &frame), (tree.clone(), &wrong_window)] {
        let mut plan = visual_choice(&source);
        assert_eq!(done(plan.advance(Some(image)))["reason"], "vision_window_unavailable");
    }
    let selected = || {
        let mut plan = visual_choice(&tree);
        let Next::Ask {
            query: Query::Vision,
            fields,
            ..
        } = plan.advance(Some(&frame))
        else {
            panic!("the approved image should permit a bounded choice");
        };
        assert!(!fields.to_string().contains(DIGEST));
        step(plan.advance(Some(&json!({"choice":1}))), IMAGE, false);
        plan
    };
    let mut moved = selected();
    assert_eq!(
        done(moved.advance(Some(&wrong_window)))["reason"],
        "vision_window_changed"
    );
    for stale in [visual(OTHER), tree.replace("Ready", "Saved"), TREE.to_owned()] {
        let mut plan = selected();
        step(plan.advance(Some(&frame)), READ, false);
        assert_eq!(
            done(plan.advance(Some(&reply(&stale))))["reason"],
            "vision_window_changed"
        );
    }
    let mut plan = selected();
    step(plan.advance(Some(&frame)), READ, false);
    step(plan.advance(Some(&reply(&tree))), CLICK, false);
}

#[test]
fn only_a_pending_native_verification_read_gets_approval_time_back() {
    let delay = Duration::from_secs(2);
    let now = Instant::now();
    let mut plan = initial(vec![click()], &visual(DIGEST), "act");
    plan.stage = Stage::Check(now - Duration::from_secs(1));
    plan.credit_approval(delay);
    assert!(matches!(plan.stage, Stage::Check(deadline) if deadline == now + Duration::from_secs(1)));
    plan.stage = Stage::Check(now - Duration::from_secs(3));
    plan.credit_approval(delay);
    assert!(matches!(plan.stage, Stage::Check(deadline) if deadline == now - Duration::from_secs(3)));
    plan.stage = Stage::Poll(now);
    plan.credit_approval(delay);
    assert!(matches!(plan.stage, Stage::Poll(deadline) if deadline == now));
    let mut legacy = initial(vec![click()], TREE, "act");
    legacy.stage = Stage::Check(now);
    legacy.credit_approval(delay);
    assert!(matches!(legacy.stage, Stage::Check(deadline) if deadline == now));
}

#[cfg(windows)]
#[test]
#[ignore = "uses installed English Windows OCR on synthetic pixels, no actual window or provider"]
fn windows_ocr_through_visual_plan_to_an_approved_candidate() {
    use crate::native_agent::{synthetic_observation, OCR_SAMPLE};
    use base64::{engine::general_purpose::STANDARD, Engine};
    let bytes = STANDARD.decode(OCR_SAMPLE).unwrap();
    let mut samples = Vec::new();
    let mut first = None;
    for _ in 0..9 {
        let start = Instant::now();
        let frame = synthetic_observation(&bytes, [182, 68]);
        samples.push(start.elapsed().as_secs_f64() * 1000.);
        assert_eq!(first.get_or_insert_with(|| frame.clone()), &frame);
    }
    let cold = samples.remove(0);
    samples.sort_by(f64::total_cmp);
    println!(
        "Synthetic OCR + index ms (182x68), first {cold:.3}, warm median {:.3}",
        (samples[3] + samples[4]) / 2.
    );
    let (tree, caption) = first.unwrap();
    let label = tree.lines().nth(2).unwrap().strip_prefix("1 visual ").unwrap();
    assert!(label.eq_ignore_ascii_case("OPEN"));
    let action =
        json!({"title":"Open", "kind":"click","element":1,"label":label,"expect":{"kind":"tree_text","text":"Ready"}});
    let choice = json!({"kind":"choose","goal":"Pick a visible option","options":[
        {"when":"Open is visible","action":action},{"when":"Another condition","action":action}]});
    let selected = Selection::External {
        provider: "openai-decisions".into(),
        model: "fixture".into(),
        address: String::new(),
        vision: true,
    };
    let mut plan = Plan::configured(&args(vec![choice]), "t", "act", selected, &Scrubber::fixture()).unwrap();
    step(plan.advance(None), READ, false);
    step(plan.advance(Some(&reply(&tree))), LIST, false);
    step(plan.advance(Some(&reply("app=0 window=1 foreground"))), IMAGE, false);
    let frame = json!({"dir":"reply","type":"step_result","outcome":"ran","note":"","is_error":false,
        "content":[{"type":"text","text":caption},{"type":"image","mimeType":"image/png","data":OCR_SAMPLE}]});
    assert!(matches!(
        plan.advance(Some(&frame)),
        Next::Ask {
            query: Query::Vision,
            ..
        }
    ));
    step(plan.advance(Some(&json!({"choice":1}))), IMAGE, false);
    step(plan.advance(Some(&frame)), READ, false);
    step(plan.advance(Some(&reply(&tree))), CLICK, false);
    step(plan.advance(Some(&reply(""))), READ, false);
    let after = visual(OTHER).replace("Window 0", "Window 1");
    assert_eq!(done(plan.advance(Some(&reply(&after))))["verified"], 1);
}

#[test]
fn visual_status_hints_do_not_send_ordinary_ocr_labels_or_replace_verification() {
    for selection in [
        Selection::Builtin,
        Selection::External {
            provider: "openai-decisions".into(),
            model: "fixture".into(),
            address: String::new(),
            vision: false,
        },
    ] {
        let mut action = click();
        action["expect"] = json!({"kind":"tree_text","text":"Saved"});
        let external = matches!(selection, Selection::External { .. });
        let mut plan = Plan::configured(&args(vec![action]), "t", "act", selection, &Scrubber::fixture()).unwrap();
        step(plan.advance(None), READ, false);
        step(plan.advance(Some(&reply(&visual(DIGEST)))), LIST, false);
        step(plan.advance(Some(&reply(WINDOWS))), CLICK, false);
        step(plan.advance(Some(&reply(""))), READ, false);
        let status = visual(OTHER).replace("Ready", "Loading") + "\n3 visual Private note";
        let mut next = plan.advance(Some(&reply(&status)));
        if external {
            let Next::Ask {
                query: Query::Status,
                fields,
                ..
            } = next
            else {
                panic!("missing external decision")
            };
            assert_eq!(fields, json!({"labels":["Loading"]}));
            next = plan.advance(Some(&json!({"state":"loading"})));
        }
        assert!(matches!(next, Next::Wait(_)));
        step(plan.advance(None), READ, false);
        let report = done(plan.advance(Some(&reply(&visual(OTHER).replace("Ready", "Saved")))));
        assert_eq!(report["verified"], 1);
        assert!(!report.to_string().contains("Private note"));
    }
}
