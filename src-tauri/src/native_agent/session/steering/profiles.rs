//! A change typed or spoken while a task runs, for every worker with a planner.
//! No model, key, window or input: each case ends at a question or a made-up
//! answer.
use super::*;
use crate::native_agent::{background_drive, hosted, Message};
use std::cell::RefCell;

type Events = RefCell<Vec<Value>>;

const FINAL: bool = cfg!(all(windows, feature = "native-runtime"));
const GOAL: &str = "Draft A";
const APP: &str = "Notes";

#[derive(Clone, Copy, PartialEq)]
enum From {
    Bar,
    /// The bar in Private mode, with captions of one app only.
    Private,
    Text,
    PrivateText,
    Dry,
    Visual,
    Background,
    Hosted,
}

struct Profile {
    from: From,
    args: Vec<&'static str>,
    model: &'static str,
    mode: &'static str,
    /// What the question about the changed task says besides the model.
    says: &'static [&'static str],
}

fn profiles() -> Vec<Profile> {
    let of = |from, args: &[&'static str], model, mode, says| Profile {
        from,
        args: args.to_vec(),
        model,
        mode,
        says,
    };
    let local = "ollama/offline-check";
    let paid = "openai/chosen";
    let input = &["Each read and input needs separate approval"][..];
    let captions = &["No screenshots or OCR", "Each read and input needs separate approval"][..];
    let nothing = &["No desktop access or input"][..];
    let mut all = vec![
        of(From::Bar, &["--local-visual"], local, "act", input),
        of(From::Bar, &["--local-act"], local, "act", captions),
        of(
            From::Bar,
            &["--local-preview"],
            local,
            "guide",
            &["No input will be sent"],
        ),
        of(From::Bar, &["--local-dry"], local, "dry", nothing),
        of(From::Dry, &["--local-dry"], local, "dry", nothing),
        of(From::Hosted, &["--cloud-handoff"], paid, "act", &["paid requests"]),
        of(
            From::Hosted,
            &["--cloud-handoff", hosted::DRY],
            paid,
            "dry",
            &["One paid request"],
        ),
        of(
            From::Hosted,
            &["--cloud-handoff", hosted::GUIDE],
            paid,
            "guide",
            &["Reading the window needs separate approval"],
        ),
    ];
    if !FINAL {
        return all;
    }
    let one = &["only the selected app “Notes” is used, and its name goes along"][..];
    let kept = &["keep it to the selected Private app “Notes”"][..];
    let behind = &["even if covered", "needs separate approval"][..];
    all.extend([
        of(From::Private, &["--local-act"], local, "act", one),
        of(From::Private, &["--local-preview"], local, "guide", one),
        of(
            From::Bar,
            &["--private-visual", APP],
            local,
            "act",
            &["Only the selected Private app is used"],
        ),
        of(From::Text, &["--handoff-text"], local, "act", &["No images or OCR"]),
        of(
            From::Text,
            &["--handoff-text"],
            local,
            "guide",
            &["without sending input"],
        ),
        of(From::PrivateText, &["--handoff-text"], local, "act", kept),
        of(From::PrivateText, &["--handoff-text"], local, "guide", kept),
        of(
            From::Visual,
            &["--local-visual"],
            local,
            "act",
            &["Each image, local text check and input needs separate approval"],
        ),
        of(From::Bar, &["--cloud-bar"], paid, "act", &["paid requests"]),
        of(
            From::Bar,
            &["--cloud-bar", hosted::GUIDE],
            paid,
            "guide",
            &["paid requests"],
        ),
        of(
            From::Bar,
            &["--cloud-bar", hosted::DRY],
            paid,
            "dry",
            &["One paid request"],
        ),
        of(From::Bar, &["--realtime-bar"], "omni", "act", &["paid requests"]),
        of(
            From::Bar,
            &["--realtime-bar", hosted::DRY],
            "omni",
            "dry",
            &["One paid request"],
        ),
    ]);
    for flag in [
        background_drive::BAR,
        background_drive::GESTURE_BAR,
        background_drive::EDITOR_BAR,
        background_drive::MULTI_EDITOR_BAR,
    ] {
        all.push(of(From::Bar, &[flag], local, "act", behind));
    }
    for flag in [
        background_drive::HANDOFF,
        background_drive::HANDOFF_EDITOR,
        background_drive::HANDOFF_MULTI_EDITOR,
    ] {
        all.push(of(
            From::Background,
            &[flag],
            local,
            "act",
            &["even if covered", "separately in Vayun"],
        ));
    }
    all
}

impl Profile {
    fn remote(&self) -> bool {
        !matches!(self.from, From::Bar | From::Private)
    }

    fn engine<'a>(&self, events: &'a Events) -> Engine<impl Fn(String) + 'a> {
        #[cfg(all(windows, feature = "native-runtime"))]
        let omni = (crate::brain::Brain::QwenOmni.id(), crate::realtime::brain::QWEN_MODEL);
        #[cfg(not(all(windows, feature = "native-runtime")))]
        let omni = ("", "");
        let (provider, model) = self.model.split_once('/').unwrap_or(omni);
        let launch = Invocation {
            program: Default::default(),
            cwd: "absent".into(),
            args: std::iter::once(&"--native-agent")
                .chain(&self.args)
                .map(|arg| (*arg).to_owned())
                .collect(),
            env: vec![
                ("VAYUN_PROVIDER".into(), provider.into()),
                ("VAYUN_MODEL".into(), model.into()),
            ],
        };
        let mut e = Engine::new(launch, |line| {
            events.borrow_mut().push(serde_json::from_str(&line).unwrap());
        });
        e.scrubber = std::sync::LazyLock::new(Scrubber::fixture);
        e.key_available = |_| true;
        e.dry_response = Some(|_| panic!("nothing is sent before a yes"));
        e.local_bar = (!self.remote()).then(|| Arc::new(|_: &Value| true) as crate::native_agent::NotePolicy);
        e.one_app = matches!(self.from, From::Private | From::PrivateText).then(|| APP.to_owned());
        e.text_handoff = matches!(self.from, From::Text | From::PrivateText);
        e.dry_handoff = self.from == From::Dry;
        e.visual_handoff = self.from == From::Visual;
        e.background_handoff = self.from == From::Background;
        e
    }

    fn start(&self) -> Value {
        json!({"dir":"command","type":"start","task":"t","mode":self.mode,"text":GOAL,"ui":["confirm_picture"]})
    }

    fn name(&self) -> String {
        format!("{:?} for {} in {}", self.args, self.model, self.mode)
    }
}

fn change(text: &str) -> Value {
    json!({"dir":"command","type":"follow_up","task":"t","text":text,"steer":true,"ui":["confirm_picture"]})
}

fn answer(question: &Value, allow: bool) -> Value {
    json!({"dir":"command","type":"answer","task":"t","id":question["id"],"allow":allow})
}

/// Through the watch on the person's hands, as every command.
fn send(e: &mut Engine<impl Fn(String)>, events: &Events, command: Value) -> Vec<Value> {
    let cancelled = Arc::new(AtomicBool::new(false));
    input_monitor::Monitor::new(&e.invocation).accept(e, Message { command, cancelled });
    events.take()
}

fn goal(task: &mut Task) -> String {
    match &mut task.route {
        Route::PlannerConsent(goal, recap) => {
            assert!(recap.is_none());
            goal.clone()
        }
        Route::Model(planner) => planner.editable().unwrap().0.clone(),
        _ => panic!("no planner"),
    }
}

#[test]
fn every_task_with_a_planner_takes_a_change_and_asks_before_it_goes_anywhere() {
    for profile in profiles() {
        let name = profile.name();
        let events = Events::default();
        let mut e = profile.engine(&events);
        // Before the first request, and then as the task's own model runs it.
        for running in [false, true] {
            let first = send(&mut e, &events, profile.start()).pop().unwrap();
            assert_eq!(first["type"], "confirm", "{name}: {first}");
            let args = e.invocation.args.clone();
            if running {
                let planner = Planner::new(&e.invocation, GOAL).unwrap();
                e.task.as_mut().unwrap().route = Route::Model(Box::new(planner));
            }
            assert!(e.steerable(e.task.as_ref().unwrap()), "{name}");
            let mut last = first.clone();
            for (count, words) in ["Use B", "And save it"].into_iter().enumerate() {
                let trace = send(&mut e, &events, change(words));
                assert_eq!(trace[0]["type"], "steer", "{name}");
                assert_eq!(trace[0]["state"], "taken", "{name}");
                let ask = trace.last().unwrap();
                assert_eq!((trace.len(), &ask["type"]), (2, &json!("confirm")), "{name}: {ask}");
                assert_ne!(ask["id"], last["id"]);
                let question = ask["question"].as_str().unwrap();
                assert!(question.starts_with("The task now also says: “Use B"), "{question}");
                assert_eq!(question.contains("And save it"), count == 1);
                assert!(question.contains(&e.invocation.env[1].1), "{name}: {question}");
                for part in profile.says {
                    assert!(question.contains(part), "{part}: {question}");
                }
                assert!(!question.contains(GOAL) && question.len() <= 4096);
                // The person's own words are for this screen, not for the
                // client that asked for the task.
                let id = ask["id"].as_str().unwrap();
                assert!(!profile.remote() || id.starts_with("native-private-"), "{name}: {id}");
                assert_eq!(
                    question.contains("MCP client no longer gets"),
                    profile.remote(),
                    "{question}"
                );
                assert!(
                    !question.contains("receives") && !question.contains("MCP can see"),
                    "{question}"
                );
                // An earlier yes is void, for the task and for the change.
                assert!(send(&mut e, &events, answer(&last, true)).is_empty(), "{name}");
                last = ask.clone();
            }
            let mut task = e.task.take().unwrap();
            assert_eq!(
                goal(&mut task),
                "Draft A\n\nChanged while it ran: Use B\n\nChanged while it ran: And save it"
            );
            // The same worker, app and mode, and no note.
            assert!(task.mode == profile.mode && task.notes.is_none() && !task.paused);
            assert!(e.invocation.args == args && !e.private && e.desktop.is_none());
            assert_eq!(
                e.one_app.is_some(),
                matches!(profile.from, From::Private | From::PrivateText)
            );
            e.task = Some(task);
            let trace = send(&mut e, &events, answer(&last, false));
            assert_eq!(trace.last().unwrap()["type"], "stopped", "{name}");
            assert!(e.task.is_none() && !e.has_driver());
        }
    }
}

#[test]
fn a_change_with_anything_else_in_it_is_refused_and_leaves_the_task_to_the_person() {
    for profile in profiles() {
        // Only a task of the bar has them, and the question then says so. In Private mode those of the picked app go
        // along, not those of an app that the change names.
        let noted = !profile.remote();
        let private = profile.from == From::Private || profile.args[0].contains("private");
        let count = match private {
            true => "Include 2 saved app note(s) for the selected app “Notes”",
            false => "Include 1 saved app note(s) for apps named in this request",
        };
        for (key, bad) in [
            ("mode", json!("act")),
            ("background", json!(true)),
            ("language", json!("th")),
            ("previous_request", json!("Earlier")),
            ("ui", json!([])),
            ("dir", json!("event")),
            ("notes", json!({"Mail":["two\nlines"]})),
            ("notes", json!({"Mail":["a"], APP:["b", "c"]})),
        ] {
            let events = Events::default();
            let readable = bad.get(APP).is_some();
            let mut e = profile.engine(&events);
            let first = send(&mut e, &events, profile.start()).pop().unwrap();
            let mut change = change("Use B in Mail");
            change[key] = bad;
            let trace = send(&mut e, &events, change);
            let name = profile.name();
            if readable && noted && cfg!(windows) {
                assert_eq!(trace[0]["state"], "taken", "{name}");
                let question = trace.last().unwrap()["question"].as_str().unwrap();
                assert!(question.contains(count), "{name}: {question}");
                continue;
            }
            // An MCP task takes nothing that is not a command at all.
            if e.text_handoff && key == "dir" {
                assert!(trace.last().unwrap()["type"] == "failed" && e.task.is_none());
                continue;
            }
            assert_eq!(trace[0]["state"], "not_taken", "{name} {key}");
            assert_eq!(trace[1]["type"], "paused", "{name} {key}");
            let task = e.task.as_mut().unwrap();
            assert!(task.paused && task.waiting.is_none() && goal(task) == GOAL);
            assert!(send(&mut e, &events, answer(&first, true)).is_empty() && !e.has_driver());
        }
    }
}

/// A click was proposed before the change. The model hears of the new words
/// only after the new yes, and the click needs a proposal of its own.
#[test]
fn an_mcp_task_goes_on_with_the_changed_words_only_after_the_new_yes() {
    fn next(body: &Value) -> Vec<u8> {
        let text = body["messages"][1]["content"].as_str().unwrap();
        let context: Value = serde_json::from_str(text).unwrap();
        let fields: Vec<_> = context.as_object().unwrap().keys().collect();
        assert!(!fields.iter().any(|key| key.contains("notes")), "{fields:?}");
        assert_eq!(context["goal"], "Draft A\n\nChanged while it ran: Use B");
        let content = json!({"done":"Changed"});
        serde_json::to_vec(&json!({"choices":[{"finish_reason":"stop",
            "message":{"role":"assistant","content":content.to_string()}}]}))
        .unwrap()
    }
    for profile in profiles() {
        if !matches!(profile.from, From::Private | From::Text | From::PrivateText | From::Dry)
            || profile.mode == "guide"
        {
            continue;
        }
        let events = Events::default();
        let mut e = profile.engine(&events);
        send(&mut e, &events, profile.start());
        let task = e.task.as_mut().unwrap();
        task.route = Route::Model(Box::new(Planner::new(&e.invocation, GOAL).unwrap()));
        let click = json!({"version":1,"kind":"click","app":APP,"x":2,"y":3});
        task.waiting.as_mut().unwrap().kind = Approval::Operation(Operation {
            stream: None,
            id: None,
            title: "Old proposal".into(),
            code: String::new(),
            data: click.clone(),
        });
        let old = json!({"id":task.waiting.as_ref().unwrap().id});
        let trace = send(&mut e, &events, change("Use B"));
        let ask = trace.last().unwrap().clone();
        assert!(send(&mut e, &events, answer(&old, true)).is_empty());
        let task = e.task.take().unwrap();
        assert!(!e.text_operation(&task, &click), "not while the change waits for a yes");
        e.task = Some(task);
        e.dry_response = Some(next);
        let trace = send(&mut e, &events, answer(&ask, true));
        assert_eq!(trace[0]["state"], "read", "{}: {trace:?}", profile.name());
        assert_eq!(trace.last().unwrap()["type"], "done");
        assert!(trace.last().unwrap()["summary"].as_str().unwrap().contains("Changed"));
        assert!(!e.has_driver());
    }
}

#[test]
fn a_paused_task_takes_a_change_and_waits_for_resume() {
    for profile in profiles() {
        let name = profile.name();
        let events = Events::default();
        let mut e = profile.engine(&events);
        let first = send(&mut e, &events, profile.start()).pop().unwrap();
        let pause = json!({"dir":"command","type":"pause","task":"t"});
        send(&mut e, &events, pause);
        assert!(e.task.as_ref().unwrap().paused, "{name}");
        let trace = send(&mut e, &events, change("Use B"));
        assert_eq!(trace[0]["state"], "taken", "{name}");
        // Nothing asks, and nothing goes on by itself.
        assert!(
            trace.iter().all(|event| event["type"] != "confirm"),
            "{name}: {trace:?}"
        );
        let task = e.task.as_ref().unwrap();
        assert!(task.paused && task.waiting.is_none(), "{name}");
        assert!(send(&mut e, &events, answer(&first, true)).is_empty(), "{name}");
        let resume = json!({"dir":"command","type":"resume","task":"t"});
        let ask = send(&mut e, &events, resume).pop().unwrap();
        assert_eq!(ask["type"], "confirm", "{name}: {ask}");
        assert!(ask["question"].as_str().unwrap().contains("“Use B”"), "{name}");
        assert!(ask["id"] != first["id"] && !e.has_driver());
    }
}

/// No planner of this worker reads other words, or its one approval names them.
#[test]
fn tasks_without_a_planner_that_reads_on_say_so() {
    type Set = fn(&mut Engine<Box<dyn Fn(String)>>);
    let kinds: [(&str, Set); 5] = [
        ("Classic", |e| e.classic = true),
        ("the Demo", |e| e.fake = true),
        ("one Private look", |e| e.private = true),
        ("Drive", |e| e.scoped_drive = true),
        ("a background read", |e| e.background_read = true),
    ];
    for (name, set) in kinds {
        let launch = Invocation {
            program: Default::default(),
            cwd: "absent".into(),
            args: ["--native-agent", "--local-visual"].map(String::from).to_vec(),
            env: vec![
                ("VAYUN_PROVIDER".into(), "ollama".into()),
                ("VAYUN_MODEL".into(), "offline-check".into()),
            ],
        };
        let mut e: Engine<Box<dyn Fn(String)>> = Engine::new(launch, Box::new(|_| ()));
        e.local_bar = Some(Arc::new(|_| true));
        let route = Route::PlannerConsent(GOAL.into(), None);
        let mut task = Task::new("t", "act", route, None);
        assert!(e.steerable(&task), "{name}");
        set(&mut e);
        assert!(!e.steerable(&task), "{name}");
        assert!(e.amend(&mut task, change("Use B")).is_none(), "{name}");
        assert_eq!(goal(&mut task), GOAL);
    }
}
