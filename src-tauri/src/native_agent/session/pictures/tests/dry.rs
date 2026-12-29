//! Whole dry runs: the question about the model, the one look at an app, and the plan. The model's answers are written
//! here, and a script stands in for Windows.
use super::{lists::config, *};
use crate::native_agent::{
    desktop::UNREADABLE,
    hosted::{CONTROLS, DRY, REALTIME_HANDOFF},
    planner::scripted::Scripted,
};

const LOCAL: &str = "ollama/llama3.2";
const CHAT: &str = "openai/offline-check";
const SEEN: &str = "Controls\n1 button \"Save\" [20,20,80,30]";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Gets {
    Picture,
    List,
    Caption,
}
use Gets::*;

impl Gets {
    /// What one look asks of Windows.
    fn calls(self) -> &'static [&'static str] {
        match self {
            List => &["list", "read"],
            _ => &["read"],
        }
    }
}

/// The arguments, the model, what a look gives it, and whether another agent asked.
const KINDS: [(&[&str], &str, Gets, bool); 9] = [
    (&["--local-dry"], LOCAL, List, false),
    (&["--local-dry"], LOCAL, Caption, false),
    (&["--local-dry"], LOCAL, List, true),
    (&["--cloud-bar", DRY, PICTURES], CHAT, Picture, false),
    (&["--cloud-bar", DRY, CONTROLS], CHAT, List, false),
    (&["--cloud-bar", DRY], CHAT, Caption, false),
    (&["--cloud-handoff", DRY, PICTURES], CHAT, Picture, true),
    (&["--realtime-bar", DRY, PICTURES], "qwen-omni", Picture, false),
    (&[REALTIME_HANDOFF, DRY, PICTURES], "qwen-omni", Picture, true),
];

fn case(kind: (&[&str], &str, Gets, bool), only: Option<&str>, answers: Vec<Value>, acts: Script) -> Case {
    let (args, model, gets, remote) = kind;
    let mut case = Case::at(config(args, model), acts);
    let engine = &mut case.engine;
    engine.local_bar = (!remote).then(|| -> crate::native_agent::NotePolicy { Arc::new(|_| false) });
    engine.dry_handoff = remote && model == LOCAL;
    engine.one_app = only.map(Into::into);
    engine.lists = gets == List && model == LOCAL;
    engine.scripted = Some(Scripted {
        answers: answers.into(),
        sent: Vec::new(),
    });
    case
}

fn look(app: &str) -> Value {
    json!({"action":{"version":1,"kind":"read","app":app}})
}

fn plan(app: &str) -> Value {
    json!({"plan":[
        {"version":1,"kind":"click","app":app,"x":1,"y":2,"title":"Open File"},
        {"version":1,"kind":"type","app":app,"text":"draft words"}]})
}

fn start(case: &mut Case) -> (Value, String) {
    question(&case.send(json!({"type":"start","text":"Save the note","mode":"dry","ui":["confirm_picture"]})))
}

fn question(trace: &[Value]) -> (Value, String) {
    let ask = trace.last().unwrap().clone();
    assert_eq!(ask["type"], "confirm", "{trace:?}");
    (ask.clone(), ask["question"].as_str().unwrap().to_owned())
}

fn no(case: &mut Case, ask: &Value) -> Vec<Value> {
    case.send(json!({"type":"answer","id":ask["id"],"allow":false}))
}

fn titles(trace: &[Value]) -> Vec<&str> {
    let steps = trace
        .iter()
        .filter(|event| event["type"] == "step" && event["dry"] == true);
    steps.map(|event| event["title"].as_str().unwrap()).collect()
}

fn pictures(case: &mut Case) -> Vec<bool> {
    let sent = case.engine.scripted.take().unwrap().sent;
    sent.iter().map(|sent| sent.picture).collect()
}

/// As the bridge's agent in Dry run: it looks at the screen, then lists what it would do. Here every look is asked for.
#[test]
fn a_dry_run_looks_once_after_a_yes_and_shows_the_whole_plan() {
    for kind in KINDS {
        for only in [None, Some("Notes")] {
            let (_, _, gets, remote) = kind;
            let given = if gets == List { SEEN } else { "Notes, first" };
            let mut case = case(kind, only, vec![look("Notes"), plan("Notes")], vec![Ok(given)]);
            let (ask, first) = start(&mut case);
            for part in ["one dry run", "Up to 3 ", "asked about separately", "No input."] {
                assert!(first.contains(part), "{kind:?} {part}: {first}");
            }
            let what = match gets {
                Picture => "a picture of its window",
                List => "the names, values and places of its controls",
                Caption => "a short caption of its window",
            };
            assert!(first.contains(what), "{kind:?}: {first}");
            assert_eq!(first.contains("“Notes”"), only.is_some(), "{first}");
            assert_eq!(first.contains("MCP"), remote, "{first}");

            let (ask, second) = question(&case.yes(&ask));
            assert!(
                second.contains("Notes") && second.contains("the only look of this dry run"),
                "{second}"
            );
            assert_eq!(second.contains("one picture"), gets == Picture, "{second}");
            assert_eq!(second.contains("names, values and places"), gets == List, "{second}");
            assert!(case.calls().is_empty(), "nothing is read before the yes");

            let trace = case.yes(&ask);
            // Another agent and a task in Private mode get what the bridge showed: the title alone.
            let shown = titles(&trace);
            if remote || only.is_some() {
                assert_eq!(shown, ["Open File", "Preview typing in the focused field"], "{kind:?}");
                assert!(!json!(trace).to_string().contains("draft words"));
            } else {
                assert_eq!(
                    shown,
                    ["Notes · click · “Open File”", "Notes · type the text “draft words”"]
                );
            }
            let end = trace.last().unwrap();
            assert_eq!(
                (&end["type"], &end["summary"]),
                (&json!("done"), &json!("Previewed 2 steps. No input was sent."))
            );
            assert_eq!(case.calls(), gets.calls());
            assert_eq!(pictures(&mut case), [false, gets == Picture]);
            assert!(case.engine.task.is_none());
        }
    }
}

#[test]
fn a_no_to_the_look_leaves_a_plan_made_without_it() {
    for kind in KINDS {
        let mut case = case(kind, None, vec![look("Notes"), plan("Notes")], Vec::new());
        let (ask, _) = start(&mut case);
        let (ask, _) = question(&case.yes(&ask));
        let trace = no(&mut case, &ask);
        assert_eq!(titles(&trace).len(), 2, "{kind:?} {trace:?}");
        let end = trace.last().unwrap();
        assert!(
            end["summary"].as_str().unwrap().contains("without a look at the app"),
            "{end}"
        );
        assert!(case.calls().is_empty(), "{kind:?}");
        let sent = case.engine.scripted.take().unwrap().sent;
        assert_eq!(sent.len(), 2);
        assert!(!sent[1].picture && !sent[1].wire.contains("look at it first"));
    }
}

#[test]
fn a_look_never_leaves_the_picked_app_or_turns_into_an_input_or_a_second_look() {
    for kind in KINDS {
        // Another app in Private mode, and an input at any time.
        for (only, answer) in [
            (Some("Mail"), look("Notes")),
            (
                None,
                json!({"action":{"version":1,"kind":"click","app":"Notes","x":1,"y":2}}),
            ),
            (None, json!({"action":{"version":1,"kind":"list_apps"}})),
        ] {
            let mut case = case(kind, only, vec![answer], Vec::new());
            let (ask, _) = start(&mut case);
            let trace = case.yes(&ask);
            assert_eq!(trace.last().unwrap()["type"], "failed", "{kind:?} {trace:?}");
            assert!(case.calls().is_empty() && case.engine.task.is_none());
        }
        let given = if kind.2 == List { SEEN } else { "Notes, first" };
        let gets = kind.2;
        let mut case = case(kind, None, vec![look("Notes"), look("Notes")], vec![Ok(given)]);
        let (ask, _) = start(&mut case);
        let (ask, _) = question(&case.yes(&ask));
        let trace = case.yes(&ask);
        assert_eq!(trace.last().unwrap()["type"], "failed", "{kind:?} {trace:?}");
        assert_eq!(case.calls(), gets.calls());
    }
}

#[test]
fn a_look_that_fails_is_asked_for_again_with_its_reason_and_an_empty_window_is_planned_without() {
    for kind in KINDS {
        let gets = kind.2;
        let mut case = case(kind, None, vec![look("Notes"), plan("Notes")], vec![Err(BEHIND)]);
        let (ask, _) = start(&mut case);
        let (ask, _) = question(&case.yes(&ask));
        let (ask, again) = question(&case.yes(&ask));
        assert!(again.starts_with("The last step did not run:"), "{kind:?} {again}");
        assert!(again.contains(BEHIND) && again.contains("the only look"), "{again}");
        assert_eq!(titles(&no(&mut case, &ask)).len(), 2, "{kind:?}");
        assert_eq!(case.calls(), gets.calls());
    }
    let kind = KINDS[0];
    let mut case = case(kind, None, vec![look("Notes"), plan("Notes")], vec![Err(UNREADABLE)]);
    let (ask, _) = start(&mut case);
    let (ask, _) = question(&case.yes(&ask));
    let trace = case.yes(&ask);
    assert_eq!(titles(&trace).len(), 2, "{trace:?}");
    assert!(trace.last().unwrap()["summary"]
        .as_str()
        .unwrap()
        .contains("without a look"));
}

#[test]
fn a_pause_at_the_look_asks_about_the_model_again_and_then_about_a_new_look() {
    for kind in KINDS {
        let gets = kind.2;
        let given = if gets == List { SEEN } else { "Notes, first" };
        let answers = vec![look("Notes"), look("Notes"), plan("Notes")];
        let mut case = case(kind, None, answers, vec![Ok(given)]);
        let (first, _) = start(&mut case);
        let (old, _) = question(&case.yes(&first));
        case.send(json!({"type":"pause"}));
        let (again, asks) = question(&case.send(json!({"type":"resume"})));
        assert!(asks.contains("one dry run"), "{kind:?} {asks}");
        assert!(case.yes(&old).is_empty(), "the old question is void");
        let (look, asks) = question(&case.yes(&again));
        assert!(asks.contains("the only look"), "{kind:?} {asks}");
        assert_eq!(titles(&case.yes(&look)).len(), 2);
        assert_eq!(case.calls(), gets.calls());
        assert_eq!(pictures(&mut case), [false, false, gets == Picture]);
    }
}
