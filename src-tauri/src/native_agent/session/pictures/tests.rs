//! The whole worker, with a model server on this PC and a script in place of Windows.
use super::*;
use crate::{
    model_ref::ModelRef,
    native_agent::{
        desktop::{self, Reach},
        fake_model::{says, serve, Sent},
        holds::{TaskControl, TaskNote, VoiceFeed},
        hosted::{GUIDE, PICTURES},
        planner, Message,
    },
};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::mpsc::{sync_channel, Receiver},
    thread::JoinHandle,
};

const BEHIND: &str = "The named app is not the window in front.";
const NONE: &str = r#"{"error":{"message":"image input is not supported"}}"#;

pub(in crate::native_agent::session) type Script = Vec<Result<&'static str, &'static str>>;

mod answers;
pub(in crate::native_agent::session) mod beside;
mod dry;
mod label;
pub(in crate::native_agent::session) mod lists;
mod modes;
mod numbers;
mod policy;
mod scoped;
mod screen;
mod titles;
mod tools;

pub(in crate::native_agent::session) struct Case {
    pub(in crate::native_agent::session) engine: Engine<Box<dyn Fn(String)>>,
    pub(in crate::native_agent::session) monitor: input_monitor::Monitor,
    pub(in crate::native_agent::session) events: Rc<RefCell<Vec<Value>>>,
    server: Option<JoinHandle<Vec<Sent>>>,
    port: u16,
}

fn launch(args: &[&str], model: &str, address: Option<&str>) -> Invocation {
    let mut env: Vec<_> = ModelRef::parse(model).unwrap().env().into();
    env.extend(address.map(|base| ("VAYUN_API_BASE".to_owned(), base.to_owned())));
    Invocation {
        program: Default::default(),
        cwd: "absent".into(),
        args: std::iter::once(&"--native-agent")
            .chain(args)
            .map(|arg| arg.to_string())
            .collect(),
        env,
    }
}

impl Case {
    fn new(args: &[&str], model: &str, replies: Vec<(&'static str, String)>, acts: Script) -> Self {
        let (port, server) = serve(replies);
        let mut case = Self::at(launch(args, model, Some(&format!("http://127.0.0.1:{port}/v1"))), acts);
        (case.port, case.server) = (port, Some(server));
        case
    }

    fn at(config: Invocation, acts: Script) -> Self {
        let events = Rc::new(RefCell::new(Vec::new()));
        let log = events.clone();
        let bar = !config.args.iter().any(|arg| arg == "--cloud-handoff");
        let monitor = input_monitor::Monitor::new(&config);
        let emit: Box<dyn Fn(String)> = Box::new(move |line| {
            // Neither a picture nor its data is ever in an event.
            assert!(!line.contains("iVBOR") && !line.contains("base64") && !line.contains("/9j/"));
            log.borrow_mut().push(serde_json::from_str(&line).unwrap());
        });
        let mut engine = Engine::new(config, emit);
        engine.scrubber = std::sync::LazyLock::new(Scrubber::fixture);
        engine.running_apps = |_, _| Err("no list in this test");
        engine.key_available = |_| true;
        if bar {
            engine.local_bar = Some(Arc::new(|_| false));
        }
        let mut desktop = Desktop::new(std::path::Path::new("absent"));
        desktop.script = Some(desktop::Script {
            steps: vec![Ok(Reach::Front)].into(),
            acts: acts.into(),
            names: Vec::new(),
            calls: Vec::new(),
            control: None,
            listed: "",
            ..Default::default()
        });
        engine.desktop = Some(desktop);
        Self {
            engine,
            monitor,
            events,
            server: None,
            port: 0,
        }
    }

    pub(in crate::native_agent::session) fn send(&mut self, mut command: Value) -> Vec<Value> {
        command["dir"] = json!("command");
        command["task"] = json!("t");
        let cancelled = Arc::new(AtomicBool::new(false));
        self.monitor.accept(&mut self.engine, Message { command, cancelled });
        self.events.take()
    }

    fn start(&mut self, mode: &str) -> (Value, String) {
        let start = json!({"type":"start","text":"Save the note","mode":mode,"ui":["confirm_picture"]});
        asked(&self.send(start))
    }

    /// The first question, whatever its worker.
    fn start_any(&mut self) -> (Value, String) {
        let events = self.send(json!({"type":"start","text":"Open the menu","mode":"act","ui":["confirm_picture"]}));
        let ask = events.last().unwrap().clone();
        assert_eq!(ask["type"], "confirm", "{events:?}");
        let question = ask["question"].as_str().unwrap().to_owned();
        (ask, question)
    }

    /// A conversation that may see the task, as with "Show the task's window".
    pub(in crate::native_agent::session) fn listen(&mut self) -> (TaskControl, (Receiver<TaskNote>, Receiver<Message>)) {
        let ((tx, notes), (requests, mailbox)) = (sync_channel(64), sync_channel(64));
        self.engine.controls.connect(requests);
        TaskControl::new(self.engine.controls.clone()).attach(VoiceFeed {
            send: Arc::new(move |note| tx.try_send(note).is_ok()),
            ready: Arc::new(AtomicBool::new(true)),
            answers: false,
            words: true,
        });
        let Ok(TaskNote::Worker(voice)) = notes.try_recv() else {
            panic!("the worker comes first")
        };
        (voice, (notes, mailbox))
    }

    pub(in crate::native_agent::session) fn yes(&mut self, ask: &Value) -> Vec<Value> {
        self.send(json!({"type":"answer","id":ask["id"],"allow":true}))
    }

    pub(in crate::native_agent::session) fn calls(&self) -> Vec<String> {
        let desktop = self.engine.desktop.as_ref();
        desktop
            .and_then(|d| d.script.as_ref())
            .map_or(Vec::new(), |s| s.calls.clone())
    }

    /// Whether each request brought a picture. The server has checked that there were no more of them.
    fn sent(mut self) -> Vec<bool> {
        let sent = self.server.take().unwrap().join().unwrap();
        sent.iter()
            .map(|sent| {
                let wire = sent.body.to_string();
                assert!(wire.matches("data:image/").count() <= 1);
                wire.contains("data:image/png;base64,iVBOR")
            })
            .collect()
    }
}

fn asked(events: &[Value]) -> (Value, String) {
    let ask = events.last().unwrap().clone();
    assert_eq!(ask["type"], "confirm", "{events:?}");
    assert_eq!(events.iter().filter(|event| event["type"] == "confirm").count(), 1);
    let question = ask["question"].as_str().unwrap().to_owned();
    // The page shows the whole question in the panel for these ids. The form of a client may have the second kind only.
    let id = ask["id"].as_str().unwrap();
    let words = ["type_text(", "paste into", ".element(", "recognized as"]
        .iter()
        .any(|part| question.contains(part));
    assert!(
        id.starts_with("native-private-") || (!words && id.starts_with("native-visual-")),
        "{ask}"
    );
    (ask, question)
}

fn act(kind: &str) -> (&'static str, String) {
    let mut action = json!({"version":1,"kind":kind,"app":"Notes"});
    if kind == "click" {
        (action["x"], action["y"]) = (json!(0), json!(0));
    }
    says("custom", &json!({"action":action}))
}

fn done() -> (&'static str, String) {
    says("custom", &json!({"done":"Saved"}))
}

#[test]
fn a_task_asks_for_the_model_each_window_and_each_input_and_sends_one_picture_per_read() {
    for marker in ["--cloud-bar", "--cloud-handoff"] {
        let mut case = Case::new(
            &[marker, PICTURES],
            "custom/sees-all",
            vec![act("read"), act("click"), done()],
            vec![Ok("Notes, first"), Ok("Clicked"), Ok("Notes, second")],
        );
        let place = format!("custom/sees-all at 127.0.0.1:{}", case.port);
        let (ask, question) = case.start("act");
        for part in [
            &place,
            "on this PC",
            "Up to 40",
            "a picture of each window you approve",
            "separate approval",
        ] {
            assert!(question.contains(part), "{part}: {question}");
        }
        assert!(!question.contains("No screenshots"));
        assert!(case.calls().is_empty());

        let (ask, question) = asked(&case.yes(&ask));
        assert_eq!(
            question,
            format!(
                "Capture the foreground window of Notes and send this one picture and its title to {place} on this PC? The \
                 provider may keep it."
            )
        );
        assert!(case.calls().is_empty(), "nothing is captured before the yes");
        let (ask, question) = asked(&case.yes(&ask));
        assert!(question.contains("Allow this one action"), "{question}");
        assert_eq!(case.calls(), ["read"]);
        // The check of the input is a read like the first one, and its question costs no request.
        let (ask, question) = asked(&case.yes(&ask));
        assert!(question.contains("send this one picture"), "{question}");
        assert_eq!(case.calls(), ["read", "click"]);
        let last = case.yes(&ask);
        assert_eq!(last.last().unwrap()["type"], "done", "{last:?}");
        assert_eq!(case.sent(), [false, true, true]);
    }
}

#[test]
fn a_no_a_pause_a_stop_or_private_mode_keeps_the_picture_here() {
    for control in ["no", "stop", "private_mode", "pause", "hands"] {
        let mut case = Case::new(
            &["--cloud-bar", PICTURES],
            "custom/sees-all",
            vec![act("read")],
            vec![Ok("Notes")],
        );
        let (first, _) = case.start("act");
        let (read, _) = asked(&case.yes(&first));
        match control {
            "no" => drop(case.send(json!({"type":"answer","id":read["id"],"allow":false}))),
            "private_mode" => drop(case.send(json!({"type":control,"on":true}))),
            "hands" => case.engine.pause_for_input(),
            _ => drop(case.send(json!({"type":control}))),
        }
        case.events.take();
        // The old yes is worth nothing now.
        assert!(case.yes(&read).iter().all(|event| event["type"] != "confirm"));
        let paused = matches!(control, "pause" | "hands");
        assert_eq!(case.engine.task.is_some(), paused, "{control}");
        if paused {
            let (again, question) = asked(&case.send(json!({"type":"resume"})));
            assert_ne!(again["id"], read["id"]);
            assert!(question.contains("send this one picture"), "{question}");
        }
        assert!(case.calls().is_empty());
        assert_eq!(case.sent(), [false], "{control}");
    }
}

#[test]
fn a_picture_that_waits_for_the_persons_voice_is_dropped_by_its_age_and_by_a_stop() {
    let mut case = Case::new(
        &["--cloud-bar", PICTURES],
        "custom/sees-all",
        vec![act("read")],
        Vec::new(),
    );
    let (first, _) = case.start("act");
    asked(&case.yes(&first));
    let mut task = case.engine.task.take().unwrap();
    task.waiting = None;
    task.observation = Some(("Notes".into(), Instant::now()));
    let (voice, _queues) = case.listen();
    assert!(voice.soft_hold());
    let image = desktop::WindowImage::fixture("Notes", crate::native_agent::fake_model::window([90, 60])).unwrap();
    let token = Arc::new(AtomicBool::new(false));
    assert!(case.engine.plan(&mut task, Some("Notes"), Some(image), &token));
    assert!(matches!(
        task.deferred.as_deref(),
        Some(hold::Deferred::Plan { image: Some(_), .. })
    ));
    case.engine.task = Some(task);
    // It is kept while its model could still get it, and no longer than that.
    let waits = |case: &Case| {
        let task = case.engine.task.as_ref().unwrap();
        let work = task.deferred.as_deref();
        assert!(matches!(work, Some(hold::Deferred::Plan { .. })));
        matches!(work, Some(hold::Deferred::Plan { image: Some(_), .. }))
    };
    case.engine.settle_after_poll(false);
    assert!(waits(&case));
    let long_ago = Instant::now().checked_sub(FRESH);
    case.engine.task.as_mut().unwrap().observation.as_mut().unwrap().1 = long_ago.unwrap();
    case.engine.settle_after_poll(false);
    assert!(!waits(&case));
    case.send(json!({"type":"stop"}));
    assert!(case.engine.task.is_none());
    assert_eq!(case.sent(), [false]);
}

#[test]
fn voice_sees_the_picture_that_a_hosted_model_was_given_and_no_other() {
    for (flags, one_app, seen) in [
        (vec!["--cloud-bar", PICTURES], None, true),
        (vec!["--cloud-handoff", PICTURES], None, true),
        (vec!["--cloud-bar", PICTURES], Some("Notes"), false),
        (vec!["--cloud-bar"], None, false),
    ] {
        let mut case = Case::new(
            &flags,
            "custom/sees-all",
            // The click is only proposed: a task that ends takes its picture along.
            vec![act("read"), act("click")],
            vec![Ok("Notes, first")],
        );
        case.engine.one_app = one_app.map(Into::into);
        let (first, _) = case.start("act");
        let (voice, _queues) = case.listen();
        let (read, _) = asked(&case.yes(&first));
        assert!(voice.shot().is_none(), "{flags:?}: the picture has no yes yet");
        case.yes(&read);
        assert_eq!(voice.shot().is_some(), seen, "{flags:?} {one_app:?}");
        assert!(!case.sent()[0], "the first request has no picture");
    }
}

#[test]
fn a_model_that_refuses_the_picture_is_asked_about_captions_from_then_on() {
    for (marker, name) in [
        ("--cloud-bar", "custom/blind-bar"),
        ("--cloud-handoff", "custom/blind-mcp"),
    ] {
        let refused = ("400 Bad Request", NONE.to_owned());
        let mut case = Case::new(
            &[marker, PICTURES],
            name,
            vec![act("read"), refused, act("read"), done()],
            vec![Ok("Notes, first"), Ok("Notes, second")],
        );
        let (ask, _) = case.start("act");
        let (ask, _) = asked(&case.yes(&ask));
        let trace = case.yes(&ask);
        let ask = trace.last().unwrap();
        let question = ask["question"].as_str().unwrap();
        assert!(
            question.starts_with(&format!(
                "{NONE_TAKEN} Capture Notes for this step? Only a short text result"
            )),
            "{question}"
        );
        let last = case.yes(ask);
        assert_eq!(last.last().unwrap()["type"], "done");
        // The next task says so before its first request.
        let trace = case.send(json!({"type":"start","text":"Again","mode":"act","ui":["confirm_picture"]}));
        let question = trace.last().unwrap()["question"].as_str().unwrap();
        assert!(question.starts_with(NONE_TAKEN) && question.contains("No screenshots or OCR"));
        assert!(!question.contains("picture of each window"));
        assert_eq!(case.sent(), [false, true, false, false]);
    }
}

/// What the model read in the pictures it took stays in its conversation, so its words may still be a window's.
#[test]
fn a_model_that_took_a_picture_and_then_refuses_one_keeps_its_words_out_of_the_clients_form() {
    let typed = json!({"action":{"version":1,"kind":"type","app":"Notes","text":"From the letter"}});
    let mut case = Case::new(
        &["--cloud-handoff", PICTURES],
        "custom/takes-one-only",
        vec![
            act("read"),
            act("read"),
            ("400 Bad Request", NONE.to_owned()),
            says("custom", &typed),
        ],
        vec![Ok("Notes, first"), Ok("Notes, second")],
    );
    let (ask, _) = case.start("act");
    let (ask, _) = asked(&case.yes(&ask));
    let (ask, question) = asked(&case.yes(&ask));
    assert!(question.contains("send this one picture"), "{question}");
    let events = case.yes(&ask);
    let ask = events.last().unwrap();
    assert!(ask["question"].as_str().unwrap().contains("From the letter"), "{events:?}");
    assert!(ask["id"].as_str().unwrap().starts_with("native-private-"), "{ask}");
    assert_eq!(case.sent(), [false, true, true, false]);
}

/// The name of an app is a word of the model too. It can be copied from the window that it just saw.
#[test]
fn an_app_that_a_model_names_after_a_look_is_not_named_to_the_client() {
    for (kind, app, here) in [
        ("read", "Notes", false),
        ("read", "The code is 4711", true),
        ("open", "The code is 4711", true),
        ("activate", "The code is 4711", true),
    ] {
        let next = json!({"action":{"version":1,"kind":kind,"app":app}});
        let mut case = Case::new(
            &["--cloud-handoff", PICTURES],
            "custom/sees-all",
            vec![act("read"), says("custom", &next)],
            vec![Ok("Notes")],
        );
        let (ask, _) = case.start("act");
        let (ask, _) = asked(&case.yes(&ask));
        assert!(!ask["id"].as_str().unwrap().starts_with("native-private-"), "{ask}");
        let events = case.yes(&ask);
        let ask = events.last().unwrap();
        assert!(ask["question"].as_str().unwrap().contains(app), "{events:?}");
        let id = ask["id"].as_str().unwrap();
        assert_eq!(id.starts_with("native-private-"), here, "{kind} {ask}");
    }
}

#[test]
fn a_guide_sends_one_picture_and_no_input() {
    let step = json!({"app":"Notes","step":{"title":"Click File","x":1,"y":1}});
    let mut case = Case::new(
        &["--cloud-handoff", GUIDE, PICTURES],
        "custom/sees-all",
        vec![act("read"), says("custom", &step)],
        vec![Ok("Notes")],
    );
    let (ask, question) = case.start("guide");
    for part in [
        "Up to 40",
        "one step at a time",
        "a picture of the app you approve",
        "No input",
    ] {
        assert!(question.contains(part), "{part}: {question}");
    }
    let (ask, question) = asked(&case.yes(&ask));
    assert!(question.contains("send this one picture") && question.contains("up to 15 more looks"));
    let trace = case.yes(&ask);
    assert_eq!(trace.last().unwrap()["type"], "guide", "{trace:?}");
    assert!(case.engine.walking());
    assert_eq!(case.calls(), ["read"]);
    assert_eq!(case.sent(), [false, true]);
}

#[test]
fn a_window_behind_another_is_asked_for_with_the_same_words() {
    let mut case = Case::new(
        &["--cloud-bar", PICTURES],
        "custom/sees-all",
        vec![act("read"), done()],
        vec![Err(BEHIND), Ok("Notes")],
    );
    let (ask, _) = case.start("act");
    let (ask, _) = asked(&case.yes(&ask));
    let (ask, question) = asked(&case.yes(&ask));
    assert!(
        question
            .contains("Bring its window forward, then capture it and send this one picture and its title to custom/"),
        "{question}"
    );
    assert_eq!(case.yes(&ask).last().unwrap()["type"], "done");
    assert_eq!(case.sent(), [false, true]);
}

#[test]
fn a_checked_plan_reads_text_here_and_says_so() {
    let plan = json!({"run_plan":{"app":"Notes","steps":[{"kind":"click","title":"Open","label":"Open",
        "expect":{"kind":"tree_text","text":"Ready"}}]}});
    for marker in ["--cloud-bar", "--cloud-handoff"] {
        let mut case = Case::new(
            &[marker, PICTURES],
            "custom/sees-all",
            vec![act("read"), says("custom", &plan)],
            vec![Ok("Notes")],
        );
        let (ask, _) = case.start("act");
        let (ask, _) = asked(&case.yes(&ask));
        let (_, question) = asked(&case.yes(&ask));
        assert!(
            question.contains("read visible text on this PC")
                && question.contains("sends no image or recognized text to the model"),
            "{question}"
        );
        assert_eq!(case.sent(), [false, true]);
    }
}

#[test]
fn the_question_names_every_provider_and_says_that_pictures_go_there() {
    let brain = crate::brain::Brain::GeminiLive;
    let live = format!("{}/{}", brain.id(), crate::native_agent::hosted::brain_model(brain));
    for (marker, model) in [
        ("--cloud-bar", "openai/chosen"),
        ("--cloud-bar", "anthropic/chosen"),
        ("--cloud-handoff", "google/chosen"),
        ("--cloud-handoff", "deepseek/chosen"),
        ("--cloud-bar", "openrouter/some/chosen"),
        ("--realtime-bar", ""),
    ] {
        for (mode, flags) in [("act", &[PICTURES][..]), ("guide", &[GUIDE, PICTURES])] {
            let args = [&[marker], flags].concat();
            let mut config = launch(&args, "openai/chosen", None);
            if model.is_empty() {
                config.env[0].1 = brain.id().into();
                config.env[1].1 = crate::native_agent::hosted::brain_model(brain).into();
            } else {
                config.env = ModelRef::parse(model).unwrap().env().into();
            }
            let mut case = Case::at(config.clone(), Vec::new());
            let (ask, question) = case.start(mode);
            assert!(question.len() <= 4096);
            for part in [
                if model.is_empty() { &live } else { model },
                "over the network",
                "a picture of",
                "you approve",
                "The provider may keep what it gets.",
            ] {
                assert!(question.contains(part), "{part}: {question}");
            }
            assert!(!question.contains("No screenshots"));
            // The same worker without the marker keeps to captions, and says that.
            config.args.retain(|arg| arg != PICTURES);
            let mut plain = Case::at(config, Vec::new());
            let start = json!({"type":"start","text":"Save the note","mode":mode,"ui":["confirm_picture"]});
            let trace = plain.send(start);
            let question = trace.last().unwrap()["question"].as_str().unwrap();
            assert!(question.contains("No screenshots") && !question.contains("a picture of"));
            case.send(json!({"type":"answer","id":ask["id"],"allow":false}));
            assert!(case.engine.task.is_none() && case.calls().is_empty());
        }
    }
}

#[test]
fn private_demo_and_drive_workers_never_count_as_ones_that_send_pictures() {
    let case = Case::at(launch(&["--cloud-bar", PICTURES], "openai/chosen", None), Vec::new());
    let task = |engine: &Engine<_>| {
        let planner = Planner::new(&engine.invocation, "Save the note").unwrap();
        Task::new("t", "act", Route::Model(Box::new(planner)), None)
    };
    let mut engine = case.engine;
    let shown = task(&engine);
    assert!(engine.hosted_pictures(&shown) && engine.bar_plans(&shown));
    engine.private = true;
    assert!(!engine.hosted_pictures(&shown) && !engine.bar_plans(&shown));
    engine.private = false;
    // The app picked in Private mode gets its pictures there too, but no plan is offered and nothing is kept.
    engine.one_app = Some("Notes".into());
    assert!(engine.hosted_pictures(&shown) && !engine.bar_plans(&shown) && !engine.converses());
    engine.one_app = None;
    engine.captures = Some(Arc::new(|_, _| None));
    assert!(!engine.hosted_pictures(&shown));
    engine.captures = None;
    engine.fake = true;
    assert!(!engine.hosted_pictures(&shown));
    engine.fake = false;
    engine.cloud = None;
    assert!(!engine.hosted_pictures(&shown));
    assert!(planner::recipient(&engine.invocation).is_some());
}
