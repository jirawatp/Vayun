//! A plan for a window that is known from its picture alone. The picture can
//! change for many reasons, so it is no proof that something was submitted.
use super::*;

const FORM: &str = "1 visual One\n2 status Ready\n3 visual Send message\n4 visual ชำระเงิน\n5 visual [x] Wrap text";

fn shown(digest: &str, rows: &str) -> String {
    format!("Window 0, App: \"Notes\"; Visual: {digest}\n{PIXELS}\nTree: full\n{rows}")
}

fn item(kind: &str, element: u64, label: &str, expect: Value) -> Value {
    let mut item = json!({"kind":kind,"title":"Go on","element":element,"label":label,"expect":expect});
    match kind {
        "key" | "type" => item["text"] = "Return".into(),
        "scroll" => item["direction"] = "down".into(),
        _ => {}
    }
    item
}

fn change() -> Value {
    json!({"kind":"screen_change"})
}

fn text(expected: &str) -> Value {
    json!({"kind":"tree_text","text":expected})
}

#[test]
fn a_changed_picture_never_proves_a_submission() {
    let mut marked = item("click", 1, "One", change());
    marked["risky"] = json!(true);
    let mut titled = item("click", 1, "One", change());
    titled["title"] = json!("Submit the order");
    let mut chord = item("key", 1, "One", change());
    chord["text"] = json!("ctrl+Enter");
    let mut space = chord.clone();
    space["text"] = json!("space");
    for unproven in [
        item("click", 3, "Send message", change()),
        item("double_click", 4, "ชำระเงิน", change()),
        item("key", 1, "One", change()),
        marked,
        titled,
        chord,
        space,
    ] {
        // It ends the whole plan before its first input, wherever it is.
        for steps in [
            vec![unproven.clone()],
            vec![item("click", 1, "One", change()), unproven.clone()],
        ] {
            let mut plan = initial(steps, &shown(DIGEST, FORM), "act");
            let report = done(plan.advance(Some(&reply(WINDOWS))));
            assert_eq!(
                (&report["outcome"], &report["reason"]),
                (&json!("not_run"), &json!("needs_tree_text"))
            );
            assert_eq!(report["steps"], json!([]));
            let note = report["note"].as_str().unwrap();
            assert!(
                note.contains("Visible pixels only") && note.contains("tree_text"),
                "{note}"
            );
            assert!(!report.to_string().contains("message"));
            assert_eq!(done(plan.advance(None))["complete"], false);
        }
        // With text to look for the same step is a step like any other.
        let mut proven = unproven.clone();
        proven["expect"] = text("Sent");
        let mut plan = initial(vec![proven], &shown(DIGEST, FORM), "act");
        assert!(matches!(plan.advance(Some(&reply(WINDOWS))), Next::Step { .. }));
        // Where the app was asked, the rules are the ones it always had.
        let asked = visual(DIGEST).replace("1 visual One\n2 status Ready", FORM);
        let mut plan = initial(vec![unproven.clone()], &asked, "act");
        assert!(
            matches!(plan.advance(Some(&reply(WINDOWS))), Next::Step { .. }),
            "{unproven}"
        );
        // A plan that is only shown sends nothing and proves nothing.
        let mut plan = initial(vec![unproven], &shown(DIGEST, FORM), "dry");
        assert!(matches!(plan.advance(Some(&reply(WINDOWS))), Next::Step { .. }));
    }
}

#[test]
fn a_submission_is_verified_only_by_its_new_text_in_the_same_window() {
    let start = || {
        let steps = vec![item("click", 3, "Send message", text("Message sent"))];
        let mut plan = initial(steps, &shown(DIGEST, FORM), "act");
        step(
            plan.advance(Some(&reply(WINDOWS))),
            r#"computer.app("Notes").element(3).click()"#,
            true,
        );
        step(plan.advance(Some(&reply(""))), READ, false);
        plan
    };
    // A spinner, another line and a moved window change the picture and prove nothing.
    for rows in [
        FORM.to_owned(),
        FORM.replace("Ready", "Loading"),
        format!("{FORM}\n6 visual Message"),
    ] {
        let mut plan = start();
        assert!(matches!(
            plan.advance(Some(&reply(&shown(OTHER, &rows)))),
            Next::Wait(_)
        ));
    }
    let sent = format!("{FORM}\n6 visual Message sent");
    assert_eq!(
        done(start().advance(Some(&reply(&shown(OTHER, &sent)))))["outcome"],
        "verified"
    );
    // The text in the same picture, in another window or in a list of controls is no answer to it.
    for elsewhere in [
        shown(OTHER, &sent).replace("Window 0", "Window 1"),
        "Window 0, App: \"Notes\"\nTree: full\n1 text Message sent".to_owned(),
    ] {
        assert_eq!(done(start().advance(Some(&reply(&elsewhere))))["complete"], false);
    }
    assert!(matches!(
        start().advance(Some(&reply(&shown(DIGEST, &sent)))),
        Next::Wait(_)
    ));
}

/// The words that only a list of controls has. The client learns why.
#[test]
fn a_step_for_a_control_or_a_state_is_refused_with_its_reason() {
    for wrong in [
        item("click", 1, "button One", change()),
        item("click", 3, "text field Send message", text("Sent")),
        // A picture says nothing about the state of a switch.
        item("click", 5, "[x] Wrap text", change()),
        item("click", 9, "One", change()),
    ] {
        let mut plan = initial(vec![wrong], &shown(DIGEST, FORM), "act");
        let report = done(plan.advance(Some(&reply(WINDOWS))));
        assert_eq!(
            (&report["outcome"], &report["reason"]),
            (&json!("not_run"), &json!("element_label"))
        );
        assert!(report["note"]
            .as_str()
            .unwrap()
            .contains("no controls, roles or states"));
    }
    // Elsewhere the words stay as they were.
    let mut plan = initial(vec![item("click", 1, "button One", change())], &visual(DIGEST), "act");
    assert_eq!(done(plan.advance(Some(&reply(WINDOWS))))["note"], REVIEW);
}

#[test]
fn steps_that_submit_nothing_still_take_a_changed_picture() {
    let mut tab = item("key", 1, "One", change());
    tab["text"] = json!("Tab");
    let mut typed = item("type", 1, "One", change());
    typed["text"] = json!("submit");
    for harmless in [
        item("click", 1, "One", change()),
        item("scroll", 1, "One", change()),
        tab,
        typed,
    ] {
        let mut plan = initial(vec![harmless.clone()], &shown(DIGEST, FORM), "act");
        assert!(
            matches!(plan.advance(Some(&reply(WINDOWS))), Next::Step { .. }),
            "{harmless}"
        );
        step(plan.advance(Some(&reply(""))), READ, false);
        assert!(matches!(
            plan.advance(Some(&reply(&shown(DIGEST, FORM)))),
            Next::Wait(_)
        ));
        step(plan.advance(None), READ, false);
        assert_eq!(
            done(plan.advance(Some(&reply(&shown(OTHER, FORM)))))["outcome"],
            "verified"
        );
    }
}

/// Any other plan would only pay for them.
#[test]
fn the_lists_of_words_are_read_only_with_pixels_only() {
    let reads = |frame: &str| {
        let before = risk::READ.get();
        let mut titled = item("click", 1, "One", change());
        titled["title"] = json!("Submit the order");
        let mut plan = initial(vec![titled], frame, "act");
        let asked = matches!(plan.advance(Some(&reply(WINDOWS))), Next::Step { .. });
        (asked, risk::READ.get() > before)
    };
    assert_eq!(reads(&visual(DIGEST)), (true, false));
    assert_eq!(reads(&shown(DIGEST, FORM)), (false, true));
}
