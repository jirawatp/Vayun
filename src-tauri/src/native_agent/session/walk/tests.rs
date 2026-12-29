//! Whole guides. The model's answers and what Windows would say are written here.
use super::super::super::input_monitor::{self, Monitor};
use super::super::super::{desktop::Script, planner::scripted::Scripted, Message};
use super::*;
use std::cell::{Cell, RefCell};

type Events = RefCell<Vec<Value>>;

const RECT: [i32; 4] = [100, 200, 60, 40];
const IN: [i32; 2] = [110, 210];
const OUT: [i32; 2] = [10, 210];
const GONE: &str = "The window changed during the read.";

thread_local! {
    static PLACES: RefCell<Vec<(String, Place)>> = const { RefCell::new(Vec::new()) };
    static SEES: Cell<bool> = const { Cell::new(true) };
    // `stands` must be Send, so its switch belongs to the one spot it is for.
    static STANDS: Cell<bool> = const { Cell::new(true) };
}

fn eyes(app: &str, place: &Place) -> Option<Spot> {
    PLACES.with_borrow_mut(|places| places.push((app.into(), place.clone())));
    SEES.get().then(|| Spot {
        rect: RECT,
        round: true,
        stands: Box::new(|| STANDS.get()),
    })
}

fn token() -> Arc<AtomicBool> {
    Arc::default()
}

fn config() -> Invocation {
    Invocation {
        program: Default::default(),
        cwd: "absent".into(),
        args: vec!["--native-agent".into(), "--local-preview".into()],
        env: vec![
            ("VAYUN_PROVIDER".into(), "ollama".into()),
            ("VAYUN_MODEL".into(), "offline-check".into()),
        ],
    }
}

fn read(app: &str) -> Value {
    json!({"action":{"version":1,"kind":"read","app":app}})
}

fn step(title: &str) -> Value {
    json!({"app":"Notes","step":{"kind":"click","title":title,"target":"File"}})
}

fn engine<'a>(
    events: &'a Events,
    answers: Vec<Value>,
    looks: Vec<Result<&'static str, &'static str>>,
) -> Engine<impl Fn(String) + 'a> {
    let mut e = Engine::new(config(), |line| {
        events.borrow_mut().push(serde_json::from_str(&line).unwrap())
    });
    e.local_bar = Some(Arc::new(|_| false));
    e.eyes = Some(eyes);
    e.scripted = Some(Scripted {
        answers: answers.into(),
        sent: Vec::new(),
    });
    let mut desktop = Desktop::new(std::path::Path::new("absent"));
    desktop.script = Some(Script {
        acts: looks.into(),
        ..Default::default()
    });
    e.desktop = Some(desktop);
    SEES.set(true);
    STANDS.set(true);
    PLACES.take();
    e
}

fn say(e: &mut Engine<impl Fn(String)>, mut command: Value) {
    command["dir"] = json!("command");
    command["task"] = json!("t");
    e.accept(command, &token());
}

fn answer(id: &Value, allow: bool) -> Value {
    json!({"type":"answer","id":id,"allow":allow})
}

fn looked(e: &Engine<impl Fn(String)>) -> usize {
    let script = e.desktop.as_ref().unwrap().script.as_ref().unwrap();
    assert!(script.calls.iter().all(|call| call == "read"), "{:?}", script.calls);
    script.calls.len()
}

fn asked(events: &Events) -> Value {
    let ask = events.take().pop().unwrap();
    assert_eq!(ask["type"], "confirm", "{ask}");
    ask
}

/// The first question, a yes to it, and the question for the first look.
fn first_look(e: &mut Engine<impl Fn(String)>, events: &Events) -> Value {
    say(
        e,
        json!({"type":"start","text":"Export it","mode":"guide","ui":["confirm_picture"]}),
    );
    let ask = asked(events);
    say(e, answer(&ask["id"], true));
    asked(events)
}

/// The first step is on screen, with its circle.
fn circled(e: &mut Engine<impl Fn(String)>, events: &Events) -> Instant {
    let look = first_look(e, events);
    say(e, answer(&look["id"], true));
    let trace = events.take();
    let marks: Vec<_> = trace.iter().filter(|event| event["type"] == "guide").collect();
    let title = "Open the File menu";
    let [shown, mark] = marks[..] else { panic!("{trace:?}") };
    assert_eq!(
        (&shown["title"], &shown["shape"], shown.get("next")),
        (&json!(title), &json!("none"), None)
    );
    let expected = json!({"dir":"event","type":"guide","task":"t","n":1,"total":0,"title":title,"label":title,
        "shape":"circle","x":100,"y":200,"w":60,"h":40,"next":"guide-1"});
    assert_eq!((mark, trace.last().unwrap()), (&expected, &expected));
    assert!(e.walking());
    Instant::now()
}

fn guide<'a>(events: &'a Events, more: &[Value], looks: usize) -> Engine<impl Fn(String) + 'a> {
    let mut answers = vec![read("Notes"), step("Open the File menu")];
    answers.extend_from_slice(more);
    engine(events, answers, vec![Ok("Notes, 120 x 80"); looks])
}

fn hidden(events: &Events) {
    let trace = events.take();
    assert_eq!(trace.len(), 1, "{trace:?}");
    assert_eq!((&trace[0]["type"], &trace[0]["n"]), (&json!("guide"), &json!(1)));
    assert_eq!((&trace[0]["shape"], &trace[0]["w"]), (&json!("none"), &json!(0)));
    assert!(trace[0].get("acted").is_none());
}

#[test]
fn one_yes_covers_the_looks_that_its_question_names_and_each_step_follows_the_last() {
    let events = Events::default();
    let mut e = guide(&events, &[step("Click Export"), json!({"done":"It is exported"})], 3);
    let look = first_look(&mut e, &events);
    // Longer than the pill shows, so it is read in the panel first.
    assert!(look["id"].as_str().unwrap().starts_with("native-visual-"), "{look}");
    let words = look["question"].as_str().unwrap();
    for part in [
        "Notes",
        "up to 15 more looks",
        "within 5 minutes",
        "one after each step you do",
        "in front",
        "on this PC",
        "not kept or sent",
        "No input will be sent",
    ] {
        assert!(words.contains(part), "{part}: {words}");
    }
    assert_eq!(looked(&e), 0, "nothing looks before the yes");
    say(&mut e, json!({"type":"stop"}));

    let events = Events::default();
    let mut e = guide(&events, &[step("Click Export"), json!({"done":"It is exported"})], 3);
    let now = circled(&mut e, &events);
    assert_eq!(
        (looked(&e), PLACES.take()),
        (1, vec![("Notes".into(), Place::Named("File".into()))])
    );
    // Moving to the circle changes nothing. The click in it does, and the app gets a moment.
    input_monitor::act(IN, None);
    e.advance_walk(now);
    assert!(events.take().is_empty());
    input_monitor::act(IN, Some(false));
    e.advance_walk(now);
    let trace = events.take();
    assert_eq!(
        (trace.len(), &trace[0]["n"], &trace[0]["acted"]),
        (1, &json!(1), &json!(true))
    );
    e.advance_walk(now);
    assert_eq!(looked(&e), 1);
    e.advance_walk(now + QUIET);
    let trace = events.take();
    assert!(trace.iter().all(|event| event["type"] != "confirm"), "{trace:?}");
    let last = trace.last().unwrap();
    assert_eq!(
        (&last["n"], &last["title"], &last["next"]),
        (&json!(2), &json!("Click Export"), &json!("guide-2"))
    );
    assert_eq!(looked(&e), 2);
    // Next does what a click in the circle does.
    say(&mut e, answer(&json!("guide-2"), true));
    e.advance_walk(Instant::now() + QUIET);
    let trace = events.take();
    let done = trace.last().unwrap();
    assert_eq!(
        (&done["type"], &done["summary"]),
        (&json!("done"), &json!("It is exported"))
    );
    assert_eq!(looked(&e), 3);
    assert!(e.task.is_none() && e.walk_timeout().is_none());
    // The model heard of each step that the person did, and never of a picture.
    let sent = e.scripted.take().unwrap().sent;
    assert_eq!(sent.len(), 4);
    assert!(sent[3].wire.contains("Click Export") && sent.iter().all(|sent| !sent.picture));
}

/// The looks of a guide have no question of their own, and one more finds the control. All of them are in the log, the
/// time that the person takes for a step is not, and no word of a step or the window is.
#[test]
fn the_timing_log_counts_every_look_of_a_guide_and_nothing_of_the_steps() {
    let folder = tempfile::tempdir().unwrap();
    let events = Events::default();
    let mut e = guide(&events, &[step("Click Export"), json!({"done":"It is exported"})], 3);
    e.run_logs = Some(folder.path().into());
    circled(&mut e, &events);
    std::thread::sleep(Duration::from_millis(300));
    for n in ["guide-1", "guide-2"] {
        say(&mut e, answer(&json!(n), true));
        e.advance_walk(Instant::now() + QUIET);
    }
    assert!(e.task.is_none() && looked(&e) == 3);
    let file = std::fs::read_dir(folder.path()).unwrap().next().unwrap().unwrap();
    let log = std::fs::read_to_string(file.path()).unwrap();
    for word in ["Notes", "File", "Export", "Open", "Click"] {
        assert!(!log.contains(word), "{word}: {log}");
    }
    let lines: Vec<Value> = log.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let looks: Vec<_> = lines.iter().filter(|line| line["event"] == "tool_call").collect();
    // One more for the place of each of the two steps.
    assert_eq!(looks.len(), 3 + 2, "{log}");
    assert!(looks
        .iter()
        .all(|look| look["name"] == "read" && look["ms"].as_f64().unwrap() < 250.0));
    let calls = lines.iter().filter(|line| line["event"] == "model_call_ended").count();
    assert_eq!((calls, &lines.last().unwrap()["result"]), (4, &json!("answered")));
}

/// Only what the person did counts, and only once.
#[test]
fn a_follow_up_of_a_guide_knows_the_steps_that_the_person_did() {
    let events = Events::default();
    let mut e = guide(&events, &[step("Click Export")], 2);
    circled(&mut e, &events);
    for n in ["guide-1", "guide-1"] {
        say(&mut e, answer(&json!(n), true));
    }
    e.advance_walk(Instant::now() + QUIET);
    assert_eq!(events.take().last().unwrap()["title"], "Click Export");
    say(&mut e, json!({"type":"stop"}));
    let next = json!({"dir":"command","type":"follow_up","task":"t","mode":"guide","text":"And now?",
        "previous_request":"Export it","previous_summary":crate::native_agent::conversation::STOPPED});
    let kept = e.seat.take(&e.invocation, &next).unwrap();
    let done: Vec<_> = kept.turns[0]
        .steps()
        .iter()
        .filter(|step| !step.contains("Looking at"))
        .collect();
    assert_eq!(done, ["Open the File menu · Notes"]);
}

#[test]
fn a_no_and_an_old_question_end_the_guide_without_a_look() {
    for expired in [false, true] {
        let events = Events::default();
        let mut e = guide(&events, &[], 0);
        let look = first_look(&mut e, &events);
        if expired {
            e.expire_approval(Instant::now() + expiry::LIFETIME);
        } else {
            say(&mut e, answer(&look["id"], false));
        }
        assert!(e.task.is_none() && looked(&e) == 0);
    }
}

#[test]
fn another_app_or_a_used_up_yes_asks_again_and_a_no_leaves_the_step() {
    for name in ["another app", "number", "time"] {
        let events = Events::default();
        let other = if name == "another app" { "Mail" } else { "Notes" };
        // After a step the look is at the same app, so the other one comes from the model.
        let mut e = guide(&events, &[read(other)], 2);
        circled(&mut e, &events);
        let leave = e.task.as_mut().unwrap().walk.as_mut().unwrap().leave.as_mut().unwrap();
        assert_eq!((leave.left, leave.app.as_str()), (LOOKS - 1, "Notes"));
        match name {
            "number" => leave.left = 0,
            "time" => leave.until = Instant::now(),
            _ => leave.app = "Mail".into(),
        }
        say(&mut e, answer(&json!("guide-1"), true));
        e.advance_walk(Instant::now() + QUIET);
        let ask = asked(&events);
        assert!(ask["question"].as_str().unwrap().contains("Notes"), "{name}: {ask}");
        assert_eq!(looked(&e), 1, "{name}");
        say(&mut e, answer(&ask["id"], false));
        let trace = events.take();
        assert_eq!(
            (trace.len(), &trace[0]["type"], &trace[0]["summary"]),
            (1, &json!("done"), &json!(END))
        );
        assert!(e.task.is_none());
    }
}

#[test]
fn a_step_that_one_click_does_not_finish_waits_for_next() {
    let events = Events::default();
    let typed = json!({"app":"Notes","step":{"kind":"type","title":"Type the name","target":"File"}});
    let mut e = engine(&events, vec![read("Notes"), typed], vec![Ok("Notes")]);
    let look = first_look(&mut e, &events);
    say(&mut e, answer(&look["id"], true));
    let now = Instant::now();
    events.take();
    input_monitor::act(IN, Some(false));
    e.advance_walk(now);
    assert!(
        events.take().is_empty() && e.walking(),
        "a click into the field is not the text"
    );
    input_monitor::act(IN, None);
    e.advance_walk(now);
    e.advance_walk(now + AGAIN);
    assert_eq!(looked(&e), 1);
    let trace = events.take();
    assert!(trace.iter().all(|event| event.get("acted").is_none()), "{trace:?}");
}

#[test]
fn a_circle_goes_when_its_place_may_be_another_and_the_step_stays() {
    for name in [
        "nothing",
        "a move",
        "someone speaks",
        "a click elsewhere",
        "a key or the wheel",
        "another window or place",
    ] {
        let events = Events::default();
        let mut e = guide(&events, &[], 1);
        input_monitor::act(OUT, None);
        let now = circled(&mut e, &events);
        match name {
            "a move" => input_monitor::act(IN, None),
            "someone speaks" => {
                e.controls.hold(Holder::VoiceSoft);
            }
            "a click elsewhere" => input_monitor::act([11, 210], Some(false)),
            "a key or the wheel" => input_monitor::act(OUT, None),
            "another window or place" => STANDS.set(false),
            _ => {}
        }
        e.advance_walk(now);
        if matches!(name, "nothing" | "a move" | "someone speaks") {
            assert!(events.take().is_empty(), "{name}");
        } else {
            hidden(&events);
        }
        // Nobody did the step, so nothing looks and nothing is asked.
        e.advance_walk(now + AGAIN * 5);
        assert!(events.take().is_empty() && e.walking(), "{name}");
        assert_eq!(looked(&e), 1, "{name}");
    }
}

#[test]
fn the_words_are_enough_when_no_place_is_sure() {
    for stands in [false, true] {
        let events = Events::default();
        let mut e = guide(&events, &[], 1);
        SEES.set(!stands);
        STANDS.set(stands);
        let look = first_look(&mut e, &events);
        if !stands {
            // What a real look checks before it hands out a place.
            e.eyes = Some(|app, place| eyes(app, place).filter(|spot| (spot.stands)()));
        }
        say(&mut e, answer(&look["id"], true));
        let mark = events.take().pop().unwrap();
        assert_eq!((&mark["shape"], &mark["next"]), (&json!("none"), &json!("guide-1")));
        assert!(e.walking());
    }
}

#[test]
fn a_look_that_fails_comes_again_while_the_yes_lasts() {
    let events = Events::default();
    let answers = vec![read("Notes"), step("Open the File menu"), step("Click Export")];
    let mut e = engine(&events, answers, vec![Ok("Notes"), Err(GONE), Err(GONE), Ok("Notes")]);
    circled(&mut e, &events);
    say(&mut e, answer(&json!("guide-1"), true));
    events.take();
    let mut now = Instant::now() + QUIET;
    for tries in 2..=3 {
        e.advance_walk(now);
        assert!(e.walking(), "{:?}", events.take());
        assert_eq!(looked(&e), tries);
        assert!(events
            .take()
            .iter()
            .all(|event| event["type"] != "confirm" && event["type"] != "paused"));
        // Not at once.
        e.advance_walk(Instant::now());
        assert_eq!(looked(&e), tries);
        now = Instant::now() + AGAIN;
    }
    e.advance_walk(now);
    assert_eq!(events.take().last().unwrap()["title"], "Click Export");
}

#[test]
fn a_control_in_the_mailbox_stops_the_looking_and_after_a_pause_the_next_look_asks() {
    let events = Events::default();
    let mut e = guide(&events, &[], 1);
    circled(&mut e, &events);
    // Stop or Pause is on its way. Nothing looks or draws before it is read.
    let owner = e.task.as_ref().unwrap().walk.as_ref().unwrap().owner.clone();
    owner.store(true, Ordering::Release);
    input_monitor::act(IN, Some(false));
    e.advance_walk(Instant::now() + AGAIN);
    assert!(events.take().is_empty() && e.walk_timeout().is_none());
    say(&mut e, json!({"type":"pause"}));
    let trace = events.take();
    assert_eq!(
        (&trace[0]["type"], &trace[0]["shape"]),
        (&json!("guide"), &json!("none"))
    );
    assert_eq!((trace.len(), &trace[1]["type"]), (2, &json!("paused")));
    assert!(!e.walking());
    say(&mut e, answer(&json!("guide-1"), true));
    e.advance_walk(Instant::now() + AGAIN);
    assert!(events.take().is_empty());
    say(&mut e, json!({"type":"resume"}));
    let trace = events.take();
    assert_eq!((trace.len(), &trace[0]["type"]), (1, &json!("resumed")));
    // The step is still the person's.
    assert!(e.walking());
    say(&mut e, answer(&json!("guide-1"), true));
    e.advance_walk(Instant::now() + QUIET);
    let ask = asked(&events);
    assert!(ask["question"].as_str().unwrap().contains("more looks"), "{ask}");
    assert_eq!(looked(&e), 1);
    say(&mut e, json!({"type":"stop"}));
    assert_eq!(events.take().last().unwrap()["type"], "stopped");
    assert!(e.task.is_none());
}

#[test]
fn private_mode_and_a_change_end_the_looking_and_a_mode_does_not() {
    for (command, last) in [
        (json!({"type":"private_mode","on":true}), "failed"),
        (
            json!({"type":"input_settings","pause_on_input":true,"confirm_risky":true,"confirm_all":true}),
            "paused",
        ),
        (
            json!({"type":"follow_up","text":"Another way","steer":true,"ui":["confirm_picture"]}),
            "confirm",
        ),
    ] {
        let events = Events::default();
        let mut e = guide(&events, &[], 1);
        circled(&mut e, &events);
        say(&mut e, json!({"type":"set_mode","mode":"act"}));
        assert!(e.walking() && events.take().is_empty());
        say(&mut e, command);
        let trace = events.take();
        assert_eq!(trace.last().unwrap()["type"], last);
        assert!(!e.walking());
        if last == "confirm" {
            // The new words go to the model only after its own question, and the old yes is over.
            let question = trace.last().unwrap()["question"].as_str().unwrap();
            assert!(question.contains("Another way"), "{question}");
            let task = e.task.as_ref().unwrap();
            assert!(task.walk.as_ref().is_none_or(|walk| walk.leave.is_none()));
        }
        e.advance_walk(Instant::now() + AGAIN);
        assert_eq!(looked(&e), 1);
    }
}

#[test]
fn a_change_goes_on_from_the_steps_already_shown_after_a_new_look_with_its_own_yes() {
    let events = Events::default();
    let mut e = guide(&events, &[step("Click Export")], 2);
    circled(&mut e, &events);
    let change = json!({"type":"follow_up","text":"Another way","steer":true,"ui":["confirm_picture"]});
    say(&mut e, change);
    let trace = events.take();
    // The circle belonged to the task as it was.
    assert_eq!(
        (&trace[0]["type"], &trace[0]["shape"]),
        (&json!("guide"), &json!("none"))
    );
    say(&mut e, answer(&trace.last().unwrap()["id"], true));
    let look = asked(&events);
    assert!(look["question"].as_str().unwrap().contains("more looks"), "{look}");
    assert_eq!(looked(&e), 1);
    say(&mut e, answer(&look["id"], true));
    let last = events.take().pop().unwrap();
    assert_eq!((&last["n"], &last["title"]), (&json!(2), &json!("Click Export")));
    let sent = e.scripted.take().unwrap().sent;
    assert_eq!(sent.len(), 3);
    assert!(sent[2].wire.contains("Another way") && sent[2].wire.contains("has not said that this step is done"));
}

#[test]
fn an_answer_for_a_step_is_no_permission_and_an_old_one_changes_nothing() {
    let events = Events::default();
    let mut e = guide(&events, &[step("Click Export")], 2);
    first_look(&mut e, &events);
    say(&mut e, answer(&json!("guide-1"), true));
    assert!(!e.walking() && events.take().is_empty(), "the question is still open");
    assert_eq!(looked(&e), 0);

    let events = Events::default();
    let mut e = guide(&events, &[step("Click Export")], 2);
    circled(&mut e, &events);
    for (id, allow) in [
        ("guide-0", true),
        ("guide-2", true),
        ("guide-", true),
        ("guide--1", true),
        ("guide-1", false),
        ("guide-99999999999999999999999", true),
    ] {
        say(&mut e, answer(&json!(id), allow));
        assert!(events.take().is_empty(), "{id}");
    }
    say(&mut e, answer(&json!("guide-1"), true));
    assert_eq!(events.take()[0]["acted"], true);
    // A second press is for a step that is over.
    say(&mut e, answer(&json!("guide-1"), true));
    assert!(events.take().is_empty());
    e.advance_walk(Instant::now() + QUIET);
    assert_eq!(events.take().last().unwrap()["n"], 2);
    say(&mut e, answer(&json!("guide-1"), true));
    assert!(events.take().is_empty() && looked(&e) == 2);
}

#[test]
fn a_step_that_nobody_does_ends_as_a_question_does() {
    let events = Events::default();
    let mut e = guide(&events, &[], 1);
    circled(&mut e, &events);
    e.advance_walk(Instant::now() + WAITS);
    let trace = events.take();
    assert_eq!(
        (&trace[0]["shape"], &trace[1]["type"]),
        (&json!("none"), &json!("done"))
    );
    assert_eq!(trace[1]["summary"], END);
    assert!(e.task.is_none() && looked(&e) == 1);
}

#[test]
fn an_input_or_an_answer_for_another_app_is_never_done_or_shown() {
    for bad in [
        json!({"action":{"version":1,"kind":"click","app":"Notes","x":1,"y":2}}),
        json!({"app":"Mail","step":{"title":"Click Send"}}),
        read("Notes"),
    ] {
        let events = Events::default();
        let mut e = guide(&events, std::slice::from_ref(&bad), 2);
        circled(&mut e, &events);
        say(&mut e, answer(&json!("guide-1"), true));
        events.take();
        e.advance_walk(Instant::now() + QUIET);
        let trace = events.take();
        assert_eq!(trace.last().unwrap()["type"], "failed", "{bad}: {trace:?}");
        assert!(trace
            .iter()
            .all(|event| !matches!(event["type"].as_str(), Some("guide" | "confirm"))));
        assert!(e.task.is_none() && looked(&e) == 2);
    }
}

#[test]
fn a_key_in_a_title_is_taken_out() {
    let events = Events::default();
    let key = format!("sk-{}", "a1".repeat(24));
    let mut e = engine(
        &events,
        vec![read("Notes"), step(&format!("Paste {key} here"))],
        vec![Ok("Notes")],
    );
    let look = first_look(&mut e, &events);
    say(&mut e, answer(&look["id"], true));
    let trace = json!(events.take()).to_string();
    assert!(trace.contains("Paste") && !trace.contains(&key), "{trace}");
}

#[test]
fn the_persons_input_neither_pauses_a_guide_nor_streams() {
    let events = Events::default();
    let mut e = guide(&events, &[], 1);
    let mut monitor = Monitor::new(&config());
    circled(&mut e, &events);
    for _ in 0..3 {
        input_monitor::act(OUT, None);
        let wait = monitor.timeout(&e).unwrap();
        assert!(wait >= SHOWN && wait <= WAITS, "{wait:?}");
        monitor.poll(&mut e);
        assert!(e.walking() && !input_monitor::armed());
    }
    assert!(events.take().iter().all(|event| event["type"] != "paused"));
    // The next task is watched like any other.
    let stop = Message {
        command: json!({"dir":"command","type":"stop","task":"t"}),
        cancelled: token(),
    };
    monitor.accept(&mut e, stop);
    assert!(!e.walking() && monitor.timeout(&e).is_none());
}
