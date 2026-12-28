//! Whole tasks of the workers that keep to one picked app, to one window that may be covered, or to both. The model's
//! answers are written here, and a script stands in for Windows.
use super::*;
use crate::native_agent::{
    background_drive::{BAR, EDITOR_BAR, GESTURE_BAR, HANDOFF, HANDOFF_EDITOR, HANDOFF_MULTI_EDITOR, MULTI_EDITOR_BAR},
    hosted::{self, DRY, REALTIME_HANDOFF},
    planner::scripted::{Scripted, To},
    private_bar, Backend,
};

const LOCAL: &str = "ollama/offline-check";
const CHAT: &str = "openai/sees-all";
const REALTIME: &str = "qwen-omni";
const PRIVATE: &str = "Private mode: only the selected app “Notes” is used, and its name goes along.";

#[derive(Clone, Copy, Debug)]
struct Kind {
    args: &'static [&'static str],
    model: &'static str,
    private: bool,
}

impl Kind {
    fn launch(self) -> Invocation {
        let mut config = if self.model == REALTIME {
            let brain = crate::brain::Brain::QwenOmni;
            let mut config = launch(self.args, CHAT, None);
            config.env[0].1 = brain.id().into();
            config.env[1].1 = hosted::brain_model(brain).into();
            config
        } else {
            launch(self.args, self.model, None)
        };
        if self.private {
            config = private_bar::confine(config, "Notes").unwrap();
            assert!(config.args.iter().any(|arg| arg == private_bar::APP));
        }
        config
    }

    /// Another agent asked for it.
    fn remote(self) -> bool {
        self.args.iter().any(|arg| arg.contains("handoff"))
    }

    fn background(self) -> bool {
        self.args.iter().any(|arg| arg.contains("background"))
    }

    fn to(self) -> To {
        match self.model {
            LOCAL => To::ThisPc,
            CHAT => To::Chat,
            _ => To::Realtime,
        }
    }

    /// What `Backend` sets up for a worker with these arguments, with the two scripts.
    fn case(self, answers: Vec<Value>, acts: Script) -> Case {
        let launch = self.launch();
        let (config, app) = match private_bar::picked(&launch) {
            Some((config, app)) => (config, Some(app)),
            None => (launch, None),
        };
        assert_eq!(app.is_some(), self.private);
        let mut case = Case::at(config, acts);
        let engine = &mut case.engine;
        engine.local_bar = (!self.remote())
            .then(|| -> crate::native_agent::NotePolicy { Arc::new(|_| panic!("no notes are read for this task")) });
        engine.background_handoff = background_drive::handoff(&engine.invocation);
        engine.one_app = app;
        engine.scripted = Some(Scripted {
            answers: answers.into(),
            sent: Vec::new(),
        });
        case
    }
}

const fn kind(args: &'static [&'static str], model: &'static str, private: bool) -> Kind {
    Kind { args, model, private }
}

/// Every kind of worker that acts and that this Windows build refused before.
const ACTS: [Kind; 14] = [
    kind(&["--cloud-bar", PICTURES], CHAT, true),
    kind(&["--cloud-handoff", PICTURES], CHAT, true),
    kind(&[BAR], LOCAL, true),
    kind(&[GESTURE_BAR], LOCAL, true),
    kind(&[HANDOFF], LOCAL, true),
    kind(&["--cloud-bar", PICTURES, GESTURE_BAR], CHAT, true),
    kind(&["--cloud-handoff", PICTURES, HANDOFF], CHAT, true),
    kind(&["--cloud-bar", PICTURES, BAR], CHAT, false),
    kind(&["--cloud-bar", PICTURES, GESTURE_BAR], CHAT, false),
    kind(&["--cloud-handoff", PICTURES, HANDOFF], CHAT, false),
    kind(&["--realtime-bar", PICTURES, BAR], REALTIME, false),
    kind(&["--realtime-bar", PICTURES, GESTURE_BAR], REALTIME, false),
    kind(&[REALTIME_HANDOFF, PICTURES, HANDOFF], REALTIME, false),
    kind(&[REALTIME_HANDOFF, PICTURES], REALTIME, false),
];

fn read(app: &str) -> Value {
    json!({"action":{"version":1,"kind":"read","app":app,"view":"image"}})
}

fn click(app: &str) -> Value {
    json!({"action":{"version":1,"kind":"click","app":app,"x":0,"y":0}})
}

fn edit(text: &str) -> Value {
    json!({"action":{"version":1,"kind":"type","app":"Notes","text":text}})
}

fn finish() -> Value {
    json!({"done":"Saved"})
}

#[test]
fn every_kind_of_worker_asks_for_the_model_then_each_picture_and_input_and_ends() {
    for kind in ACTS {
        let mut case = kind.case(
            vec![read("Notes"), click("Notes"), finish()],
            vec![Ok("Notes, first"), Ok("Clicked"), Ok("Notes, second")],
        );
        let (ask, question) = case.start("act");
        assert_eq!(question.contains(PRIVATE), kind.private, "{kind:?} {question}");
        assert_eq!(
            question.contains("one background window"),
            kind.background(),
            "{question}"
        );
        assert_eq!(question.contains("over the network"), kind.model != LOCAL, "{question}");
        if kind.model != LOCAL {
            for part in ["a picture of each window you approve", "separate approval"] {
                assert!(question.contains(part), "{part}: {question}");
            }
            assert_eq!(question.contains("The requesting MCP client receives"), kind.remote());
        }
        // Nothing went out or was captured before the first yes.
        assert!(case.calls().is_empty() && case.engine.scripted.as_ref().unwrap().sent.is_empty());

        let window = if kind.background() {
            "background window of Notes"
        } else {
            "foreground window of Notes"
        };
        let (ask, question) = asked(&case.yes(&ask));
        assert!(
            question.contains(window) && question.contains("Capture"),
            "{kind:?} {question}"
        );
        assert!(case.calls().is_empty(), "nothing is captured before the yes");
        let (ask, question) = asked(&case.yes(&ask));
        assert_eq!(
            question.contains("left click in the background window of Notes"),
            kind.background()
        );
        assert!(question.contains("Allow"), "{question}");
        let (ask, question) = asked(&case.yes(&ask));
        assert!(
            question.contains(window),
            "the check of the input is a read of its own: {question}"
        );
        let last = case.yes(&ask);
        assert_eq!(last.last().unwrap()["type"], "done", "{kind:?} {last:?}");
        assert_eq!(last.last().unwrap()["summary"], "Saved");

        let calls: &[&str] = if kind.background() {
            &["background", "read", "background", "click", "background", "read"]
        } else {
            &["read", "click", "read"]
        };
        assert_eq!(case.calls(), calls, "{kind:?}");
        let sent = case.engine.scripted.take().unwrap().sent;
        assert_eq!(
            sent.iter().map(|sent| sent.picture).collect::<Vec<_>>(),
            [false, true, true]
        );
        for sent in &sent {
            assert_eq!(sent.to, kind.to());
            assert_eq!(sent.wire.contains("private_app"), kind.private, "{kind:?}");
        }
        // The conversation that a later worker could take over got nothing.
        let next = json!({"type":"follow_up","task":"t"});
        let kept = case.engine.seat.take(&case.engine.invocation, &next);
        assert!(kept.is_none() && !case.engine.converses());

        // This worker may go on from its own last request, after a question of the same scope. Another agent's task
        // is never gone on from.
        case.engine.scripted = Some(Scripted {
            answers: vec![finish()].into(),
            sent: Vec::new(),
        });
        let mut choose = json!({"dir":"command","type":"set_mode","mode":"act"});
        if kind.background() {
            choose["background"] = json!(true);
        }
        // It has no task of its own.
        case.engine.accept(choose, &Arc::new(AtomicBool::new(false)));
        let trace = case.send(json!({"type":"follow_up","text":"And now?","ui":["confirm_picture"],
            "previous_request":"Save the note","previous_summary":"Saved"}));
        if kind.remote() {
            assert_eq!(trace.last().unwrap()["type"], "failed", "{kind:?} {trace:?}");
            continue;
        }
        assert_eq!(trace.last().unwrap()["type"], "confirm", "{kind:?} {trace:?}");
        let (ask, question) = asked(&trace);
        assert!(question.contains("previous request and summary"), "{question}");
        assert_eq!(question.contains(PRIVATE), kind.private, "{question}");
        assert_eq!(case.yes(&ask).last().unwrap()["type"], "done");
        let sent = case.engine.scripted.take().unwrap().sent;
        assert!(sent.len() == 1 && !sent[0].picture && sent[0].wire.contains("Saved"));
        assert!(case.engine.seat.take(&case.engine.invocation, &next).is_none());
    }
}

#[test]
fn no_answer_of_a_model_reaches_another_app_in_private_mode() {
    for kind in ACTS.into_iter().filter(|kind| kind.private) {
        for (first, bad) in [
            (true, read("Mail")),
            (true, json!({"action":{"version":1,"kind":"list_apps"}})),
            (true, json!({"action":{"version":1,"kind":"activate","app":"Mail"}})),
            (true, json!({"action":{"version":1,"kind":"open","app":"Mail"}})),
            (false, click("Mail")),
            (false, read("Mail")),
        ] {
            let answers = if first {
                vec![bad.clone()]
            } else {
                vec![read("Notes"), bad.clone()]
            };
            let mut case = kind.case(answers, vec![Ok("Notes, first")]);
            let (mut ask, _) = case.start("act");
            if !first {
                (ask, _) = asked(&case.yes(&ask));
            }
            let trace = case.yes(&ask);
            assert_eq!(trace.last().unwrap()["type"], "failed", "{kind:?} {bad} {trace:?}");
            assert!(!json!(trace).to_string().contains("Mail"));
            let calls = if first { 0 } else { 1 + usize::from(kind.background()) };
            assert_eq!(case.calls().len(), calls);
        }
        // The session does not rely on the planner for it.
        let engine = kind.case(Vec::new(), Vec::new()).engine;
        let [mine, other] = [read("Notes"), read("Mail")].map(|answer| answer["action"].clone());
        assert!(engine.within_scope(&mine) && !engine.within_scope(&other), "{kind:?}");
        assert!(!engine.within_scope(&click("Mail")["action"]));
        assert!(!engine.within_scope(&json!({"version":1,"kind":"list_apps"})));
    }
}

#[test]
fn a_no_a_pause_a_stop_or_private_mode_ends_the_question_of_every_worker() {
    for kind in ACTS {
        for control in ["no", "stop", "private_mode", "pause", "hands"] {
            let mut case = kind.case(vec![read("Notes")], Vec::new());
            let (first, _) = case.start("act");
            let (asking, _) = asked(&case.yes(&first));
            match control {
                "no" => drop(case.send(json!({"type":"answer","id":asking["id"],"allow":false}))),
                "private_mode" => drop(case.send(json!({"type":control,"on":true}))),
                "hands" => case.engine.pause_for_input(),
                _ => drop(case.send(json!({"type":control}))),
            }
            case.events.take();
            assert!(case.yes(&asking).iter().all(|event| event["type"] != "confirm"));
            let paused = matches!(control, "pause" | "hands");
            assert_eq!(case.engine.task.is_some(), paused, "{kind:?} {control}");
            if paused {
                let (again, question) = asked(&case.send(json!({"type":"resume"})));
                assert_ne!(again["id"], asking["id"]);
                assert!(question.contains("window of Notes"), "{question}");
            }
            assert!(case.calls().is_empty());
            let sent = case.engine.scripted.take().unwrap().sent;
            assert_eq!(sent.iter().map(|sent| sent.picture).collect::<Vec<_>>(), [false]);
        }
    }
}

#[test]
fn a_guide_and_a_dry_run_keep_to_the_picked_app_and_send_no_input() {
    for (args, model, private) in [
        ("--cloud-bar", CHAT, true),
        ("--cloud-handoff", CHAT, true),
        (REALTIME_HANDOFF, REALTIME, false),
    ] {
        let kinds: [&'static [&'static str]; 2] = match args {
            "--cloud-bar" => [&["--cloud-bar", GUIDE, PICTURES], &["--cloud-bar", DRY]],
            "--cloud-handoff" => [&["--cloud-handoff", GUIDE, PICTURES], &["--cloud-handoff", DRY]],
            _ => [&[REALTIME_HANDOFF, GUIDE, PICTURES], &[REALTIME_HANDOFF, DRY]],
        };
        let guide = json!({"app":"Notes","guide":[{"kind":"click","target":"File"},{"kind":"review"}]});
        let mut case = kind(kinds[0], model, private).case(vec![read("Notes"), guide], vec![Ok("Notes")]);
        let (ask, question) = case.start("guide");
        assert_eq!(question.contains(PRIVATE), private, "{question}");
        assert!(question.contains("a picture of the window you approve") && question.contains("No input"));
        let (ask, question) = asked(&case.yes(&ask));
        assert!(question.contains("foreground window of Notes"), "{question}");
        let trace = case.yes(&ask);
        assert_eq!(
            trace.iter().filter(|event| event["type"] == "guide").count(),
            2,
            "{trace:?}"
        );
        assert_eq!(case.calls(), ["read"]);
        assert!(!case.engine.converses());

        for (app, allowed) in [("Notes", true), ("Mail", !private)] {
            let plan = json!({"plan":[{"version":1,"kind":"key","app":app,"text":"tab"}]});
            let mut case = kind(kinds[1], model, private).case(vec![plan], Vec::new());
            let trace = case.send(json!({"type":"start","text":"Save the note","mode":"dry","ui":["confirm_picture"]}));
            let ask = trace.last().unwrap().clone();
            let question = ask["question"].as_str().unwrap();
            assert_eq!(question.contains(PRIVATE), private, "{question}");
            let trace = case.yes(&ask);
            let last = trace.last().unwrap();
            assert_eq!(last["type"], if allowed { "done" } else { "failed" }, "{app} {trace:?}");
            assert!(allowed || !json!(trace).to_string().contains("Mail"));
            assert!(case.calls().is_empty() && !case.engine.converses());
            let sent = case.engine.scripted.take().unwrap().sent;
            assert!(sent.len() == 1 && !sent[0].picture);
            assert_eq!(sent[0].wire.contains("private_app"), private);
        }
    }
}

#[test]
fn a_dry_run_of_a_local_model_shows_no_plan_for_another_app_in_private_mode() {
    for remote in [false, true] {
        for (app, private, allowed) in [("Notes", true, true), ("Mail", true, false), ("Mail", false, true)] {
            let plan = json!({"plan":[
                {"version":1,"kind":"key","app":"Notes","text":"tab"},
                {"version":1,"kind":"key","app":app,"text":"tab"},
            ]});
            let mut case = kind(&["--local-dry"], LOCAL, private).case(vec![plan], Vec::new());
            if remote {
                case.engine.local_bar = None;
                case.engine.dry_handoff = true;
            }
            let trace = case.send(json!({"type":"start","text":"Save the note","mode":"dry","ui":["confirm_picture"]}));
            let ask = trace.last().unwrap().clone();
            let question = ask["question"].as_str().unwrap();
            assert_eq!(question.contains(PRIVATE), private, "{question}");
            assert_eq!(question.contains("MCP request"), remote, "{question}");
            let trace = case.yes(&ask);
            let last = trace.last().unwrap();
            assert_eq!(last["type"], if allowed { "done" } else { "failed" }, "{app} {trace:?}");
            assert_eq!(trace.iter().any(|event| event["type"] == "step"), allowed, "{trace:?}");
            assert!(allowed || !json!(trace).to_string().contains("Mail"));
            assert!(case.calls().is_empty());
            let sent = case.engine.scripted.take().unwrap().sent;
            assert!(sent.len() == 1 && sent[0].to == To::ThisPc && !sent[0].picture);
            assert_eq!(sent[0].wire.contains("private_app"), private);
        }
    }
}

#[test]
fn an_editor_makes_as_many_edits_as_its_question_says_and_no_more() {
    for (args, model, most) in [
        (&[EDITOR_BAR][..], LOCAL, 1),
        (&[MULTI_EDITOR_BAR], LOCAL, 3),
        (&[HANDOFF_EDITOR], LOCAL, 1),
        (&[HANDOFF_MULTI_EDITOR], LOCAL, 3),
        (&["--cloud-bar", PICTURES, EDITOR_BAR], CHAT, 1),
        (&["--cloud-handoff", PICTURES, HANDOFF_MULTI_EDITOR], CHAT, 3),
        (&["--realtime-bar", PICTURES, MULTI_EDITOR_BAR], REALTIME, 3),
        (&[REALTIME_HANDOFF, PICTURES, HANDOFF_EDITOR], REALTIME, 1),
    ] {
        for private in [false, model != REALTIME] {
            let kind = kind(args, model, private);
            let mut answers = vec![read("Notes")];
            answers.extend(["one", "two", "three", "four"][..=most].iter().map(|text| edit(text)));
            let mut acts = vec![Ok("Notes, first")];
            acts.extend((0..most).flat_map(|_| [Ok("Sent"), Ok("Notes, again")]));
            let mut case = kind.case(answers, acts);
            // Text that goes into a window comes from the request alone.
            let text = "Type one, two, three and four";
            let start = json!({"type":"start","text":text,"mode":"act","ui":["confirm_picture"]});
            let (ask, question) = asked(&case.send(start));
            let number = if most == 1 {
                "t most one edit"
            } else {
                "p to three distinct edits"
            };
            assert!(question.contains(number), "{question}");
            assert_eq!(question.contains(PRIVATE), private);
            let (mut ask, question) = asked(&case.yes(&ask));
            assert!(
                question.contains("typed text") || question.contains("already focused"),
                "{question}"
            );
            for n in 0..most {
                let (approve, question) = asked(&case.yes(&ask));
                assert!(
                    question.contains("make this one edit in the background window of Notes"),
                    "{n} {question}"
                );
                let who = if model == LOCAL { "the local model" } else { model };
                assert!(question.contains(who), "{question}");
                (ask, _) = asked(&case.yes(&approve));
            }
            // The model asks for one more than the person was told.
            let last = case.yes(&ask);
            assert_eq!(last.last().unwrap()["type"], "failed", "{kind:?} {last:?}");
            assert_eq!(case.calls().iter().filter(|call| *call == "type").count(), most);
            // Neither the title nor what was typed goes back to the model.
            for sent in case.engine.scripted.take().unwrap().sent {
                assert!(!sent.wire.contains("Notes, ") && !sent.wire.contains("Sent"));
                assert!(!sent.wire.contains(r#"\"one\""#), "{}", sent.wire.len());
            }
        }
    }
}

#[test]
fn the_backend_starts_only_the_exact_worker_from_the_origin_it_is_for() {
    let bar = || -> crate::native_agent::NotePolicy { Arc::new(|_| panic!("no notes")) };
    let starts = |launch: &Invocation, remote: bool| {
        if remote && background_drive::handoff(launch) {
            Backend::start_visual_handoff(launch, |_| {}, || {}).is_ok()
        } else {
            Backend::start_scoped(launch, |_| {}, || {}, None, (!remote).then(bar)).is_ok()
        }
    };
    for kind in ACTS {
        let good = kind.launch();
        assert!(starts(&good, kind.remote()), "{kind:?}");
        assert!(!starts(&good, !kind.remote()), "{kind:?}");
        let mut twice = good.clone();
        twice.args.push(twice.args.last().unwrap().clone());
        assert!(!starts(&twice, kind.remote()), "{kind:?}");
        for name in ["", " Notes", "--cloud-bar", "A\u{202e}B", r"C:\Notes"] {
            assert!(private_bar::confine(launch(kind.args, CHAT, None), name).is_none());
            let mut named = Kind { private: false, ..kind }.launch();
            named.args.splice(2..2, [private_bar::APP.into(), name.into()]);
            assert!(!starts(&named, kind.remote()), "{kind:?} {name}");
        }
        // The name belongs right behind the kind of worker. Anywhere else it is refused, not ignored.
        let mut late = Kind { private: false, ..kind }.launch();
        late.args.extend([private_bar::APP.to_owned(), "Notes".into()]);
        if late.args.len() > 4 {
            assert!(!starts(&late, kind.remote()), "{kind:?}");
        }
    }
}

#[test]
fn a_model_that_takes_no_pictures_ends_a_background_task_and_is_not_asked_about_again() {
    for (args, model) in [
        (&["--cloud-bar", PICTURES, BAR][..], "custom/blind-in-the-background"),
        (&["--cloud-handoff", PICTURES, HANDOFF], "custom/blind-behind-a-window"),
    ] {
        let refused = ("400 Bad Request", NONE.to_owned());
        let look = says("custom", &read("Notes"));
        let mut case = Case::new(args, model, vec![look, refused], vec![Ok("Notes, first")]);
        case.engine.background_handoff = background_drive::handoff(&case.engine.invocation);
        let (ask, _) = case.start("act");
        let (ask, _) = asked(&case.yes(&ask));
        let trace = case.yes(&ask);
        assert_eq!(trace.last().unwrap()["reason"], planner::TAKES_NO_PICTURES, "{trace:?}");
        let again = json!({"type":"start","text":"Save the note","mode":"act","ui":["confirm_picture"]});
        let trace = case.send(again);
        assert_eq!(trace.last().unwrap()["reason"], planner::NEEDS_PICTURES, "{trace:?}");
        assert!(trace.iter().all(|event| event["type"] != "confirm"));
        assert!(case.engine.task.is_none());
        assert_eq!(case.calls(), ["background", "read"]);
        assert_eq!(case.sent(), [false, true]);
    }
}

#[test]
fn another_agents_steps_keep_to_the_picked_app_in_the_background_too() {
    for (flag, code, act) in [
        (
            "--background-directed",
            "computer.app('Notes').click(at=(0,0))",
            "click",
        ),
        (
            "--background-directed-editor",
            "computer.app('Notes').type_text('one')",
            "type",
        ),
    ] {
        let mut config = launch(&[flag], LOCAL, None);
        config.env.clear();
        let config = private_bar::confine(config, "Notes").unwrap();
        assert!(Backend::start(&config, |_| {}, || {}).is_ok());
        let (plain, app) = private_bar::picked(&config).unwrap();
        let mut case = Case::at(plain, vec![Ok("Notes, first"), Ok("Sent")]);
        case.engine.local_bar = None;
        case.engine.one_app = Some(app);
        let step = |id: &str, code: &str| json!({"type":"step","id":id,"code":code,"title":"Check","risky":false});
        let trace = case.send(json!({"type":"drive","mode":"act","text":"Check sample"}));
        assert_eq!(trace.last().unwrap()["type"], "thinking", "{trace:?}");
        for (at, other) in [
            "computer.app('Mail').read()",
            "computer.app('Mail').click(at=(0,0))",
            "computer.list_apps()",
            "computer.read()",
        ]
        .iter()
        .enumerate()
        {
            let trace = case.send(step(&format!("other-{at}"), other));
            assert_eq!(trace.len(), 1, "{trace:?}");
            assert_eq!(trace[0]["outcome"], "not_run", "{other}");
        }
        assert!(case.calls().is_empty());
        let (ask, question) = asked(&case.send(step("read", "computer.app('Notes').read()")));
        assert!(question.contains("one window of Notes even if"), "{question}");
        let trace = case.yes(&ask);
        assert_eq!(trace.last().unwrap()["outcome"], "ran", "{trace:?}");
        let (ask, question) = asked(&case.send(step("act", code)));
        assert!(question.contains("background window of Notes"), "{question}");
        assert_eq!(case.yes(&ask).last().unwrap()["outcome"], "ran");
        assert_eq!(case.calls(), ["background", "read", "background", act]);
    }
}
