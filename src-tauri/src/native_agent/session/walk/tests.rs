use super::super::super::input_monitor::{self, Monitor};
use super::super::super::planner::Turn;
use super::*;
use std::cell::{Cell, RefCell};

type Events = RefCell<Vec<Value>>;

const RECT: [i32; 4] = [100, 200, 60, 40];
const IN: [i32; 2] = [110, 210];
const OUT: [i32; 2] = [10, 210];
const LIST: [&str; 4] = [
    "Click File",
    "Type your text in the intended field",
    "Right-click Settings",
    "Review the current window",
];

thread_local! {
    static LOOKS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static SEES: Cell<bool> = const { Cell::new(true) };
    static MOVES: Cell<bool> = const { Cell::new(false) };
}

// `stands` must be Send, so its switch belongs to the one spot it is for.
fn eyes(app: &str, name: &str) -> Result<Option<Spot>, &'static str> {
    LOOKS.with_borrow_mut(|looks| looks.push(format!("{app}: {name}")));
    if MOVES.get() {
        input_monitor::act(IN, None);
    }
    Ok(SEES.get().then(|| Spot {
        rect: RECT,
        seen: Instant::now(),
        stands: Box::new(|| STANDS.get()),
    }))
}

thread_local! {
    static STANDS: Cell<bool> = const { Cell::new(true) };
}

fn looks() -> Vec<String> {
    LOOKS.take()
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

fn engine(events: &Events) -> Engine<impl Fn(String) + '_> {
    let mut e = Engine::new(config(), |line| {
        events.borrow_mut().push(serde_json::from_str(&line).unwrap())
    });
    e.local_bar = Some(Arc::new(|_| false));
    e.eyes = Some(eyes);
    SEES.set(true);
    MOVES.set(false);
    STANDS.set(true);
    looks();
    e
}

/// A guide whose list the model just gave, after one approved read of Notes.
fn listed(e: &mut Engine<impl Fn(String)>, events: &Events, steps: &[&str]) -> Vec<Value> {
    e.accept(
        json!({"dir":"command","type":"start","task":"t","text":"check","mode":"guide"}),
        &token(),
    );
    let mut task = e.task.take().unwrap();
    task.waiting = None;
    task.route = Route::Model(Box::new(Planner::new(&config(), "check").unwrap()));
    task.observation = Some(("Notes".to_owned(), Instant::now()));
    task.steps = 1;
    events.take();
    let steps = steps.iter().map(|step| step.to_string()).collect();
    if e.planned(&mut task, Ok(Turn::GuidePlan(steps)), &token()) {
        e.task = Some(task);
    }
    events.take()
}

fn answer(id: &Value, allow: bool) -> Value {
    json!({"dir":"command","type":"answer","task":"t","id":id,"allow":allow})
}

fn control(kind: &str) -> Value {
    json!({"dir":"command","type":kind,"task":"t"})
}

/// The list and its question, answered with yes.
fn walking(e: &mut Engine<impl Fn(String)>, events: &Events, steps: &[&str]) {
    let question = listed(e, events, steps).pop().unwrap();
    e.accept(answer(&question["id"], true), &token());
    assert!(e.walking());
    let marks = events.take();
    let order: Vec<_> = marks.iter().map(|mark| mark["n"].as_u64().unwrap()).collect();
    assert_eq!(order, (1..=steps.len() as u64).rev().collect::<Vec<_>>());
    assert!(marks
        .iter()
        .all(|m| m["shape"] == "none" && m["next"] == format!("guide-{}", m["n"])));
    assert!(looks().is_empty(), "the app gets its focus back first");
}

/// The first circle is on the screen.
fn circled(e: &mut Engine<impl Fn(String)>, events: &Events) -> Instant {
    walking(e, events, &LIST);
    let now = Instant::now() + QUIET;
    e.advance_walk(now);
    assert_eq!(looks(), ["Notes: File"]);
    assert_eq!(
        events.take(),
        [
            json!({"dir":"event","type":"guide","task":"t","n":1,"total":4,"title":"Click File","label":"Click File",
            "shape":"box","x":100,"y":200,"w":60,"h":40,"next":"guide-1"})
        ]
    );
    now
}

fn hidden(events: &Events) {
    let trace = events.take();
    assert_eq!(trace.len(), 1, "{trace:?}");
    assert_eq!((&trace[0]["type"], &trace[0]["n"]), (&json!("guide"), &json!(1)));
    assert_eq!((&trace[0]["shape"], &trace[0]["w"]), (&json!("none"), &json!(0)));
    assert!(trace[0].get("acted").is_none());
}

#[test]
fn a_circle_needs_its_own_yes_and_a_no_leaves_the_list() {
    for allow in [false, true] {
        let events = Events::default();
        let mut e = engine(&events);
        let trace = listed(&mut e, &events, &LIST);
        let marks: Vec<_> = trace.iter().filter(|event| event["type"] == "guide").collect();
        assert_eq!(marks.len(), 4);
        assert!(marks
            .iter()
            .all(|m| m["total"] == 4 && m["shape"] == "none" && m.get("next").is_none()));
        let ask = trace.last().unwrap();
        assert_eq!((trace.len(), &ask["type"]), (5, &json!("confirm")));
        // Longer than the pill shows, so it is read in the panel first.
        assert!(ask["id"].as_str().unwrap().starts_with("native-visual-"));
        let words = ask["question"].as_str().unwrap();
        for part in [
            "\"Notes\"",
            "5 minutes",
            "while it is in front",
            "not kept",
            "not sent",
            "No input",
        ] {
            assert!(words.contains(part), "{part}");
        }
        e.advance_walk(Instant::now() + AGAIN);
        assert!(looks().is_empty(), "nothing looks before the yes");
        e.accept(answer(&ask["id"], allow), &token());
        assert_eq!(e.walking(), allow);
        if !allow {
            let trace = events.take();
            // The bar shows the list again, then hears that nothing follows.
            assert_eq!((&trace[0]["type"], &trace[0]["n"]), (&json!("guide"), &json!(1)));
            assert_eq!((&trace[1]["type"], &trace[1]["summary"]), (&json!("done"), &json!(END)));
            assert!(e.task.is_none() && looks().is_empty());
        }
    }
}

#[test]
fn the_list_goes_on_as_the_person_clicks_and_ends_when_no_circle_can_help() {
    let events = Events::default();
    let mut e = engine(&events);
    let now = circled(&mut e, &events);
    // Moving to the circle changes nothing. The click in it does.
    input_monitor::act(IN, None);
    e.advance_walk(now);
    assert!(events.take().is_empty());
    input_monitor::act(IN, Some(false));
    e.advance_walk(now);
    let trace = events.take();
    assert_eq!(trace.len(), 1);
    assert_eq!((&trace[0]["n"], &trace[0]["acted"]), (&json!(1), &json!(true)));
    // Typing has no place on the screen, so only the person can say it is done.
    let later = now + LATER * 3;
    for _ in 0..3 {
        e.advance_walk(later);
    }
    assert!(looks().is_empty() && events.take().is_empty());
    e.accept(answer(&json!("guide-2"), true), &token());
    e.advance_walk(Instant::now() + QUIET * 2);
    assert_eq!(looks(), ["Notes: Settings"]);
    assert_eq!(events.take()[0]["n"], 3);
    let now = Instant::now();
    input_monitor::act(IN, Some(true));
    e.advance_walk(now);
    let trace = events.take();
    let kinds: Vec<_> = trace.iter().map(|event| (&event["type"], &event["n"])).collect();
    assert_eq!(
        kinds,
        [
            (&json!("guide"), &json!(3)),
            (&json!("guide"), &json!(4)),
            (&json!("done"), &Value::Null)
        ]
    );
    assert_eq!((&trace[0]["acted"], &trace[2]["steps"]), (&json!(true), &json!(1)));
    assert!(e.task.is_none() && e.walk_timeout().is_none());
}

#[test]
fn a_place_that_may_be_old_is_dropped_and_found_again() {
    for name in [
        "nothing",
        "a click elsewhere",
        "the other button",
        "a key or the wheel",
        "another window or place",
        "time",
        "someone speaks",
    ] {
        let events = Events::default();
        let mut e = engine(&events);
        input_monitor::act([110, 211], None);
        let mut now = circled(&mut e, &events);
        match name {
            "a click elsewhere" => input_monitor::act(OUT, Some(false)),
            "the other button" => input_monitor::act(IN, Some(true)),
            "a key or the wheel" => input_monitor::act([110, 211], None),
            "another window or place" => STANDS.set(false),
            "time" => now += FRESH,
            "someone speaks" => {
                e.controls.hold(Holder::VoiceSoft);
            }
            _ => {}
        }
        e.advance_walk(now);
        if name == "nothing" {
            assert!(events.take().is_empty() && looks().is_empty());
            continue;
        }
        hidden(&events);
        assert!(looks().is_empty(), "{name}: the screen gets a moment");
        STANDS.set(true);
        e.controls.resume();
        e.advance_walk(now + QUIET);
        assert_eq!(looks(), ["Notes: File"], "{name}");
        assert_eq!(events.take()[0]["shape"], "box", "{name}");
    }
}

#[test]
fn a_look_shows_nothing_if_the_screen_may_have_changed_since() {
    let events = Events::default();
    let mut e = engine(&events);
    walking(&mut e, &events, &LIST);
    let mut now = Instant::now() + QUIET;
    MOVES.set(true);
    e.advance_walk(now);
    assert_eq!(looks().len(), 1);
    MOVES.set(false);
    STANDS.set(false);
    for _ in 0..2 {
        now += LATER * 2;
        // The press during the look was seen as work first.
        e.advance_walk(now);
    }
    now += LATER;
    e.advance_walk(now);
    assert!(!looks().is_empty());
    STANDS.set(true);
    SEES.set(false);
    now += LATER * 2;
    e.advance_walk(now);
    assert_eq!(looks().len(), 1);
    assert!(events.take().is_empty(), "no circle without a sure place");
    // It does not look again at once.
    e.advance_walk(Instant::now());
    assert!(looks().is_empty());
}

#[test]
fn a_control_in_the_mailbox_stops_the_looking_and_going_on_asks_again() {
    let events = Events::default();
    let mut e = engine(&events);
    circled(&mut e, &events);
    // Stop or Pause is on its way. Nothing looks or draws before it is read.
    let owner = e.task.as_mut().unwrap().live().unwrap().owner.clone();
    owner.store(true, Ordering::Release);
    input_monitor::act(IN, Some(false));
    e.advance_walk(Instant::now() + LATER);
    assert!(events.take().is_empty() && e.walk_timeout().is_none());
    e.accept(control("pause"), &token());
    let trace = events.take();
    assert_eq!(
        (&trace[0]["type"], &trace[0]["shape"]),
        (&json!("guide"), &json!("none"))
    );
    assert_eq!((trace.len(), &trace[1]["type"]), (2, &json!("paused")));
    assert!(!e.walking());
    e.advance_walk(Instant::now() + LATER);
    e.accept(control("resume"), &token());
    let trace = events.take();
    assert_eq!((trace.len(), &trace[0]["type"]), (2, &json!("resumed")));
    let first = trace[1]["id"].clone();
    assert!(trace[1]["question"].as_str().unwrap().starts_with("Follow along"));
    // A pause also takes the open question back, and its yes means nothing.
    e.accept(control("pause"), &token());
    e.accept(answer(&first, true), &token());
    assert!(!e.walking());
    e.accept(control("resume"), &token());
    e.accept(answer(&first, true), &token());
    assert!(!e.walking());
    let next = events.take().pop().unwrap()["id"].clone();
    e.accept(answer(&next, true), &token());
    assert!(e.walking());
    assert!(looks().is_empty());
    e.accept(control("stop"), &token());
    assert_eq!(events.take().last().unwrap()["type"], "stopped");
    assert!(e.task.is_none());
}

#[test]
fn private_mode_and_a_change_end_the_looking_and_a_mode_does_not() {
    for (command, last) in [
        (json!({"dir":"command","type":"private_mode","on":true}), "failed"),
        (
            json!({"dir":"command","type":"input_settings","pause_on_input":true,"confirm_risky":true,"confirm_all":true}),
            "paused",
        ),
        (
            json!({"dir":"command","type":"follow_up","task":"t","text":"Another way","steer":true,"ui":["confirm_picture"]}),
            "confirm",
        ),
    ] {
        let events = Events::default();
        let mut e = engine(&events);
        circled(&mut e, &events);
        e.accept(json!({"dir":"command","type":"set_mode","mode":"act"}), &token());
        assert!(e.walking() && events.take().is_empty());
        e.accept(command, &token());
        let trace = events.take();
        assert_eq!(trace.last().unwrap()["type"], last);
        assert!(!e.walking());
        if last == "confirm" {
            // The new words go to the model only after its own question.
            assert!(e.task.as_ref().unwrap().walk.is_none());
            assert!(trace.last().unwrap()["question"]
                .as_str()
                .unwrap()
                .contains("Another way"));
        }
        e.advance_walk(Instant::now() + LATER);
        assert!(looks().is_empty());
    }
}

#[test]
fn an_answer_for_a_step_is_no_permission_and_an_old_one_changes_nothing() {
    let events = Events::default();
    let mut e = engine(&events);
    listed(&mut e, &events, &LIST);
    e.accept(answer(&json!("guide-1"), true), &token());
    assert!(!e.walking() && events.take().is_empty(), "the question is still open");
    let events = Events::default();
    let mut e = engine(&events);
    circled(&mut e, &events);
    for (id, allow) in [
        ("guide-0", true),
        ("guide-5", true),
        ("guide-", true),
        ("guide--1", true),
        ("guide-1", false),
        ("guide-99999999999999999999999", true),
    ] {
        e.accept(answer(&json!(id), allow), &token());
        assert_eq!(e.task.as_ref().unwrap().walk.as_ref().unwrap().at, 0, "{id}");
    }
    e.accept(answer(&json!("guide-2"), true), &token());
    e.accept(answer(&json!("guide-1"), true), &token());
    assert_eq!(e.task.as_ref().unwrap().walk.as_ref().unwrap().at, 2);
    assert!(events.take().is_empty());
    e.accept(answer(&json!("guide-4"), true), &token());
    assert_eq!(events.take().last().unwrap()["type"], "done");
}

#[test]
fn following_and_its_question_end_by_themselves() {
    let events = Events::default();
    let mut e = engine(&events);
    circled(&mut e, &events);
    e.advance_walk(Instant::now() + LIMIT);
    let trace = events.take();
    assert_eq!(
        (&trace[0]["shape"], &trace[1]["type"]),
        (&json!("none"), &json!("done"))
    );
    assert!(e.task.is_none() && looks().is_empty());

    listed(&mut e, &events, &LIST);
    e.expire_approval(Instant::now() + expiry::LIFETIME);
    let trace = events.take();
    assert_eq!(
        (&trace[0]["type"], &trace[1]["type"]),
        (&json!("guide"), &json!("done"))
    );
    assert!(e.task.is_none());
}

#[test]
fn only_the_bars_own_guide_with_a_control_to_find_offers_it() {
    let plain = ["Click the intended control", "Scroll down", "Click Allow"];
    for (name, steps, change) in [
        ("no control", &plain[..], None),
        ("no approved read", &LIST[..], Some("eyes")),
        ("another program", &LIST[..], Some("bar")),
    ] {
        let events = Events::default();
        let mut e = engine(&events);
        if change == Some("eyes") {
            e.eyes = None;
        }
        e.accept(
            json!({"dir":"command","type":"start","task":"t","text":"check","mode":"guide"}),
            &token(),
        );
        let mut task = e.task.take().unwrap();
        task.observation = Some(("Notes".to_owned(), Instant::now()));
        if change == Some("bar") {
            e.local_bar = None;
        }
        let steps: Vec<_> = steps.iter().map(|step| step.to_string()).collect();
        assert!(e.walk(&task, &steps).is_none(), "{name}");
    }
}

#[test]
fn the_persons_input_does_not_pause_a_guide_that_follows_along() {
    let events = Events::default();
    let mut e = engine(&events);
    let mut monitor = Monitor::new(&config());
    walking(&mut e, &events, &LIST);
    for _ in 0..3 {
        input_monitor::act(OUT, None);
        let wait = monitor.timeout(&e).unwrap();
        assert!(wait >= SHOWN && wait <= LATER, "{wait:?}");
        monitor.poll(&mut e);
        assert!(e.walking() && !input_monitor::armed());
    }
    assert!(events.take().iter().all(|event| event["type"] != "paused"));
    // The next task is watched like any other.
    let stop = super::super::super::Message {
        command: control("stop"),
        cancelled: token(),
    };
    monitor.accept(&mut e, stop);
    assert!(!e.walking() && monitor.timeout(&e).is_none());
}
