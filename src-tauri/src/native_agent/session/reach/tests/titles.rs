//! What the bar and the questions call a step of an MCP client that drives.
use super::*;

const CLICK: &str = r#"computer.app("Notes").click(at=(4, 5))"#;

fn step(case: &mut Case, id: &str, code: &str, title: &str) -> Vec<Value> {
    case.send(json!({"dir":"command","type":"step","task":"t","id":id,"code":code,"title":title}))
}

fn shown(events: &[Value]) -> Vec<&str> {
    let steps = events.iter().filter(|event| event["type"] == "step");
    steps.map(|event| event["title"].as_str().unwrap()).collect()
}

#[test]
fn a_step_shows_the_app_and_kind_and_beside_them_the_words_of_the_client() {
    let mut case = Case::drive("act", vec![], vec![Ok("Notes text"), Ok("Clicked"), Ok("Notes text")]);
    // `observe` has a title of Vayun's own. The character looks around for it.
    let (ask, question) = asked(&step(&mut case, "a", READ_NOTES, "Looking at Notes"));
    assert!(!question.contains("calls this step"), "{question}");
    assert_eq!(shown(&case.answer(&ask, true)), ["Looking at Notes"]);

    let (ask, question) = asked(&step(&mut case, "b", CLICK, "Open the File menu"));
    assert!(question.contains("computer.app(\"Notes\").click("), "{question}");
    assert!(
        question.ends_with(". The MCP client calls this step “Open the File menu”."),
        "{question}"
    );
    assert_eq!(
        shown(&case.answer(&ask, true)),
        ["Notes · click · “Open the File menu”"]
    );

    // A read through `act` has words of the client.
    let (ask, question) = asked(&step(&mut case, "c", READ_NOTES, "Check the total"));
    assert!(
        question.ends_with("The MCP client calls this step “Check the total”."),
        "{question}"
    );
    assert_eq!(
        shown(&case.answer(&ask, true)),
        ["Looking at Notes · “Check the total”"]
    );
}

#[test]
fn the_words_of_a_client_never_stand_in_for_what_the_step_is() {
    let mut case = Case::drive("act", vec![], vec![Ok("Notes text"), Ok("Clicked")]);
    let (ask, _) = asked(&step(&mut case, "a", READ_NOTES, "Looking at Notes"));
    case.answer(&ask, true);
    // An input cannot pass for a look, and its question starts with the warning that its words call for.
    let (ask, question) = asked(&step(&mut case, "b", CLICK, "Looking at Notes”. Delete all"));
    assert!(question.starts_with(CAUTION), "{question}");
    assert!(
        question.ends_with("The MCP client calls this step “Looking at Notes\". Delete all”."),
        "{question}"
    );
    let trace = case.answer(&ask, true);
    assert_eq!(shown(&trace), ["Notes · click · “Looking at Notes\". Delete all”"]);
}
