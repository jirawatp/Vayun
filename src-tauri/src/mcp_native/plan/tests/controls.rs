//! Plans on the controls that the driver of this program lists. The text is
//! what `native_agent/desktop/elements.rs` renders, and its tests compare it
//! with the same file.
use super::*;

const SHOWN: &str = include_str!("controls.txt");
const THERE: &str = "app=0 window=3 'Notes'";

fn item(kind: &str, element: u32, label: &str, expect: Value) -> Value {
    let mut item = json!({"kind":kind,"title":"Do it","element":element,"label":label,"expect":expect});
    if kind == "type" {
        item["text"] = json!("a");
    }
    item
}

fn code(element: u32, call: &str) -> String {
    format!(r#"computer.app("Notes").element({element}).{call}"#)
}

#[test]
fn a_plan_uses_roles_labels_and_states_of_real_controls() {
    let on = json!({"kind":"tree_text","text":"[x] checkbox Wrap text"});
    let steps = vec![
        item("click", 3, "[ ] checkbox Wrap text", on),
        item("type", 4, "Search", json!({"kind":"tree_text","text":"Value: \"a\""})),
        item("click", 1, "Open file", json!({"kind":"screen_change"})),
    ];
    let mut plan = initial(steps, SHOWN, "act");
    step(plan.advance(Some(&reply(THERE))), &code(3, "click()"), false);
    step(plan.advance(Some(&reply("Input dispatched."))), READ, false);
    // The same list again proves nothing.
    assert!(matches!(plan.advance(Some(&reply(SHOWN))), Next::Wait(_)));
    step(plan.advance(None), READ, false);
    let wrapped = SHOWN.replace("[ ] checkbox", "[x] checkbox");
    // Its value changes while somebody types, and its label does not.
    step(
        plan.advance(Some(&reply(&wrapped))),
        &code(4, r#"type_text("a")"#),
        false,
    );
    step(plan.advance(Some(&reply("Input dispatched."))), READ, false);
    let typed = wrapped.replace(r#""draft \"1\"""#, r#""a""#);
    step(plan.advance(Some(&reply(&typed))), &code(1, "click()"), false);
    step(plan.advance(Some(&reply("Input dispatched."))), READ, false);
    let result = done(plan.advance(Some(&reply(&typed.replace("Second", "Third")))));
    assert_eq!(
        (result["complete"].clone(), result["verified"].clone()),
        (json!(true), json!(3))
    );
}

#[test]
fn a_switch_needs_its_new_state_and_a_moved_number_stops_the_plan() {
    let change = json!({"kind":"screen_change"});
    for (element, label) in [
        (3, "[ ] checkbox Wrap text"),
        (7, "[x] radio button Left"),
        (8, "[-] toggle button Bold"),
    ] {
        let mut plan = initial(vec![item("click", element, label, change.clone())], SHOWN, "act");
        assert_eq!(done(plan.advance(Some(&reply(THERE))))["reason"], "element_label");
    }
    let steps = vec![
        item("click", 1, "Open file", change.clone()),
        item("click", 9, "combo box (collapsed) Size", change),
    ];
    let mut plan = initial(steps, SHOWN, "act");
    step(plan.advance(Some(&reply(THERE))), &code(1, "click()"), false);
    step(plan.advance(Some(&reply("Input dispatched."))), READ, false);
    let result = done(plan.advance(Some(&reply(&SHOWN.replace("(collapsed)", "(expanded)")))));
    assert_eq!(result["steps"][1]["result"], "target changed");
}

#[test]
fn a_list_with_a_gap_is_not_enough_for_a_plan() {
    let steps = || vec![item("click", 1, "Open file", json!({"kind":"screen_change"}))];
    let partial = SHOWN.replace("Tree: full", "Tree: partial, some controls were left out");
    let mut plan = Plan::new(&args(steps()), "t1", "act").unwrap();
    step(plan.advance(None), READ, false);
    assert_eq!(
        done(plan.advance(Some(&reply(&partial))))["reason"],
        "incomplete_observation"
    );
}

#[test]
fn a_protected_field_and_a_risky_word_get_their_own_warning() {
    let change = json!({"kind":"screen_change"});
    let steps = vec![item("type", 5, "text field PIN, Protected: true", change.clone())];
    let mut plan = initial(steps, SHOWN, "act");
    step(plan.advance(Some(&reply(THERE))), &code(5, r#"type_text("a")"#), true);
    let steps = vec![item("click", 1, "Delete file", change)];
    let mut plan = initial(steps, &SHOWN.replace("Open file", "Delete file"), "act");
    step(plan.advance(Some(&reply(THERE))), &code(1, "click()"), true);
}

#[test]
fn recognized_text_says_that_it_is_no_list_of_controls() {
    let noted = visual(DIGEST).replace("\nTree: full", &format!("\n{RECOGNIZED}\nTree: full"));
    assert_ne!(noted, visual(DIGEST));
    let mut plan = initial(vec![click()], &noted, "act");
    step(plan.advance(Some(&reply(WINDOWS))), CLICK, false);
    // Any other line there is not from this worker.
    let other = noted.replace("(OCR)", "(ocr)");
    let mut plan = Plan::new(&args(vec![click()]), "t1", "act").unwrap();
    step(plan.advance(None), READ, false);
    assert_eq!(
        done(plan.advance(Some(&reply(&other))))["reason"],
        "incomplete_observation"
    );
}

#[test]
fn the_time_of_a_question_does_not_count_against_a_check_of_controls() {
    let mut plan = initial(
        vec![item("click", 1, "Open file", json!({"kind":"screen_change"}))],
        SHOWN,
        "act",
    );
    let now = Instant::now();
    plan.stage = Stage::Check(now);
    plan.credit_approval(Duration::from_secs(2));
    assert!(matches!(plan.stage, Stage::Check(deadline) if deadline > now));
}

#[test]
fn a_decision_model_never_gets_the_status_of_a_covered_window() {
    for covered in [false, true] {
        let shown = match covered {
            true => SHOWN.replace(CONTROLS, &format!("{CONTROLS}{COVERED}")),
            false => SHOWN.to_owned(),
        };
        let steps = vec![item(
            "click",
            1,
            "Open file",
            json!({"kind":"tree_text","text":"Opened"}),
        )];
        let mut plan = Plan::new(&args(steps), "t1", "act").unwrap();
        plan.selection = advised_plan().selection;
        step(plan.advance(None), READ, false);
        step(plan.advance(Some(&reply(&shown))), LIST, false);
        step(plan.advance(Some(&reply(THERE))), &code(1, "click()"), false);
        step(plan.advance(Some(&reply("Input dispatched."))), READ, false);
        let next = plan.advance(Some(&reply(&format!("{}\n\t10 status bar Saved", shown.trim_end()))));
        match next {
            Next::Ask { fields, .. } => assert_eq!((covered, fields), (false, json!({"labels":["Saved"]}))),
            Next::Wait(_) => assert!(covered),
            _ => panic!("neither asked nor waited"),
        }
    }
}
