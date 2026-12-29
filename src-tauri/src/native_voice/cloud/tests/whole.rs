//! A whole task beside a whole conversation: the real Agent with a worker of its own for the Demo or for a local model
//! that is never reached, the real conversation with all its threads, and a service that says what the test wants. Each
//! test does itself what the page does with a spoken wish. No network, device, model, key, window or input.
use super::*;
use crate::agent::Agent;
use crate::backend::Invocation;
use crate::native_agent::holds::VoiceFeed;

mod early;
mod stories;

const REQUEST: &str = "open the notes";
const SILENT: Shares = Shares {
    answers: true,
    task: false,
    idle: false,
    early: false,
};

/// Asks before each input, and paints what it would do.
const DEMO: &[&str] = &["--native-agent", "--fake", "--ui-demo", "--confirm-all"];
/// Asks before a local model is given the task.
const PLANNER: &[&str] = &["--native-agent", "--local-visual"];

struct House {
    stage: Stage,
    agent: Agent,
    events: mpsc::Receiver<Value>,
    seen: Vec<Value>,
    rooms: Arc<Rooms>,
    /// The sentences that went to the service.
    said: usize,
}

fn worker(args: &[&str]) -> Invocation {
    Invocation {
        program: Default::default(),
        cwd: "absent-test-runtime".into(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        env: vec![
            ("VAYUN_PROVIDER".into(), "ollama".into()),
            ("VAYUN_MODEL".into(), "offline-check".into()),
        ],
    }
}

fn voice(shares: Shares) -> Invocation {
    let marks = [
        ("--voice-answers", shares.answers),
        ("--voice-task-picture", shares.task),
        ("--voice-screen", shares.idle),
        ("--voice-early", shares.early),
    ];
    let marks = marks.into_iter().filter(|(_, on)| *on).map(|(mark, _)| mark);
    let args: Vec<&str> = ["--native-agent", "--realtime-voice"]
        .into_iter()
        .chain(marks)
        .collect();
    Invocation {
        env: vec![],
        ..worker(&args)
    }
}

impl House {
    fn new(stage: Stage, shares: Shares, task: &'static [&'static str]) -> Self {
        let stage = Stage { ..stage };
        let rooms = Arc::<Rooms>::default();
        let (tx, events) = mpsc::channel();
        let sink = move |line: String| {
            let _ = tx.send(serde_json::from_str(&line).unwrap());
        };
        let (studio, count) = (stage.clone(), rooms.clone());
        let agent = Agent::new(|| panic!("no process exists here"), Arc::new(sink))
            .with_overlay_route(move |command, _| {
                Ok(if command["type"] == "set_live_voice" {
                    voice(shares)
                } else {
                    worker(task)
                })
            })
            .with_drive_route(|_| Ok(worker(&["--native-agent", "--fake"])))
            .with_conversation(move |provider, config, emit, exit| {
                assert_eq!(provider, Provider::OpenAi);
                let shares = crate::native_voice::bar::shares(config).unwrap();
                let backend = launch(studio.clone(), None, shares, emit, exit, count.clone())?;
                let feed: VoiceFeed = backend.hub.feed();
                Ok((Box::new(backend) as Box<dyn AgentBackend>, feed))
            });
        Self {
            stage,
            agent,
            events,
            seen: Vec::new(),
            rooms,
            said: 0,
        }
    }

    /// The microphone is open and the service is there.
    fn listening(stage: Stage, shares: Shares, task: &'static [&'static str]) -> Self {
        let mut house = Self::new(stage, shares, task);
        house.on();
        house.until(|e| e["type"] == "live_voice" && e["connected"] == true);
        house
    }

    /// The person started a task with the keyboard, and it waits at its first question.
    fn asking(stage: Stage, task: &'static [&'static str]) -> (Self, Value) {
        let mut house = Self::listening(stage, SILENT, task);
        house.start("t1", REQUEST);
        let question = house.question();
        (house, question)
    }

    fn on(&self) {
        self.agent.ask_for_microphone();
        self.agent.send(&on().to_string());
    }

    fn off(&self) {
        self.tell(json!({"type": "set_live_voice", "on": false, "why": "switch"}));
    }

    /// What the page sends.
    fn tell(&self, mut command: Value) {
        command["dir"] = json!("command");
        self.agent.send(&command.to_string());
    }

    fn start(&self, task: &str, text: &str) {
        self.tell(json!({"type": "start", "task": task, "mode": "act", "text": text, "ui": ["confirm_picture"]}));
    }

    fn change(&self, task: &str, text: &str) {
        self.tell(json!({"type": "follow_up", "task": task, "text": text, "steer": true, "ui": ["confirm_picture"]}));
    }

    fn answer(&self, id: &Value, allow: bool) {
        self.tell(json!({"type": "answer", "task": "t1", "id": id, "allow": allow}));
    }

    fn hears(&self, markers: &[u8]) {
        for marker in markers {
            self.agent.send(&pcm(*marker).to_string());
        }
    }

    /// A sentence without a word that this computer knows, and what the service makes of it.
    fn says(&mut self, words: &str, call: Value) {
        self.hears(&[START, SPEECH, END]);
        let n = self.spoke();
        self.makes_of(n, words, call);
    }

    /// The sentence went to the service. Its number there.
    fn spoke(&mut self) -> usize {
        self.said += 1;
        self.stage.sent("input_audio_buffer.commit", self.said);
        self.said
    }

    /// What the service writes down of sentence `n`, and the call that it makes for it.
    fn makes_of(&self, n: usize, words: &str, mut call: Value) {
        if call.get("evidence").is_none() {
            call["evidence"] = words.into();
        }
        // A whole sentence that says what it means, unless the test says otherwise.
        for (name, usual) in [("complete", true), ("needs_which", false)] {
            if call.get(name).is_none() {
                call[name] = usual.into();
            }
        }
        let (item, response) = (format!("i{n}"), format!("r{n}"));
        self.stage.serve([
            json!({"type": "input_audio_buffer.committed", "item_id": item}),
            json!({"type": "conversation.item.input_audio_transcription.completed", "item_id": item,
                   "transcript": words}),
            json!({"type": "response.created", "response": {"id": response}}),
            json!({"type": "response.function_call_arguments.done", "response_id": response,
                   "call_id": format!("c{n}"), "name": "intent", "arguments": call.to_string()}),
            json!({"type": "response.done", "response": {"id": response, "usage": small_cost()}}),
        ]);
    }

    fn until(&mut self, wanted: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok(event) = self.events.recv_timeout(left) else {
                panic!("the event did not come after {:?}", self.seen);
            };
            self.seen.push(event.clone());
            if wanted(&event) {
                return event;
            }
        }
    }

    fn event(&mut self, kind: &str) -> Value {
        self.until(|e| e["type"] == kind)
    }

    fn question(&mut self) -> Value {
        self.event("confirm")["id"].clone()
    }

    fn intent(&mut self, kind: &str) -> Value {
        self.until(|e| e["type"] == "voice_intent" && e["intent"] == kind)
    }

    fn goes_off(&mut self) -> Value {
        self.until(|e| e["type"] == "live_voice" && e["on"] == false)
    }

    /// All that comes in this time.
    fn quiet(&mut self, time: Duration) -> Vec<Value> {
        thread::sleep(time);
        let new: Vec<Value> = self.events.try_iter().collect();
        self.seen.extend(new.iter().cloned());
        new
    }

    fn count(&self, kind: &str) -> usize {
        self.seen.iter().filter(|e| e["type"] == kind).count()
    }

    /// The conversation's thread goes no further while the stage says so.
    fn hangs(&self) {
        hold(&self.stage.hangs, true);
        self.hears(&[HANG]);
        eventually("it did not hang", || self.stage.hung.load(Ordering::Acquire));
    }

    fn told(&self) -> String {
        let server = self.stage.server.lock().unwrap();
        server.sent.iter().map(Value::to_string).collect()
    }
}

fn hold(flag: &AtomicBool, on: bool) {
    flag.store(on, Ordering::Release);
}

fn none_of(events: &[Value], kinds: &[&str]) {
    for event in events {
        assert!(!kinds.iter().any(|kind| event["type"] == *kind), "{event}");
    }
}

#[test]
fn a_task_asked_for_aloud_is_answered_aloud() {
    let mut house = House::listening(Stage::default(), SILENT, DEMO);
    house.says(REQUEST, json!({"kind": "request"}));
    let request = house.event("voice_request");
    assert_eq!((&request["submit"], &request["text"]), (&json!(true), &json!(REQUEST)));
    house.start("t1", REQUEST);
    let asked = house.event("confirm");
    let words = asked["question"].as_str().unwrap().to_owned();
    assert!(house.agent.is_busy() && house.agent.voiced());

    house.says("yes", json!({"kind": "answer", "answer": "allow"}));
    let yes = house.event("voice_answer");
    assert_eq!(
        (&yes["id"], &yes["task"], &yes["allow"]),
        (&asked["id"], &json!("t1"), &json!(true))
    );
    assert_eq!(house.count("step"), 1, "voice itself allows nothing");
    house.answer(&yes["id"], true);
    let ran = house.event("step");
    assert_eq!(ran["title"], "Opening the File menu");
    let asked_second = house.event("confirm");
    assert!(house
        .seen
        .iter()
        .any(|e| e["type"] == "voice_intent" && e["intent"] == "answer" && e["done"] == true));

    house.says("no", json!({"kind": "answer", "answer": "deny"}));
    let no = house.event("voice_answer");
    assert_eq!((&no["id"], &no["allow"]), (&asked_second["id"], &json!(false)));
    house.answer(&no["id"], false);
    assert_eq!(house.intent("answer")["done"], true);
    house.quiet(Duration::from_millis(200));
    let refused =
        |e: &Value| e["type"] == "step" && asked_second["question"] == format!("{}?", e["title"].as_str().unwrap());
    assert!(!house.seen.iter().any(refused), "what was refused does not run");
    assert_eq!(house.count("voice_answer"), 2);
    // The words of the question are in the question alone. Nobody ticked the box that shares them.
    for event in house.seen.iter().filter(|e| e["type"] != "confirm") {
        assert!(!event.to_string().contains(&words), "{event}");
    }
    assert!(!house.told().contains(&words));
}

#[test]
fn a_yes_the_page_does_not_pass_on_leaves_the_question_to_the_screen() {
    for why in ["look", "busy", "gone", "off"] {
        let (mut house, question) = House::asking(Stage::default(), DEMO);
        house.says("yes", json!({"kind": "answer", "answer": "allow"}));
        let yes = house.event("voice_answer");
        house.tell(json!({"type": "voice_refused", "what": "answer", "why": why, "task": "t1", "id": yes["id"]}));
        let told = house.intent("answer");
        assert_eq!(
            (&told["done"], &told["note"]),
            (&json!(false), &json!(strings::ON_THE_SCREEN)),
            "{why}"
        );
        none_of(&house.quiet(Duration::from_millis(100)), &["step", "voice_answer"]);
        house.answer(&question, true);
        assert_eq!(house.event("step")["title"], "Opening the File menu", "{why}");
        assert_eq!(house.count("voice_answer"), 1, "{why}");
    }
}

#[test]
fn a_button_and_a_spoken_yes_at_the_same_time_are_one_answer() {
    let (mut house, question) = House::asking(Stage::default(), DEMO);
    house.says("yes", json!({"kind": "answer", "answer": "allow"}));
    let yes = house.event("voice_answer");
    house.answer(&question, true);
    // The page no longer knows the question, and passes the spoken one on to nobody. Even if it did, it is over.
    house.tell(json!({"type": "voice_refused", "what": "answer", "why": "gone", "task": "t1", "id": yes["id"]}));
    house.answer(&question, true);
    let next = house.question();
    assert_ne!(next, question);
    none_of(&house.quiet(Duration::from_millis(200)), &["step", "confirm"]);
    assert_eq!(house.count("step"), 2, "the first look, and one step for one answer");
    let intents = house.seen.iter().filter(|e| e["type"] == "voice_intent").count();
    assert_eq!((house.count("voice_answer"), intents), (1, 1));

    // The button said no first.
    let (mut house, question) = House::asking(Stage::default(), DEMO);
    house.says("yes", json!({"kind": "answer", "answer": "allow"}));
    house.event("voice_answer");
    house.answer(&question, false);
    house.answer(&question, true);
    assert_eq!(house.intent("answer")["done"], false);
    house.quiet(Duration::from_millis(200));
    assert_eq!(house.count("step"), 1);
}

#[test]
fn a_stop_said_before_the_task_begins_lets_it_ask_and_do_nothing() {
    for off in [false, true] {
        let mut house = House::listening(Stage::default(), SILENT, DEMO);
        house.says(REQUEST, json!({"kind": "request"}));
        house.event("voice_request");
        house.hears(&[START, STOP, END]);
        house.intent("pause");
        if off {
            // It comes long after the switch went off, and the conversation still waits for it.
            house.off();
            house.goes_off();
            house.stage.skew_ms.store(9_000, Ordering::Release);
        }
        assert!(house.agent.voiced());
        house.start("t1", REQUEST);
        house.until(|e| e["type"] == "paused" || e["type"] == "stopped");
        house.quiet(Duration::from_millis(1_200));
        none_of(&house.seen, &["confirm", "step"]);
    }
}

#[test]
fn a_stop_said_before_a_setting_changed_still_finds_its_task() {
    // The first task of the app, one for the same worker, and one for a worker with the new settings.
    for (worker, replaced) in [(false, false), (true, false), (true, true)] {
        let mut house = House::listening(Stage::default(), SILENT, DEMO);
        if worker {
            house.start("t0", "read the calendar");
            house.question();
            house.tell(json!({"type": "stop", "task": "t0"}));
            house.event("stopped");
        }
        house.says(REQUEST, json!({"kind": "request"}));
        house.event("voice_request");
        house.hears(&[START, STOP, END]);
        house.intent("pause");
        house.agent.cancel_realtime_voice();
        house.goes_off();
        if replaced {
            house.agent.restart();
        }
        house.quiet(Duration::from_millis(100));
        assert!(house.agent.voiced(), "the request may still come");
        house.seen.clear();
        house.start("t1", REQUEST);
        house.until(|e| e["type"] == "paused" || e["type"] == "stopped");
        house.quiet(Duration::from_millis(1_200));
        none_of(&house.seen, &["confirm", "step"]);
        let rooms = house.rooms.clone();
        eventually("it goes on", || rooms.count() == 0);
        eventually("it is still there", || !house.agent.voiced());
    }
}

#[test]
fn a_task_long_after_the_switch_went_off_waits_for_nobody() {
    let mut house = House::listening(Stage::default(), SILENT, DEMO);
    house.says(REQUEST, json!({"kind": "request"}));
    house.event("voice_request");
    house.off();
    house.goes_off();
    house.stage.skew_ms.store(10_500, Ordering::Release);
    let rooms = house.rooms.clone();
    eventually("it waits on", || rooms.count() == 0);
    assert!(!house.agent.voiced());
    house.start("t1", REQUEST);
    house.question();
}

#[test]
fn a_voice_that_does_not_answer_leaves_the_start_to_the_person() {
    let stage = Stage::default();
    let mut house = House::listening(stage.clone(), SILENT, DEMO);
    house.hangs();
    house.start("t1", REQUEST);
    let paused = house.event("paused");
    assert_eq!(paused["reason"], "Voice did not answer. Press Resume to start.");
    hold(&stage.hangs, false);
    house.quiet(Duration::from_millis(1_200));
    none_of(&house.seen, &["confirm", "step", "resumed"]);
    house.tell(json!({"type": "resume", "task": "t1"}));
    house.question();
}

#[test]
fn a_change_said_aloud_asks_again_before_the_model_gets_it() {
    let (mut house, first) = House::asking(Stage::default(), PLANNER);
    house.says("only the titles", json!({"kind": "change"}));
    let change = house.event("voice_steer");
    assert_eq!(
        (&change["task"], &change["text"]),
        (&json!("t1"), &json!("only the titles"))
    );
    house.change("t1", "only the titles");
    assert_eq!(house.event("steer")["state"], "taken");
    let asked = house.event("confirm");
    assert_ne!(asked["id"], first);
    assert!(asked["question"].as_str().unwrap().contains("updated task"));
    eventually("voice did not hear of it", || {
        house.told().contains("function_call_output")
    });
    house.quiet(Duration::from_millis(100));
    assert!(house
        .seen
        .iter()
        .any(|e| e["type"] == "voice_intent" && e["intent"] == "steer" && e["done"] == true));

    // A typed one that takes the place of a spoken one: neither is lost, and each counts once.
    house.says("only the first one", json!({"kind": "change"}));
    house.event("voice_steer");
    house.change("t1", "only the last one");
    house.tell(json!({"type": "voice_refused", "what": "steer", "why": "busy", "task": "t1"}));
    let told = house.intent("steer");
    assert_eq!((&told["done"], house.count("voice_steer")), (&json!(false), 2));
}

#[test]
fn a_change_said_to_a_task_that_ended_reaches_no_other_one() {
    let (mut house, _) = House::asking(Stage::default(), PLANNER);
    house.says("only the titles", json!({"kind": "change"}));
    house.event("voice_steer");
    house.tell(json!({"type": "stop", "task": "t1"}));
    house.event("stopped");
    house.change("t1", "only the titles");
    house.until(|e| e["type"] == "steer" && e["state"] == "not_taken");
    house.quiet(Duration::from_millis(200));
    let told: Vec<_> = house.seen.iter().filter(|e| e["type"] == "voice_intent").collect();
    assert_eq!((told.len(), &told[0]["done"]), (1, &json!(false)));
    assert!(!house.agent.is_busy());
    house.start("t2", "read the calendar");
    let question = house.event("confirm");
    assert!(!question.to_string().contains("titles"));
    assert_eq!(house.count("voice_request"), 0);
}

#[test]
fn speech_that_was_none_costs_an_open_question_nothing() {
    let (mut house, question) = House::asking(Stage::default(), DEMO);
    for _ in 0..5 {
        house.hears(&[START, SPEECH, NOISE]);
    }
    none_of(&house.quiet(Duration::from_millis(200)), &["confirm", "step", "paused"]);
    house.answer(&question, true);
    assert_eq!(house.event("step")["title"], "Opening the File menu");
    // Between two questions it holds the task, and the next question comes once.
    for _ in 0..5 {
        house.hears(&[START, SPEECH, NOISE]);
    }
    house.question();
    house.quiet(Duration::from_millis(200));
    assert_eq!(house.count("confirm"), 2);
}

#[test]
fn a_stop_said_during_a_step_pauses_until_the_person_goes_on() {
    let (mut house, question) = House::asking(Stage::default(), DEMO);
    house.answer(&question, true);
    house.event("step");
    house.hears(&[START, STOP, END]);
    house.until(|e| e["type"] == "paused" && e["reason"] == "Paused by voice");
    none_of(
        &house.quiet(Duration::from_millis(1_200)),
        &["confirm", "step", "resumed"],
    );
    house.tell(json!({"type": "resume", "task": "t1"}));
    house.event("resumed");
    let next = house.question();
    assert_ne!(next, question);
}

#[test]
fn private_mode_ends_the_conversation_and_nothing_of_the_question_leaves() {
    let shares = Shares { task: true, ..SILENT };
    let mut house = House::listening(Stage::default(), shares, DEMO);
    house.start("t1", REQUEST);
    let question = house.question();
    house
        .agent
        .tell_if_running(r#"{"dir":"command","type":"private_mode","on":true}"#)
        .unwrap();
    assert_eq!(house.goes_off()["reason"], strings::PRIVATE_REFUSAL);
    let told = house.told();
    house.hears(&[START, LONG, END]);
    house.answer(&question, false);
    house.quiet(Duration::from_millis(200));
    assert_eq!(house.told(), told);
    let rooms = house.rooms.clone();
    eventually("it goes on", || rooms.count() == 0);
}

#[test]
fn a_worker_that_is_replaced_during_a_hold_leaves_nothing_of_it() {
    let (mut house, question) = House::asking(Stage::default(), DEMO);
    house.answer(&question, true);
    house.event("step");
    house.hears(&[START]);
    house.event("paused");
    house.tell(json!({"type": "stop", "task": "t1"}));
    house.event("stopped");
    // An MCP client's task needs another worker. The person still speaks, and that was to the task before.
    let remote = |command: Value| house.agent.send_remote(&command.to_string());
    let step = |id: &str| {
        json!({"dir": "command", "type": "step", "task": "d1", "id": id,
               "code": "computer.app(\"Demo\").element(1).click()"})
    };
    remote(json!({"dir": "command", "type": "drive", "task": "d1", "mode": "act", "text": "Test"}));
    remote(step("a"));
    // It gets as far as its question: nothing holds it, and voice, which let it begin, knows of it.
    let asked = house.event("confirm");
    assert_eq!(asked["task"], "d1");
    house.tell(json!({"type": "answer", "task": "d1", "id": asked["id"], "allow": false}));
    house.event("step_result");
    house.hears(&[NOISE, START, STOP, END]);
    house.until(|e| e["type"] == "paused" && e["task"] == "d1" && e["reason"] != "Holding…");
    house.agent.send_remote(&step("b").to_string());
    let result = house.event("step_result");
    assert_eq!(
        (&result["id"], &result["outcome"]),
        (&json!("b"), &json!("not_run")),
        "{result}"
    );
    none_of(&house.quiet(Duration::from_millis(200)), &["confirm", "step"]);
}

#[test]
fn at_most_two_conversations_live_at_once() {
    let stage = Stage::default();
    hold(&stage.loading, true);
    let mut house = House::new(stage.clone(), SILENT, DEMO);
    for _ in 0..2 {
        house.on();
        house.until(|e| e["type"] == "live_voice" && e["on"] == true);
        house.off();
        house.goes_off();
    }
    house.on();
    assert_eq!(house.goes_off()["reason"], BUSY);
    assert_eq!(house.rooms.count(), 2);
    hold(&stage.loading, false);
    let rooms = house.rooms.clone();
    eventually("they did not end", || rooms.count() == 0);
    house.on();
    house.until(|e| e["type"] == "live_voice" && e["connected"] == true);
}

#[test]
fn a_changed_setting_ends_voice_and_the_task_goes_on() {
    let (mut house, question) = House::asking(Stage::default(), DEMO);
    house.agent.cancel_realtime_voice();
    assert!(house.goes_off()["reason"]
        .as_str()
        .is_some_and(|reason| !reason.is_empty()));
    let rooms = house.rooms.clone();
    eventually("it goes on", || rooms.count() == 0);
    assert!(house.agent.is_busy() && !house.agent.voiced());
    house.answer(&question, true);
    house.event("step");
    house.question();
    assert_eq!(house.count("stopped") + house.count("failed"), 0);
}

#[test]
fn a_conversation_that_breaks_while_it_holds_leaves_the_task_to_the_button() {
    let (mut house, question) = House::asking(Stage::default(), DEMO);
    house.answer(&question, true);
    house.event("step");
    house.hears(&[START]);
    house.event("paused");
    house.hears(&[PANIC]);
    assert_eq!(house.goes_off()["reason"], CUT_OFF);
    none_of(
        &house.quiet(Duration::from_millis(1_200)),
        &["confirm", "step", "resumed"],
    );
    house.tell(json!({"type": "resume", "task": "t1"}));
    house.question();
}

#[test]
fn a_task_worker_that_is_gone_ends_what_voice_held() {
    let (mut house, question) = House::asking(Stage::default(), DEMO);
    house.answer(&question, true);
    house.event("step");
    house.hears(&[START]);
    house.event("paused");
    house.tell(json!({"type": "stop", "task": "t1"}));
    house.event("stopped");
    house.agent.restart();
    house.hears(&[NOISE]);
    house.start("t2", REQUEST);
    // The same conversation lets the task of the new worker begin.
    house.until(|e| e["type"] == "confirm" && e["task"] == "t2");
}

#[test]
fn the_end_of_the_app_pays_for_an_open_connection() {
    let (mut house, _) = House::asking(Stage::default(), DEMO);
    house.hears(&[START, SPEECH, END]);
    house.stage.sent("response.create", 1);
    let rooms = house.rooms.clone();
    assert!(!settled(&rooms, Duration::from_millis(20)));
    house.quiet(Duration::ZERO);
    house.agent.end_voice_at_exit();
    assert!(settled(&rooms, WAIT));
    assert_eq!(*house.stage.charges.lock().unwrap(), [0.05]);
    none_of(
        &house.quiet(Duration::from_millis(50)),
        &["step", "confirm", "voice_request"],
    );
    assert!(!house.agent.voiced());
}
