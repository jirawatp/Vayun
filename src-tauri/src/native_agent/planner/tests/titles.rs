//! The model's title of an input. It stays apart from the action.
use super::*;

const OPEN: &str = "Open the File menu";

fn click() -> Value {
    json!({"version":1,"kind":"click","app":"Notes","x":1,"y":2})
}

fn with(mut action: Value, title: Value) -> String {
    action["title"] = title;
    json!({"action":action}).to_string()
}

#[test]
fn a_title_comes_with_an_input_and_never_becomes_a_part_of_it() {
    let read = |text: &str| turn(&answer(text));
    let titled = read(&with(click(), json!(OPEN)));
    assert!(matches!(titled, Some(Turn::Titled(action, title)) if action == click() && &*title == OPEN));
    // Vayun names a read itself, and an input needs no title.
    let look = json!({"version":1,"kind":"read","app":"Notes"});
    assert!(matches!(read(&with(look.clone(), json!(OPEN))), Some(Turn::Action(action)) if action == look));
    for none in [with(click(), Value::Null), json!({"action":click()}).to_string()] {
        assert!(matches!(read(&none), Some(Turn::Action(action)) if action == click()));
    }
    // It does not make another shape of answer valid.
    let mut raw = click();
    raw["code"] = json!("extra");
    for bad in [
        with(click(), json!(7)),
        with(click(), json!([OPEN])),
        with(raw, json!(OPEN)),
        json!({"action":click(),"title":OPEN}).to_string(),
        json!({"action":click(),"done":OPEN}).to_string(),
    ] {
        assert!(read(&bad).is_none(), "{bad}");
    }
}

#[test]
fn the_title_belongs_to_the_last_input_alone_and_no_request_repeats_it() {
    let token = AtomicBool::new(false);
    let mut planner = Planner::new(&configured("ollama", None), "Open the menu in Notes").unwrap();
    let ask = |planner: &mut Planner, feedback, content: String| {
        planner.next_with(feedback, None, &token, async |_, _, request, _| {
            let (body, expect) = request.text()?;
            let text = body.to_string();
            assert!(
                !text.contains("\\\"title\\\":\\\"Open"),
                "a title stays out of the history"
            );
            let rules = body["messages"][0]["content"].as_str().unwrap();
            for part in [
                "\"title\"",
                "sends, deletes, removes",
                "Send the reply to Mara",
                "is not a read",
            ] {
                assert!(rules.contains(part), "{part}: {rules}");
            }
            expect.read(&content).ok_or(INVALID)
        })
    };
    let look = json!({"action":{"version":1,"kind":"read","app":"Notes"}}).to_string();
    assert!(ask(&mut planner, None, look.clone()).is_ok());
    let input = ask(&mut planner, Some("Notes, 120 x 80"), with(click(), json!(OPEN)));
    assert!(matches!(input, Ok(Turn::Action(action)) if action == click()));
    assert_eq!(planner.words(&click()), Some(OPEN));
    let mut other = click();
    other["x"] = json!(9);
    assert_eq!(planner.words(&other), None);
    let read = ask(&mut planner, Some("Clicked"), look);
    assert!(matches!(read, Ok(Turn::Action(action)) if action["kind"] == "read"));
    assert_eq!(planner.words(&click()), None);
}
