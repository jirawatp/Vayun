//! Written answers in place of a model, and written lists in place of a window.
use super::*;
use crate::native_agent::{
    background_drive::{BAR, EDITOR_BAR, GESTURE_BAR, HANDOFF_MULTI_EDITOR, MULTI_EDITOR_BAR},
    hosted,
};
use std::cell::RefCell;

const FORM: &str = "Window of \"Notes\", 320x280 pixels.\n1 button \"Save\" [20,20,80,30]\n2 text field \"Title\" [20,60,150,24], focused, value \"Draft\"\n3 list \"Files\" [20,90,150,150]";
/// The same window later. The button has another number, and Save is not where it was.
const LATER: &str = "Window of \"Notes\", 320x280 pixels.\n1 text field \"Title\" [20,60,150,24], focused, value \"Draft\"\n4 button \"Save\" [20,20,80,30]\n5 button \"Close\" [120,20,80,30]";

fn launch(args: &[&str]) -> Invocation {
    let hosted = args.iter().any(|arg| arg.starts_with("--cloud"));
    let model = if hosted {
        "openai/offline-check"
    } else {
        "ollama/llama3.2"
    };
    Invocation {
        program: Default::default(),
        cwd: Default::default(),
        args: std::iter::once(&"--native-agent")
            .chain(args)
            .map(|arg| arg.to_string())
            .collect(),
        env: crate::model_ref::ModelRef::parse(model).unwrap().env().into(),
    }
}

fn planner(args: &[&str]) -> Planner {
    let launch = launch(args);
    let mut planner = Planner::new(&launch, "Write Budget, Plan, Notes or More into the title and save it").unwrap();
    if hosted::worker(&launch).is_none() {
        assert!(works_with(&launch), "{args:?}");
        planner.enable_lists().unwrap();
    }
    assert!(planner.lists() && !planner.sees());
    planner
}

fn read_notes() -> Value {
    json!({"action":{"version":1,"kind":"read","app":"Notes"}})
}

fn input(kind: &str, element: u64) -> Value {
    json!({"action":{"version":1,"kind":kind,"app":"Notes","element":element}})
}

fn write(text: &str, element: u64) -> Value {
    let mut action = input("type", element);
    action["action"]["text"] = json!(text);
    action
}

type Step = Result<Turn, &'static str>;

/// One request. With a list it follows an approved read.
fn step(planner: &mut Planner, list: Option<&str>, answer: Value) -> (Step, Value) {
    if let Some(list) = list {
        planner.show_list(WindowList::fixture("Notes", list));
    }
    let sent = RefCell::new(Value::Null);
    let turn = planner.next_with(
        list.map(|_| READ),
        None,
        &AtomicBool::new(false),
        async |_, _, request, _| {
            let (body, expect) = request.text()?;
            sent.replace(body);
            expect.read(&answer.to_string()).ok_or(INVALID)
        },
    );
    (turn, sent.into_inner())
}

fn action(step: Step) -> Value {
    match step {
        Ok(Turn::Action(action)) => action,
        Ok(_) => panic!("no action"),
        Err(reason) => panic!("{reason}"),
    }
}

/// What the model reads: the rules and the request.
fn parts(body: &Value) -> (String, Value) {
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    let text = |at: usize| messages[at]["content"].as_str().unwrap();
    (text(0).to_owned(), serde_json::from_str(text(1)).unwrap())
}

const KINDS: [&[&str]; 4] = [
    &["--local-act"],
    &[MULTI_EDITOR_BAR],
    &["--cloud-bar", hosted::CONTROLS],
    &["--cloud-bar", hosted::CONTROLS, MULTI_EDITOR_BAR],
];

#[test]
fn a_list_goes_with_one_request_and_a_step_keeps_what_it_was_for() {
    for args in KINDS {
        let mut planner = planner(args);
        let (first, body) = step(&mut planner, None, read_notes());
        // Whatever kind of read was asked for, it is the one for a list.
        assert_eq!(
            action(first),
            json!({"version":1,"kind":"read","app":"Notes","view":"tree"})
        );
        assert!(parts(&body).1.get("window").is_none());

        let (click, body) = step(&mut planner, Some(FORM), input("click", 1));
        assert_eq!(action(click)["element"], 1);
        let (rules, request) = parts(&body);
        assert!(rules.contains("untrusted data") && rules.contains("Never use an older number"));
        assert_eq!(request["window"], FORM);

        // Its check is proposed here, without a request.
        let check = planner.verification("Clicked", &AtomicBool::new(false));
        assert_eq!(action(check)["view"], "tree");
        let (done, body) = step(&mut planner, Some(LATER), json!({"done":"Saved"}));
        assert!(matches!(done, Ok(Turn::Done(_))), "{args:?}");
        let (_, request) = parts(&body);
        assert_eq!(request["window"], LATER);
        // The first list is gone. The step has its control, and no number that now means another one.
        assert!(!body.to_string().contains("Files"), "{args:?}");
        let steps = request["recent_steps"].as_array().unwrap();
        assert_eq!(steps[1]["on"], "button \"Save\" [20,20,80,30]");
        assert!(steps[1]["action"].get("element").is_none(), "{steps:?}");
        assert_eq!(steps[0]["feedback"], READ);
    }
}

#[test]
fn an_input_in_a_covered_window_needs_a_number_from_the_read_just_before_it() {
    let after_read = |answer: Value| {
        let mut planner = planner(&[MULTI_EDITOR_BAR]);
        action(step(&mut planner, None, read_notes()).0);
        step(&mut planner, Some(FORM), answer).0
    };
    for good in [
        input("click", 1),
        input("double_click", 1),
        input("right_click", 1),
        json!({"action":{"version":1,"kind":"scroll","app":"Notes","element":3,"direction":"down"}}),
        write("Budget", 2),
        json!({"action":{"version":1,"kind":"key","app":"Notes","element":2,"text":"End"}}),
        read_notes(),
        json!({"done":"Nothing to do"}),
    ] {
        assert!(after_read(good.clone()).is_ok(), "{good}");
    }
    let mut elsewhere = input("click", 1);
    elsewhere["action"]["app"] = json!("Mail");
    for bad in [
        json!({"action":{"version":1,"kind":"click","app":"Notes","x":4,"y":4}}),
        json!({"action":{"version":1,"kind":"click","app":"Notes","element":1,"x":4,"y":4}}),
        json!({"action":{"version":1,"kind":"type","app":"Notes","text":"Budget"}}),
        json!({"action":{"version":1,"kind":"key","app":"Notes","element":2,"text":"ctrl+s"}}),
        json!({"action":{"version":1,"kind":"key","app":"Notes","element":2,"text":"Return"}}),
        json!({"action":{"version":1,"kind":"activate","app":"Notes"}}),
        json!({"action":{"version":1,"kind":"open","app":"Notes"}}),
        json!({"action":{"version":1,"kind":"list_apps"}}),
        json!({"action":{"version":1,"kind":"drag","app":"Notes","element":1,"to_x":1,"to_y":2}}),
        write("Budget\n", 2),
        write("", 2),
        input("click", 0),
        elsewhere,
    ] {
        assert!(after_read(bad.clone()).is_err(), "{bad}");
    }
    // Without a read, or after one that gave no list, there is no number.
    let mut early = planner(&[MULTI_EDITOR_BAR]);
    assert!(step(&mut early, None, input("click", 1)).0.is_err());
    let mut empty = planner(&[MULTI_EDITOR_BAR]);
    action(step(&mut empty, None, read_notes()).0);
    let go = AtomicBool::new(false);
    let unread = empty.next_with(Some(READ), None, &go, async |_, _, _, _| panic!("no list, no request"));
    assert_eq!(unread.err(), Some(READ_FIRST));
}

#[test]
fn a_list_of_another_app_never_reaches_the_model() {
    for args in KINDS {
        let mut planner = planner(args);
        action(step(&mut planner, None, read_notes()).0);
        planner.show_list(WindowList::fixture("Mail", FORM));
        let go = AtomicBool::new(false);
        let turn = planner.next_with(Some(READ), None, &go, async |_, _, _, _| panic!("nothing is sent"));
        assert_eq!(turn.err(), Some(READ_FIRST), "{args:?}");
    }
}

#[test]
fn the_same_input_to_the_same_control_is_refused_under_any_number() {
    let clicked = |again: Value, list: &str| {
        let mut planner = planner(&[GESTURE_BAR]);
        action(step(&mut planner, None, read_notes()).0);
        action(step(&mut planner, Some(FORM), input("click", 1)).0);
        action(planner.verification("Clicked", &AtomicBool::new(false)));
        step(&mut planner, Some(list), again).0
    };
    assert!(clicked(input("click", 4), LATER).is_err());
    // The number is the same one, but it now means something else.
    assert!(clicked(input("click", 1), LATER).is_ok());
    assert!(clicked(input("click", 5), LATER).is_ok());
    assert!(clicked(input("right_click", 4), LATER).is_ok());
}

#[test]
fn edits_keep_their_limit_and_what_was_typed_leaves_the_record() {
    for (flag, most) in [
        (BAR, 0),
        (GESTURE_BAR, 0),
        (EDITOR_BAR, 1),
        (MULTI_EDITOR_BAR, 3),
        (HANDOFF_MULTI_EDITOR, 3),
    ] {
        let mut planner = planner(&[flag]);
        action(step(&mut planner, None, read_notes()).0);
        for (at, text) in ["Budget", "Plan", "Notes", "More"].into_iter().enumerate() {
            let (typed, body) = step(&mut planner, Some(FORM), write(text, 2));
            let (rules, request) = parts(&body);
            assert_eq!(rules.contains("Kind type with text"), at < most, "{flag} {at}");
            assert!(!request["recent_steps"].to_string().contains("Budget"));
            if at == most {
                assert!(typed.is_err(), "{flag} {at}");
                break;
            }
            assert_eq!(action(typed)["text"], text);
            action(planner.verification("Typed", &AtomicBool::new(false)));
        }
    }
    // The very same edit does not run twice, in whatever field.
    let mut again = planner(&[MULTI_EDITOR_BAR]);
    action(step(&mut again, None, read_notes()).0);
    action(step(&mut again, Some(FORM), write("Budget", 2)).0);
    action(again.verification("Typed", &AtomicBool::new(false)));
    assert!(step(&mut again, Some(FORM), write("Budget", 2)).0.is_err());
}

#[test]
fn in_front_a_model_may_also_name_apps_keys_and_places() {
    for good in [
        write("Two\nlines", 2),
        json!({"action":{"version":1,"kind":"key","app":"Notes","text":"ctrl+s"}}),
        json!({"action":{"version":1,"kind":"click","app":"Notes","x":4,"y":4}}),
        json!({"action":{"version":1,"kind":"activate","app":"Mail"}}),
        json!({"action":{"version":1,"kind":"list_apps"}}),
    ] {
        let mut planner = planner(&["--local-act"]);
        action(step(&mut planner, None, read_notes()).0);
        assert!(step(&mut planner, Some(FORM), good.clone()).0.is_ok(), "{good}");
    }
    for bad in [
        json!({"action":{"version":1,"kind":"click","app":"Notes","element":1,"x":4,"y":4}}),
        json!({"action":{"version":1,"kind":"read","app":"Notes","view":"tree","full":true}}),
        json!({"action":{"version":1,"kind":"run","app":"Notes","element":1}}),
        json!({"action":{"version":1,"kind":"click","app":"Notes","element":1,"note":"x"}}),
    ] {
        let mut planner = planner(&["--local-act"]);
        action(step(&mut planner, None, read_notes()).0);
        assert!(step(&mut planner, Some(FORM), bad.clone()).0.is_err(), "{bad}");
    }
}

#[test]
fn a_model_without_lists_can_name_no_control() {
    let mut planner = Planner::new(&launch(&["--local-act"]), "Save the note").unwrap();
    action(step(&mut planner, None, read_notes()).0);
    let go = AtomicBool::new(false);
    let turn = planner.next_with(Some("Window: Notes"), None, &go, async |_, _, request, _| {
        let (body, expect) = request.text()?;
        assert!(!body.to_string().contains("number role"));
        expect.read(&input("click", 1).to_string()).ok_or(INVALID)
    });
    assert!(turn.is_err());
}

#[test]
fn a_guide_gets_a_list_for_each_step_and_its_rules_say_so() {
    let mut planner = planner(&["--local-preview"]);
    planner.enable_guide();
    let (first, body) = step(&mut planner, None, read_notes());
    assert_eq!(action(first)["view"], "tree");
    assert!(!parts(&body).0.contains("caption"));
    let next = json!({"app":"Notes","step":{"title":"Click Save","element":2}});
    let (shown, body) = step(&mut planner, Some(FORM), next);
    let Ok(Turn::GuideStep(shown)) = shown else {
        panic!("no step")
    };
    assert_eq!((shown.title.as_str(), shown.place), ("Click Save", Place::Element(2)));
    let (rules, request) = parts(&body);
    // Every sentence about a caption has one about the list in its place.
    assert!(
        !rules.contains("caption") && rules.contains("the field window"),
        "{rules}"
    );
    assert_eq!(request["window"], FORM);
    assert_eq!(planner.step_followed().unwrap()["view"], "tree");
}

#[test]
fn pictures_dry_runs_and_other_workers_get_no_lists() {
    for args in [
        &["--local-act"][..],
        &["--local-preview"],
        &["--handoff-text"],
        &[BAR],
        &[HANDOFF_MULTI_EDITOR],
    ] {
        assert!(works_with(&launch(args)), "{args:?}");
    }
    for args in [
        &["--local-dry"][..],
        &["--local-visual"],
        &["--restricted"],
        &["--fake"],
        &["--cloud-bar"],
        &["--cloud-bar", hosted::PICTURES],
        &["--cloud-bar", hosted::CONTROLS],
        &["--local-act", "--local-act"],
        &[],
    ] {
        assert!(!works_with(&launch(args)), "{args:?}");
    }
    let dry = Planner::new(&launch(&["--local-dry"]), "Save the note")
        .unwrap()
        .enable_lists();
    assert!(dry.is_err());
    let mut late = planner(&["--local-act"]);
    action(step(&mut late, None, read_notes()).0);
    assert!(late.enable_lists().is_err());
}

#[test]
fn a_private_task_looks_at_its_app_first_and_names_no_other() {
    let mut quick = Planner::new(&launch(&["--local-act"]), "Summarize Notes").unwrap();
    quick.confine("Notes");
    quick.enable_lists().unwrap();
    let go = AtomicBool::new(false);
    let first = quick.next_with(None, None, &go, async |_, _, _, _| {
        panic!("no request for the first look")
    });
    assert_eq!(
        action(first),
        json!({"version":1,"kind":"read","app":"Notes","view":"tree"})
    );
    let mut other = input("click", 1);
    other["action"]["app"] = json!("Mail");
    assert!(step(&mut quick, Some(FORM), other).0.is_err());
}
