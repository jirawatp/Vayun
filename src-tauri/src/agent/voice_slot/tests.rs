//! Mailboxes stand in for both workers and the opener. No microphone, key,
//! network, model or desktop: the test build has no audio device either.
use super::super::{Running, Sink};
use super::*;
use serde_json::json;
use std::sync::mpsc;

const ON: &str = r#"{"dir":"command","type":"set_live_voice","on":true,"voice_provider":"openai"}"#;
const OFF: &str = r#"{"dir":"command","type":"set_live_voice","on":false,"why":"switch"}"#;
const TALKING: &str = r#"{"dir":"event","type":"live_voice","on":true,"connected":true,"spent_usd":0.1,"reason":""}"#;
const READY: &str = r#"{"dir":"event","type":"voice_ready"}"#;

struct Mailbox(mpsc::SyncSender<Value>);
impl AgentBackend for Mailbox {
    fn send(&mut self, line: &str) -> io::Result<()> {
        self.0
            .try_send(serde_json::from_str(line).unwrap())
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }
}

/// One conversation the test plays the worker of.
struct Talk {
    commands: mpsc::Receiver<Value>,
    emit: Emit,
    exit: Option<Exit>,
}

struct Bench {
    agent: Agent,
    events: mpsc::Receiver<Value>,
    talks: mpsc::Receiver<Talk>,
    /// What tasks tell the conversation. Only one that controls them has it.
    heard: mpsc::Receiver<TaskNote>,
    /// What the conversation says of itself: a request of its own can still arrive.
    ready: Arc<AtomicBool>,
}

fn launch(args: &[&str]) -> Invocation {
    Invocation {
        program: Default::default(),
        cwd: "absent-test-runtime".into(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        env: vec![],
    }
}

fn bench(controls_tasks: bool) -> Bench {
    let (tx, events) = mpsc::channel();
    let sink: Sink = Arc::new(move |line: String| {
        let _ = tx.send(serde_json::from_str(&line).unwrap());
    });
    let mut agent = Agent::new(|| panic!("no process exists here"), sink)
        .with_overlay_route(|command, _| match command["text"].as_str() {
            _ if command["type"] == "set_live_voice" => Ok(launch(&["--native-agent", "--realtime-voice"])),
            Some("refused") => Err("Pick another model in Settings."),
            _ => Ok(launch(&["--native-agent", "--ui-demo"])),
        })
        .with_drive_route(|call| {
            assert!(call.plain);
            Ok(launch(&["--native-agent", "--fake"]))
        });
    let (opened, talks) = mpsc::channel();
    let (ear, heard) = mpsc::sync_channel(32);
    let opened = Mutex::new(opened);
    let ready = Arc::new(AtomicBool::new(true));
    let says = ready.clone();
    agent.voice.open = Box::new(move |provider, config, emit, exit| {
        assert_eq!(provider, Provider::OpenAi);
        assert!(config.env.is_empty());
        let (tx, commands) = mpsc::sync_channel(8);
        let talk = Talk {
            commands,
            emit,
            exit: Some(exit),
        };
        opened
            .lock()
            .unwrap()
            .send(talk)
            .map_err(|_| io::Error::from(io::ErrorKind::Other))?;
        let ear = ear.clone();
        let feed = VoiceFeed {
            send: Arc::new(move |note| ear.try_send(note).is_ok()),
            ready: says.clone(),
            answers: false,
            words: true,
        };
        Ok(Opened {
            backend: Box::new(Mailbox(tx)),
            controls_tasks,
            // The slot gives no seat to a voice that says it controls nothing.
            feed: Some(feed),
        })
    });
    Bench {
        agent,
        events,
        talks,
        heard,
        ready,
    }
}

/// The end of a task whose worker broke. The worker still says so itself, or is gone before that and the Agent does.
fn ends(event: &Value, task: &str) -> bool {
    (event["type"] == "stopped" || event["type"] == "failed") && event["task"] == task
}

impl Bench {
    fn talk(&self) -> Talk {
        self.agent.duplex.request();
        self.agent.send(ON);
        let talk = self.talks.try_recv().unwrap();
        assert_eq!(
            talk.commands.try_recv().unwrap(),
            serde_json::from_str::<Value>(ON).unwrap()
        );
        (talk.emit)(TALKING.to_owned());
        assert_eq!(self.next()["on"], true);
        talk
    }

    /// A task worker the test plays, already running `task`.
    fn task(&self, args: &[&str]) -> mpsc::Receiver<Value> {
        let (tx, commands) = mpsc::sync_channel(8);
        *self.agent.running.lock().unwrap() = Some(Running {
            backend: Box::new(Mailbox(tx)),
            worker: Worker::UiDemo(launch(args)),
            alive: Arc::new(AtomicBool::new(true)),
            listens: false,
        });
        commands
    }

    fn next(&self) -> Value {
        self.events.recv_timeout(Duration::from_secs(3)).unwrap()
    }

    /// The next note, in short.
    fn note(&self) -> String {
        match self.heard.recv_timeout(Duration::from_secs(3)).unwrap() {
            TaskNote::Worker(_) => "worker".into(),
            TaskNote::Begun { task, request } => format!("{task} begun: {request}"),
            TaskNote::Asked { task, .. } => format!("{task} asked"),
            TaskNote::Answered { task, allow, .. } => format!("{task} answered {allow}"),
            TaskNote::Steered { task, taken, .. } => format!("{task} steered {taken}"),
            TaskNote::Resumed { task } => format!("{task} resumed"),
            TaskNote::Ended { task, done } => format!("{task} ended: {done:?}"),
            TaskNote::NotTaken { task } => format!("{task} not taken"),
        }
    }

    fn worker(&self) -> TaskControl {
        match self.heard.recv_timeout(Duration::from_secs(3)).unwrap() {
            TaskNote::Worker(control) => control,
            _ => panic!("a worker comes first"),
        }
    }

    /// Runs a Drive of the demo in a real worker, up to its first line.
    fn drive(&self, task: &str) {
        self.agent.send_remote(
            &json!({"dir":"command","type":"drive","task":task,"mode":"act","text":"Test"}).to_string(),
        );
        let first = self.next();
        assert_eq!((&first["type"], &first["task"]), (&json!("thinking"), &json!(task)));
    }

    fn quiet(&self) {
        assert!(self.events.try_recv().is_err());
    }
}

fn start(task: &str, text: &str) -> String {
    json!({"dir":"command","type":"start","task":task,"mode":"dry","text":text}).to_string()
}

#[test]
fn a_task_ends_the_conversation_first_and_then_runs() {
    let bench = bench(false);
    let talk = bench.talk();
    let commands = bench.task(&["--native-agent", "--ui-demo"]);
    bench.agent.send(&start("one", "go"));
    let ended = bench.next();
    assert_eq!((&ended["type"], &ended["on"]), (&json!("live_voice"), &json!(false)));
    assert!(ended["reason"].as_str().unwrap().contains("task started"));
    assert_eq!(commands.try_recv().unwrap()["type"], "start");
    assert!(bench.agent.is_busy() && !bench.agent.voice.is_up());
    assert!(!bench.agent.duplex.requested_or_active());
    // What the ended conversation still says or loses reaches nobody.
    (talk.emit)(TALKING.to_owned());
    (talk.emit)(READY.to_owned());
    talk.exit.unwrap()();
    bench.quiet();
    assert!(bench.agent.is_busy() && commands.try_recv().is_err());
    assert!(talk.commands.try_recv().is_err(), "voice was told of a task");
    assert!(
        bench.heard.try_recv().is_err(),
        "a voice that controls nothing hears nothing"
    );
}

#[test]
fn a_switch_that_is_still_pending_ends_as_well() {
    let bench = bench(false);
    let commands = bench.task(&["--native-agent", "--fake"]);
    bench.agent.running.lock().unwrap().as_mut().unwrap().worker = Worker::Drive(launch(&["--native-agent", "--fake"]));
    bench.agent.duplex.request();
    bench
        .agent
        .send_remote(r#"{"dir":"command","type":"drive","task":"one","mode":"act","text":"Test"}"#);
    assert_eq!(bench.next()["on"], false);
    assert_eq!(commands.try_recv().unwrap()["type"], "drive");
    assert!(!bench.agent.duplex.requested_or_active());
    // The switch arrives after the task: it is refused and the task stays.
    bench.agent.duplex.request();
    bench.agent.send(ON);
    let refused = bench.next();
    assert_eq!(
        (&refused["type"], &refused["on"]),
        (&json!("live_voice"), &json!(false))
    );
    assert!(refused["reason"].as_str().unwrap().contains("current task"));
    assert!(bench.agent.is_busy() && bench.talks.try_recv().is_err());
    assert!(!bench.agent.duplex.requested_or_active() && commands.try_recv().is_err());
}

#[test]
fn a_refused_task_leaves_the_conversation_and_the_other_worker_alone() {
    let bench = bench(false);
    let talk = bench.talk();
    let commands = bench.task(&["--native-agent", "--ui-demo"]);
    let generation = bench.agent.generation.load(Ordering::SeqCst);
    bench.agent.send(&start("one", "refused"));
    assert_eq!(
        bench.next(),
        json!({"dir":"event","type":"failed","task":"one","reason":"Pick another model in Settings.","detail":"nothing changed"})
    );
    bench.quiet();
    assert!(!bench.agent.is_busy() && bench.agent.voice.is_up());
    assert_eq!(bench.agent.generation.load(Ordering::SeqCst), generation);
    assert!(commands.try_recv().is_err() && talk.commands.try_recv().is_err());
}

#[test]
fn neither_worker_ends_the_other() {
    let bench = bench(true);
    let commands = bench.task(&["--native-agent", "--ui-demo"]);
    let mut talk = bench.talk();
    bench.agent.send(&start("one", "go"));
    assert_eq!(commands.try_recv().unwrap()["type"], "start");
    bench.quiet();
    talk.exit.take().unwrap()();
    assert_eq!(bench.next()["type"], "live_voice");
    bench.quiet();
    assert!(bench.agent.is_busy(), "the exit of voice failed a task");
    // The other way round, first for a replaced worker and then for one that
    // stops in the middle of its task.
    bench
        .agent
        .tracker
        .lock()
        .unwrap()
        .received(r#"{"type":"done","task":"one"}"#);
    let talk = bench.talk();
    bench.agent.restart();
    bench
        .agent
        .send_remote(r#"{"dir":"command","type":"drive","task":"two","mode":"act","text":"Test"}"#);
    assert_eq!(bench.next()["type"], "thinking");
    let broken = bench
        .agent
        .running
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .backend
        .send("no command");
    assert!(broken.is_err());
    // A touch on this computer pauses the real worker in between.
    let mut end = bench.next();
    if end["type"] == "paused" {
        end = bench.next();
    }
    assert!(ends(&end, "two"), "{end}");
    bench.quiet();
    assert!(bench.agent.voice.is_up() && !bench.agent.is_busy());
    bench.agent.send(OFF);
    assert_eq!(talk.commands.try_recv().unwrap()["on"], false);
}

#[test]
fn a_voice_that_controls_tasks_stays_on_and_hears_the_task() {
    let bench = bench(true);
    let talk = bench.talk();
    bench.agent.send(&start("no", "refused"));
    assert_eq!(bench.next()["type"], "failed");
    assert_eq!(bench.note(), "no ended: None", "without the reason");
    bench.drive("one");
    let task = bench.worker();
    assert_eq!(bench.note(), "one begun: ", "the words are not the person's");
    assert!(bench.agent.voice.is_up() && task.running());
    // The microphone still belongs to the conversation, never to the task.
    bench.agent.send(r#"{"dir":"command","type":"voice_sound","on":false}"#);
    assert_eq!(talk.commands.try_recv().unwrap()["type"], "voice_sound");
    (talk.emit)(READY.to_owned());
    let device = talk.commands.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(device["type"], "voice_device_failed");
    // Once it ends it hears no more.
    bench.agent.cancel_realtime_voice();
    assert_eq!(bench.next()["on"], false);
    bench.agent.send(r#"{"dir":"command","type":"stop","task":"one"}"#);
    assert_eq!(bench.next()["type"], "stopped");
    assert!(bench.heard.try_recv().is_err());
}

/// What was said to wait for an end starts as soon as voice hears of it, and the page takes no start for a task that it
/// still shows as running.
#[test]
fn what_voice_makes_of_an_end_comes_to_the_page_after_that_end() {
    let bench = bench(true);
    let talk = bench.talk();
    let (ended, ends) = mpsc::channel::<String>();
    let (said, done) = mpsc::channel();
    let done = Mutex::new(done);
    if let Some(feed) = &mut bench.agent.voice.seat.lock().unwrap().feed {
        feed.send = Arc::new(move |note| {
            if let TaskNote::Ended { task, .. } = note {
                let _ = ended.send(task);
                // The conversation's own thread gets the time to be too early.
                let _ = done.lock().unwrap().recv_timeout(Duration::from_millis(200));
            }
            true
        });
    }
    let emit = talk.emit;
    std::thread::spawn(move || {
        for task in ends {
            emit(json!({"dir":"event","type":"voice_request","text":task}).to_string());
            let _ = said.send(());
        }
    });
    let next = || {
        let event = bench.next();
        let of = if event["type"] == "voice_request" { &event["text"] } else { &event["task"] };
        format!("{} {}", event["type"].as_str().unwrap(), of.as_str().unwrap())
    };
    // Said by the worker.
    bench.drive("one");
    bench.agent.send(r#"{"dir":"command","type":"stop","task":"one"}"#);
    assert_eq!([next(), next()], ["stopped one", "voice_request one"]);
    // Said by the Agent, because no worker took it.
    bench.agent.send(&start("two", "refused"));
    assert_eq!([next(), next()], ["failed two", "voice_request two"]);
}

#[test]
fn the_end_of_the_app_ends_the_task_and_the_conversation_and_asks_nobody() {
    let bench = bench(true);
    let talk = bench.talk();
    bench.drive("one");
    let task = bench.worker();
    bench.agent.end_voice_at_exit();
    assert!(task.task().is_none() && !task.running(), "the task went on");
    let told = |commands: &mpsc::Receiver<Value>| matches!(commands.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    assert!(told(&talk.commands), "its worker is still there");
    assert!(!bench.agent.voice.is_up() && !bench.agent.duplex.requested_or_active());
    // What either of them still says is for nobody.
    (talk.emit)(TALKING.to_owned());
    talk.exit.unwrap()();
    std::thread::sleep(Duration::from_millis(30));
    bench.quiet();
}

#[test]
fn a_replaced_conversation_cannot_speak_for_the_next() {
    let bench = bench(false);
    let old = bench.talk();
    bench.agent.duplex.request();
    bench.agent.send(ON);
    let new = bench.talks.try_recv().unwrap();
    assert_eq!(new.commands.try_recv().unwrap()["on"], true);
    (old.emit)(READY.to_owned());
    (old.emit)(TALKING.to_owned());
    (old.emit)(r#"{"dir":"event","type":"live_voice","on":false,"reason":"old"}"#.to_owned());
    old.exit.unwrap()();
    bench.quiet();
    assert!(bench.agent.voice.is_up() && bench.agent.duplex.requested_or_active());
    new.exit.unwrap()();
    assert_eq!(bench.next()["on"], false);
    assert!(!bench.agent.voice.is_up() && !bench.agent.duplex.requested_or_active());
}

#[test]
fn both_workers_hear_of_privacy_and_input_settings() {
    let bench = bench(true);
    let commands = bench.task(&["--native-agent", "--ui-demo"]);
    let talk = bench.talk();
    for line in [
        r#"{"dir":"command","type":"private_mode","on":true}"#,
        r#"{"dir":"command","type":"input_settings","pause_on_input":false}"#,
    ] {
        bench.agent.tell_if_running(line).unwrap();
        let line: Value = serde_json::from_str(line).unwrap();
        assert_eq!(commands.try_recv().unwrap(), line);
        assert_eq!(talk.commands.try_recv().unwrap(), line);
    }
    // A conversation that cannot be told of Private mode does not go on.
    drop(talk.commands);
    bench
        .agent
        .tell_if_running(r#"{"dir":"command","type":"private_mode","on":true}"#)
        .unwrap();
    assert_eq!(bench.next()["on"], false);
    assert!(!bench.agent.voice.is_up());
}

#[test]
fn voice_commands_start_nothing_and_never_reach_a_task() {
    let bench = bench(false);
    let commands = bench.task(&["--native-agent", "--ui-demo"]);
    for busy in [false, true] {
        if busy {
            bench.agent.send(&start("one", "go"));
            assert_eq!(commands.try_recv().unwrap()["type"], "start");
        }
        for line in [
            r#"{"dir":"command","type":"voice_sound","on":true}"#,
            r#"{"dir":"command","type":"voice_queue_cancel"}"#,
            r#"{"dir":"command","type":"voice_pcm","pcm":"AAA="}"#,
            r#"{"dir":"command","type":"voice_device_failed","reason":"gone"}"#,
        ] {
            bench.agent.send(line);
        }
        bench.quiet();
        bench.agent.send(OFF);
        assert_eq!(bench.next(), serde_json::from_str::<Value>(VOICE_OFF).unwrap());
        assert!(commands.try_recv().is_err() && bench.talks.try_recv().is_err());
        assert_eq!(bench.agent.is_busy(), busy);
    }
    // Remote clients can turn voice off and nothing else.
    let bench = self::bench(true);
    let talk = bench.talk();
    bench
        .agent
        .send_remote(r#"{"dir":"command","type":"voice_sound","on":true}"#);
    assert!(talk.commands.try_recv().is_err());
    bench.agent.send_remote(OFF);
    assert_eq!(talk.commands.try_recv().unwrap()["on"], false);
}

#[test]
fn early_words_are_withdrawn_and_a_plain_false_is_no_obstacle() {
    let bench = bench(false);
    let talk = bench.talk();
    let commands = bench.task(&["--native-agent", "--ui-demo"]);
    let mut request: Value = serde_json::from_str(&start("one", "go")).unwrap();
    request["early"] = json!(true);
    bench.agent.send(&request.to_string());
    let withdrawn = bench.next();
    assert_eq!(
        (&withdrawn["type"], &withdrawn["withdrawn"]),
        (&json!("stopped"), &json!(true))
    );
    assert!(bench.agent.voice.is_up() && !bench.agent.is_busy());
    assert!(commands.try_recv().is_err() && talk.commands.try_recv().is_err());
    request["early"] = json!(false);
    bench.agent.send(&request.to_string());
    assert_eq!(bench.next()["type"], "live_voice");
    assert_eq!(
        commands.try_recv().unwrap(),
        serde_json::from_str::<Value>(&start("one", "go")).unwrap()
    );
    // Two values for one key are nobody's plain false.
    assert_eq!(
        super::super::without_early(r#"{"type":"start","early":true,"early":false}"#),
        None
    );
    // Nor is half a sentence a change of the task or a step of another program.
    for line in [
        r#"{"type":"follow_up","steer":true,"early":true}"#,
        r#"{"type":"drive","early":true}"#,
        r#"{"type":"start","early":1}"#,
    ] {
        assert_eq!(super::super::without_early(line), None, "{line}");
    }
}

/// As `bench`, where the test plays the worker of a model on this PC.
fn local_bench() -> (Bench, mpsc::Receiver<Value>) {
    const MODEL: &[&str] = &["--native-agent", "--local-visual"];
    let mut bench = bench(true);
    bench.agent = bench
        .agent
        .with_overlay_route(|command, _| match command["type"] == "set_live_voice" {
            true => Ok(launch(&["--native-agent", "--realtime-voice"])),
            false => Ok(launch(MODEL)),
        });
    let (tx, commands) = mpsc::sync_channel(8);
    *bench.agent.running.lock().unwrap() = Some(Running {
        backend: Box::new(Mailbox(tx)),
        worker: Worker::UiLocal(launch(MODEL)),
        alive: Arc::new(AtomicBool::new(true)),
        listens: false,
    });
    (bench, commands)
}

/// The first words of a sentence, and what the page sends of them.
fn half(task: &str, text: &str) -> String {
    let mut request: Value = serde_json::from_str(&start(task, text)).unwrap();
    request["early"] = json!(true);
    request.to_string()
}

fn withdrawn(bench: &Bench, task: &str) {
    let event = bench.next();
    assert_eq!(
        event,
        json!({"dir": "event", "type": "stopped", "task": task, "withdrawn": true})
    );
    assert!(!bench.agent.is_busy());
}

#[test]
fn the_worker_gets_the_first_words_only_from_a_conversation_that_hears_the_rest() {
    let (bench, commands) = local_bench();
    // Nobody listens.
    bench.agent.send(&half("one", "open the"));
    withdrawn(&bench, "one");
    let talk = bench.talk();
    // Another program never says half a sentence.
    bench.agent.send_remote(&half("two", "open the"));
    assert!(commands.try_recv().is_err());
    withdrawn(&bench, "two");
    // A conversation that is gone, or that says no request of its own can come any more.
    bench.ready.store(false, Ordering::Release);
    bench.agent.send(&half("three", "open the"));
    withdrawn(&bench, "three");
    assert!(commands.try_recv().is_err());

    bench.ready.store(true, Ordering::Release);
    bench.agent.send(&half("four", "open the"));
    let sent = commands.try_recv().unwrap();
    assert_eq!(sent, serde_json::from_str::<Value>(&half("four", "open the")).unwrap());
    assert!(bench.agent.is_busy() && bench.agent.voice.is_up());
    // It runs now, and half a sentence neither joins nor ends it, not even its own said twice.
    bench.agent.send(&half("four", "open the"));
    bench.agent.send(&half("four", "open the").replace("start", "follow_up"));
    bench.quiet();
    bench.agent.send(&half("five", "open the"));
    let refused = bench.next();
    assert_eq!((&refused["type"], &refused["task"]), (&json!("failed"), &json!("five")));
    assert!(commands.try_recv().is_err() && bench.agent.is_busy());
    assert!(talk.commands.try_recv().is_err());
}

#[test]
fn a_script_or_a_refused_choice_takes_the_first_words_back_and_the_whole_sentence_gets_the_reason() {
    let bench = bench(true);
    let _talk = bench.talk();
    let commands = bench.task(&["--native-agent", "--ui-demo"]);
    bench.agent.send(&half("one", "go"));
    withdrawn(&bench, "one");
    bench.agent.send(&half("two", "refused"));
    withdrawn(&bench, "two");
    assert!(commands.try_recv().is_err());
    bench.agent.send(&start("three", "refused"));
    let refused = bench.next();
    assert_eq!((&refused["type"], &refused["task"]), (&json!("failed"), &json!("three")));
    assert!(refused.to_string().contains("Pick another model in Settings."), "{refused}");
}

#[test]
fn a_script_is_sent_no_background_flag_and_nothing_else_is_changed() {
    let bench = bench(false);
    let commands = bench.task(&["--native-agent", "--ui-demo"]);
    let mut covered: Value = serde_json::from_str(&start("one", "go")).unwrap();
    covered["background"] = json!(true);
    bench.agent.send(&covered.to_string());
    covered.as_object_mut().unwrap().remove("background");
    assert_eq!(commands.try_recv().unwrap(), covered);
    assert!(bench.agent.is_busy());
    for (line, plain) in [
        (r#"{"type":"set_mode","background":true,"mode":"act"}"#, true),
        (r#"{"type":"set_mode","background":false}"#, true),
        (r#"{"type":"set_mode","mode":"act"}"#, false),
        ("[]", false),
        ("{", false),
    ] {
        let without = super::super::without_background(line);
        assert_eq!(without.is_some(), plain, "{line}");
        assert!(without.is_none_or(|line| !line.contains("background")));
    }
}

mod seat;
