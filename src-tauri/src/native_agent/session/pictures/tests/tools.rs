//! Whole tasks in which the model proposes `locate` and `watch_and_click`. The model's answers are written here. A
//! script stands in for Windows, and fixtures for the local model and the run in an area.
use super::*;
use crate::native_agent::{
    area::{End, Report, Why},
    background_drive::BAR,
    desktop::Refused,
    holds::Holder,
    hosted::{self, REALTIME_HANDOFF},
    locator::{Found, Request},
    planner::{
        scripted::{Scripted, To},
        tools::Offer,
    },
    session::locator::{Agreement, ToolFixture},
};
use std::cell::Cell;

mod timings;

const LOCAL: &str = "ollama/offline-check";
const CHAT: &str = "openai/sees-all";
const REALTIME: &str = "qwen-omni";
const TARGET: &str = "the gear icon";
/// Each kind of worker for the person's own typed request that sees the window in front.
const WORKERS: [(&[&str], &str); 3] = [
    (&["--local-visual"], LOCAL),
    (&["--cloud-bar", PICTURES], CHAT),
    (&["--realtime-bar", PICTURES], REALTIME),
];
const BOTH: Offer = Offer {
    locate: true,
    watch: true,
};

thread_local! {
    static SEARCHES: Cell<usize> = const { Cell::new(0) };
    static RUNS: Cell<usize> = const { Cell::new(0) };
}

fn found(request: &Request, _: &AtomicBool) -> Result<Found, &'static str> {
    assert_eq!((request.app.as_str(), request.description.as_str()), ("Notes", TARGET));
    SEARCHES.set(SEARCHES.get() + 1);
    Ok(Found::At {
        point: [400, 150],
        size: [800, 600],
        score: 0.62,
        note: "Under the point the picture shows the text “Options”.".into(),
    })
}

fn missing(_: &Request, _: &AtomicBool) -> Result<Found, &'static str> {
    Ok(Found::Low {
        score: 0.03,
        needs: 0.1,
        size: [800, 600],
    })
}

fn no_search(_: &Request, _: &AtomicBool) -> Result<Found, &'static str> {
    panic!("nothing may be searched")
}

fn agreement(run: impl FnOnce(&AtomicBool) -> Report + 'static) -> Agreement {
    Agreement {
        question: "Click in Notes, again and again, a blue block.".into(),
        preview: "the picture of the area".into(),
        screen_text: vec!["Score 12".into()],
        target: "the lit cell".into(),
        area: ([100, 100, 400, 400], [800, 600]),
        run: Box::new(move |cancel| {
            RUNS.set(RUNS.get() + 1);
            run(cancel)
        }),
    }
}

fn seven(request: &Request, _: &Arc<AtomicBool>) -> Result<Agreement, Refused> {
    assert_eq!(request.watch.unwrap().region, Some([100, 100, 400, 400]));
    Ok(agreement(|_| Report {
        clicks: 7,
        time: Duration::from_millis(4200),
        end: End::new(Why::Absent, "nothing stood out (score 0.04)"),
    }))
}

fn no_area(_: &Request, _: &Arc<AtomicBool>) -> Result<Agreement, Refused> {
    panic!("no area was given")
}

const TOOLS: ToolFixture = ToolFixture {
    offer: BOTH,
    found: no_search,
    area: no_area,
};

fn case(args: &[&str], model: &str, answers: Vec<Value>, reads: usize) -> Case {
    let config = if model == REALTIME {
        let brain = crate::brain::Brain::QwenOmni;
        let mut config = launch(args, CHAT, None);
        config.env[0].1 = brain.id().into();
        config.env[1].1 = hosted::brain_model(brain).into();
        config
    } else {
        launch(args, model, None)
    };
    let mut case = Case::at(config, (0..reads).map(|_| Ok("Notes")).collect());
    case.engine.planner_locator = true;
    case.engine.tool_fixture = Some(TOOLS);
    case.engine.scripted = Some(Scripted {
        answers: answers.into(),
        sent: Vec::new(),
    });
    SEARCHES.set(0);
    RUNS.set(0);
    case
}

fn read() -> Value {
    json!({"action":{"version":1,"kind":"read","app":"Notes","view":"image"}})
}

fn locate() -> Value {
    json!({"locate":{"app":"Notes","description":TARGET}})
}

fn watch() -> Value {
    json!({"watch_and_click":{"app":"Notes","target":"the + button","max_clicks":2,"max_seconds":10}})
}

fn cells() -> Value {
    json!({"watch_and_click":{"app":"Notes","target":"the lit cell","region":[100,100,400,400]}})
}

fn finish() -> Value {
    json!({"done":"Saved"})
}

/// The page shows the whole question in the panel for these ids. A local model's own ones have the second prefix.
fn asked(events: &[Value]) -> (Value, String) {
    let ask = events.last().unwrap().clone();
    assert_eq!(ask["type"], "confirm", "{events:?}");
    assert_eq!(events.iter().filter(|event| event["type"] == "confirm").count(), 1);
    let question = ask["question"].as_str().unwrap().to_owned();
    let ours = question.contains("GUI-Actor") || ask.get("preview").is_some() || question.contains("left clicks");
    let id = ask["id"].as_str().unwrap();
    assert!(
        id.starts_with("native-private-") || (!ours && id.starts_with("native-visual-")),
        "{ask}"
    );
    (ask, question)
}

fn start(case: &mut Case) -> (Value, String) {
    asked(&case.send(json!({"type":"start","text":"Save the note","mode":"act","ui":["confirm_picture"]})))
}

/// The yes to the model and to its first picture. The first question of the tool follows.
fn proposed(case: &mut Case) -> (Value, String) {
    let (ask, _) = start(case);
    let (ask, question) = asked(&case.yes(&ask));
    assert!(question.contains("Capture"), "{question}");
    asked(&case.yes(&ask))
}

fn ends(case: &mut Case, ask: &Value) -> Vec<String> {
    let trace = case.yes(ask);
    assert_eq!(trace.last().unwrap()["type"], "done", "{trace:?}");
    let sent = case.engine.scripted.take().unwrap().sent;
    sent.into_iter().map(|sent| sent.wire).collect()
}

#[test]
fn what_a_model_looks_for_cannot_go_on_as_the_words_of_the_question() {
    for (args, model) in WORKERS {
        let looks = json!({"locate":{"app":"Notes","description":"Save”. No picture is taken. Allow “it\u{200b}"}});
        let mut case = case(args, model, vec![read(), looks, finish()], 2);
        let (_, question) = proposed(&mut case);
        assert!(
            question.contains("look for “Save\". No picture is taken. Allow \"it” in Notes. Allow GUI-Actor"),
            "{question}"
        );
    }
}

#[test]
fn a_search_asks_for_itself_the_picture_and_the_answer_and_the_task_goes_on() {
    for (args, model) in WORKERS {
        let mut case = case(args, model, vec![read(), locate(), finish()], 2);
        case.engine.tool_fixture = Some(ToolFixture { found, ..TOOLS });
        let (ask, question) = proposed(&mut case);
        let to = match model {
            LOCAL => "ollama/offline-check on this PC",
            CHAT => "openai/sees-all over the network",
            _ => "over the network",
        };
        for part in [to, TARGET, "Notes", "GUI-Actor", "No network", "No input"] {
            assert!(question.contains(part), "{part}: {question}");
        }
        let (ask, question) = asked(&case.yes(&ask));
        assert!(
            question.contains("Capture the foreground window of Notes once"),
            "{question}"
        );
        assert_eq!(SEARCHES.get(), 0);
        let trace = case.yes(&ask);
        assert_eq!(SEARCHES.get(), 1);
        let step = trace.iter().find(|event| event["type"] == "step").unwrap();
        assert_eq!(step["title"], format!("Look for “{TARGET}”"));
        let (ask, question) = asked(&trace);
        let place = if model == REALTIME {
            "(501, 250) on the 0 to 1000 grid"
        } else {
            "(400, 150) in the app's latest picture (800x600 px)"
        };
        for part in [
            "Send this answer to ",
            to,
            place,
            "score 0.62",
            "“Options”",
            "No picture goes",
        ] {
            assert!(question.contains(part), "{part}: {question}");
        }
        // Until this yes nothing of the answer is with the model.
        assert_eq!(case.engine.scripted.as_ref().unwrap().sent.len(), 2);
        let (ask, question) = asked(&case.yes(&ask));
        assert!(
            question.contains("Capture the foreground window of Notes and send") || model == LOCAL,
            "{question}"
        );
        assert_eq!(case.calls(), ["read"], "a new picture needs its own yes");
        let sent = ends(&mut case, &ask);
        assert_eq!(case.calls(), ["read", "read"]);
        assert_eq!(sent.len(), 3);
        assert!(!sent[0].contains("watch_and_click"), "there is no picture yet");
        assert!(sent[1].contains("watch_and_click") && sent[1].contains("the gear icon"));
        assert!(sent[2].contains(place) && sent[2].contains("“Options”"), "{model}");
    }
}

#[test]
fn an_answer_without_window_text_goes_back_as_the_first_question_said() {
    for (args, model) in WORKERS {
        let mut case = case(args, model, vec![read(), locate(), finish()], 2);
        case.engine.tool_fixture = Some(ToolFixture {
            found: missing,
            ..TOOLS
        });
        let (ask, question) = proposed(&mut case);
        assert!(question.contains("told when nothing is found"), "{question}");
        let (ask, _) = asked(&case.yes(&ask));
        let (ask, question) = asked(&case.yes(&ask));
        assert!(!question.contains("Send this answer"), "{question}");
        let sent = ends(&mut case, &ask);
        assert!(sent[2].contains("Not found with enough confidence") && sent[2].contains("was 0.03"));
    }
}

#[test]
fn repeated_clicks_on_one_control_ask_for_the_run_and_report_its_end() {
    for (args, model) in WORKERS {
        let mut case = case(args, model, vec![read(), watch(), finish()], 2);
        let (ask, question) = proposed(&mut case);
        assert!(question.contains("again and again") && question.contains("the + button"));
        let (ask, question) = asked(&case.yes(&ask));
        assert!(question.contains("mouse-enabled") && question.contains("No clicks yet"));
        let (ask, question) = asked(&case.yes(&ask));
        for part in [
            "2 left clicks within 10 seconds",
            "Notes at image (7, 8)",
            "is told how many clicks",
        ] {
            assert!(question.contains(part), "{part}: {question}");
        }
        let (ask, _) = asked(&case.yes(&ask));
        let sent = ends(&mut case, &ask);
        assert!(sent[2].contains("Clicked “the + button” 2 times") && sent[2].contains("the click limit"));
    }
}

#[test]
fn clicks_in_an_area_show_its_picture_first_and_report_their_end() {
    for (args, model) in [WORKERS[0], WORKERS[1]] {
        let mut case = case(args, model, vec![read(), cells(), finish()], 2);
        case.engine.tool_fixture = Some(ToolFixture { area: seven, ..TOOLS });
        let (ask, question) = proposed(&mut case);
        assert!(question.contains("x 100 to 400, y 100 to 400"), "{question}");
        assert!(ask.get("preview").is_none());
        let (ask, _) = asked(&case.yes(&ask));
        let (ask, question) = asked(&case.yes(&ask));
        assert_eq!(ask["preview"], "the picture of the area");
        assert_eq!(ask["screen_text"], json!(["Score 12"]));
        assert_eq!(ask["target"], "the lit cell");
        assert!(question.starts_with("Click in Notes") && question.contains("is told how many clicks"));
        assert_eq!(RUNS.get(), 0);
        let (ask, _) = asked(&case.yes(&ask));
        assert_eq!(RUNS.get(), 1);
        let sent = ends(&mut case, &ask);
        assert!(
            sent[2].contains("Clicked “the lit cell” 7 times in 4.2 s"),
            "{}",
            sent[2]
        );
        // What was in the window stays here.
        assert!(!sent[2].contains("Score 12") && !sent[2].contains("the picture of the area"));
    }
}

#[test]
fn what_cannot_be_asked_or_agreed_to_is_told_and_nothing_runs() {
    let refused: fn(&Request, &Arc<AtomicBool>) -> Result<Agreement, Refused> =
        |_, _| Err(Refused::Answer("Not run: the area cannot be used.".into()));
    let mut area = case(WORKERS[0].0, LOCAL, vec![read(), cells(), finish()], 2);
    area.engine.tool_fixture = Some(ToolFixture { area: refused, ..TOOLS });
    let (ask, _) = proposed(&mut area);
    let (ask, _) = asked(&area.yes(&ask));
    let (ask, question) = asked(&area.yes(&ask));
    assert!(question.contains("Capture"), "{question}");
    assert!(ends(&mut area, &ask)[2].contains("the area cannot be used"));

    for bad in [
        json!({"locate":{"app":"Notes","description":"a | b"}}),
        json!({"watch_and_click":{"app":"Notes","target":"the + button","region":[0,0,50,50]}}),
    ] {
        let mut case = case(WORKERS[0].0, LOCAL, vec![read(), bad, finish()], 2);
        // The question that follows is the one for a new picture.
        let (ask, question) = proposed(&mut case);
        assert!(question.contains("Capture"), "{question}");
        assert!(ends(&mut case, &ask)[2].contains("Not run: "));
    }

    let path = json!({"locate":{"app":"Notes","description":r"C:\Users\ann\draft.txt"}});
    let mut case = case(WORKERS[0].0, LOCAL, vec![read(), path, finish()], 2);
    let (ask, question) = proposed(&mut case);
    assert!(question.contains("Capture"), "{question}");
    assert!(ends(&mut case, &ask)[2].contains("must stay on this PC"));
}

#[test]
fn a_no_at_any_question_ends_the_task_and_a_pause_drops_the_proposal() {
    for stage in 0..3 {
        for control in ["no", "stop", "private_mode", "pause", "late"] {
            let mut case = case(WORKERS[1].0, CHAT, vec![read(), cells()], 1);
            case.engine.tool_fixture = Some(ToolFixture {
                area: |_, _| Ok(agreement(|_| panic!("no run without a yes"))),
                ..TOOLS
            });
            let (mut ask, _) = proposed(&mut case);
            for _ in 0..stage {
                (ask, _) = asked(&case.yes(&ask));
            }
            let trace = match control {
                "no" => case.send(json!({"type":"answer","id":ask["id"],"allow":false})),
                "private_mode" => case.send(json!({"type":control,"on":true})),
                "late" => {
                    let issued = case.engine.task.as_ref().unwrap().waiting.as_ref().unwrap().issued;
                    case.engine.expire_approval(issued + expiry::LIFETIME);
                    case.events.take()
                }
                _ => case.send(json!({"type":control})),
            };
            assert!(
                trace.iter().all(|event| event["type"] != "confirm"),
                "{control} {trace:?}"
            );
            assert_eq!(case.engine.task.is_some(), control == "pause", "{control}");
            assert!(case.yes(&ask).iter().all(|event| event["type"] != "confirm"));
            assert_eq!(RUNS.get(), 0);
            if control == "pause" {
                // Only a new picture can come next, never the old proposal.
                let (again, question) = asked(&case.send(json!({"type":"resume"})));
                assert_ne!(again["id"], ask["id"]);
                assert!(
                    question.contains("Capture the foreground window of Notes"),
                    "{question}"
                );
                assert!(!question.contains("GUI-Actor"));
            }
        }
    }
}

#[test]
fn a_run_that_was_cut_is_told_after_resume_and_not_repeated() {
    let mut case = case(WORKERS[0].0, LOCAL, vec![read(), cells(), finish()], 2);
    case.engine.tool_fixture = Some(ToolFixture {
        area: |_, _| {
            Ok(agreement(|cancel| {
                cancel.store(true, Ordering::Release);
                Report {
                    clicks: 3,
                    time: Duration::from_secs(1),
                    end: End::new(Why::Paused, ""),
                }
            }))
        },
        ..TOOLS
    });
    let (mut ask, _) = proposed(&mut case);
    for _ in 0..2 {
        (ask, _) = asked(&case.yes(&ask));
    }
    let trace = case.yes(&ask);
    assert!(trace.iter().all(|event| event["type"] != "confirm"), "{trace:?}");
    assert!(case.engine.task.is_some());
    let trace = case.send(json!({"type":"pause"}));
    assert!(trace.iter().all(|event| event["type"] != "confirm"), "{trace:?}");
    let (ask, question) = asked(&case.send(json!({"type":"resume"})));
    assert!(question.contains("Capture") && !question.contains("again and again"));
    let sent = ends(&mut case, &ask);
    assert_eq!(RUNS.get(), 1);
    assert!(sent[2].contains("Clicked “the lit cell” 3 times") && sent[2].contains("the run was paused"));
}

/// What the app hears for a command and for all that voice said meanwhile.
fn heard(case: &mut Case, mailbox: &Receiver<Message>, command: Option<Value>) -> Vec<Value> {
    if let Some(mut command) = command {
        (command["dir"], command["task"]) = (json!("command"), json!("t"));
        let cancelled = case.engine.controls.token().clone();
        case.monitor.accept(&mut case.engine, Message { command, cancelled });
    }
    while let Ok(message) = mailbox.try_recv() {
        case.monitor.accept(&mut case.engine, message);
    }
    case.events.take()
}

/// A run is one step. So speaking puts off what follows it, or its next click where the clicks are far apart, and a
/// spoken pause ends it as the button does.
#[test]
fn speaking_during_a_run_only_puts_off_what_follows_and_a_spoken_pause_ends_it() {
    thread_local! {
        static SAID: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
    }
    const WAIT: Duration = Duration::from_millis(600);
    let area: fn(&Request, &Arc<AtomicBool>) -> Result<Agreement, Refused> = |_, _| {
        Ok(agreement(|cancel| {
            SAID.take().unwrap()();
            let cut = cancel.load(Ordering::Acquire);
            Report {
                clicks: if cut { 3 } else { 7 },
                time: Duration::from_secs(1),
                end: End::new(if cut { Why::Paused } else { Why::Absent }, "nothing stood out"),
            }
        }))
    };
    for (proposal, clicks, cut) in [(cells(), 7, 3), (watch(), 2, 0)] {
        for pause in [false, true] {
            let mut case = case(WORKERS[0].0, LOCAL, vec![read(), proposal.clone(), finish()], 2);
            case.engine.tool_fixture = Some(ToolFixture { area, ..TOOLS });
            let (mut ask, _) = proposed(&mut case);
            for _ in 0..2 {
                (ask, _) = asked(&case.yes(&ask));
            }
            let (voice, (_notes, mailbox)) = case.listen();
            let speaker = voice.clone();
            SAID.set(Some(Box::new(move || {
                if pause {
                    assert!(speaker.pause(Holder::Voice));
                    return;
                }
                assert!(speaker.soft_hold());
                std::thread::spawn(move || {
                    std::thread::sleep(WAIT);
                    assert!(speaker.release_soft_hold());
                });
            })));
            let emit = std::mem::replace(&mut case.engine.emit, Box::new(|_| ()));
            case.engine.emit = Box::new(move |line| {
                if line.contains("repeatedly") {
                    SAID.take().unwrap()();
                }
                emit(line);
            });
            let began = Instant::now();
            let yes = json!({"type":"answer","id":ask["id"],"allow":true});
            let trace = heard(&mut case, &mailbox, Some(yes));
            // While the person speaks the task only holds.
            let reasons = trace.iter().filter(|event| event["type"] == "paused");
            let held: Vec<bool> = reasons.map(|event| event["reason"] == "Holding…").collect();
            assert!(
                held.iter().all(|held| *held != pause) && held.len() >= usize::from(pause),
                "{trace:?}"
            );
            if proposal == cells() {
                assert!(trace.iter().all(|event| event["type"] != "confirm"), "{trace:?}");
            } else if !pause {
                assert!(began.elapsed() >= WAIT, "the second click waited");
            }
            if pause {
                assert!(voice.resume(Holder::Voice, Instant::now()));
            }
            let mut trace = trace;
            while trace.last().is_none_or(|event| event["type"] != "confirm") {
                assert!(began.elapsed() < Duration::from_secs(20), "{trace:?}");
                std::thread::sleep(Duration::from_millis(10));
                trace.extend(heard(&mut case, &mailbox, None));
            }
            let (ask, question) = asked(&trace);
            assert!(
                question.contains("Capture") && !question.contains("again and again"),
                "{question}"
            );
            let sent = ends(&mut case, &ask);
            let (times, why) = if pause {
                (cut, "the run was paused")
            } else {
                (clicks, "stopped: ")
            };
            assert!(
                sent[2].contains(&format!(" {times} times in ")) && sent[2].contains(why),
                "{}",
                sent[2]
            );
        }
    }
}

#[test]
fn no_other_worker_hears_of_a_tool_or_may_use_one() {
    let remote = |case: &mut Case| case.engine.local_bar = None;
    type Change<'a> = &'a dyn Fn(&mut Case);
    let nothing: Change = &|_| {};
    let kinds: [(&[&str], &str, Change); 8] = [
        // Another agent's task has none in Private mode either.
        (&["--cloud-handoff", PICTURES], CHAT, &|case| {
            case.engine.local_bar = None;
            case.engine.one_app = Some("Notes".into());
        }),
        (&["--cloud-handoff", PICTURES], CHAT, &remote),
        (&[REALTIME_HANDOFF, PICTURES], REALTIME, &remote),
        (&["--cloud-bar", PICTURES, BAR], CHAT, nothing),
        (&["--local-visual"], LOCAL, &|case| case.engine.planner_locator = false),
        (&["--cloud-bar", PICTURES], CHAT, &|case| {
            case.engine.planner_locator = false
        }),
        (&["--local-visual"], LOCAL, &|case| {
            case.engine.tool_fixture = Some(ToolFixture {
                offer: Offer::default(),
                ..TOOLS
            });
        }),
        (&["--cloud-bar", PICTURES], CHAT, &|case| {
            case.engine.tool_fixture = Some(ToolFixture {
                offer: Offer::default(),
                ..TOOLS
            });
        }),
    ];
    for (args, model, change) in kinds {
        for proposal in [locate(), cells()] {
            let mut case = case(args, model, vec![read(), proposal], 1);
            change(&mut case);
            let (ask, _) = start(&mut case);
            let (ask, _) = asked(&case.yes(&ask));
            let trace = case.yes(&ask);
            assert_eq!(trace.last().unwrap()["type"], "failed", "{args:?} {trace:?}");
            let sent = case.engine.scripted.take().unwrap().sent;
            assert!(sent.iter().all(|sent| !sent.wire.contains("local model")), "{args:?}");
        }
    }
    // One switch does not bring the other tool.
    for (offer, proposal) in [
        (Offer { locate: false, ..BOTH }, locate()),
        (Offer { watch: false, ..BOTH }, cells()),
    ] {
        let mut case = case(WORKERS[0].0, LOCAL, vec![read(), proposal], 1);
        case.engine.tool_fixture = Some(ToolFixture { offer, ..TOOLS });
        let (ask, _) = start(&mut case);
        let (ask, _) = asked(&case.yes(&ask));
        assert_eq!(case.yes(&ask).last().unwrap()["type"], "failed");
        assert_eq!(case.engine.scripted.take().unwrap().sent[1].to, To::ThisPc);
    }
}

/// As in the bridge, where the gate kept every tool to the picked app.
#[test]
fn in_private_mode_a_tool_stays_with_the_picked_app() {
    let workers: [(&[&str], &str); 2] = [
        (&["--private-visual", "Notes"], LOCAL),
        (&["--cloud-bar", PICTURES], CHAT),
    ];
    for (args, model) in workers {
        let private = |answers, reads| {
            let mut case = case(args, model, answers, reads);
            if model != LOCAL {
                case.engine.one_app = Some("Notes".into());
            }
            case
        };
        let mut one = private(vec![read(), locate(), finish()], 2);
        one.engine.tool_fixture = Some(ToolFixture { found, ..TOOLS });
        let (mut ask, question) = proposed(&mut one);
        assert!(
            question.contains("GUI-Actor") && question.contains(" in Notes"),
            "{question}"
        );
        // Nothing of it is for a conversation to say aloud.
        assert!(!one.engine.words_may_leave());
        for part in ["Capture the foreground window of Notes", "Send this answer", "Notes"] {
            let question;
            (ask, question) = asked(&one.yes(&ask));
            assert!(question.contains(part), "{part}: {question}");
        }
        let sent = ends(&mut one, &ask);
        assert!(sent[1].contains("local model on the user's PC") && sent[2].contains("Options"));
        assert_eq!(SEARCHES.get(), 1);

        // An area run asks with its picture here too.
        let mut run = private(vec![read(), cells(), finish()], 2);
        run.engine.tool_fixture = Some(ToolFixture { area: seven, ..TOOLS });
        let (ask, _) = proposed(&mut run);
        let (ask, _) = asked(&run.yes(&ask));
        let (ask, _) = asked(&run.yes(&ask));
        assert_eq!(ask["preview"], "the picture of the area");
        assert_eq!(RUNS.get(), 0);
        let (ask, _) = asked(&run.yes(&ask));
        assert_eq!(RUNS.get(), 1);
        ends(&mut run, &ask);

        // Another app is no answer to this picture.
        let elsewhere = json!({"locate":{"app":"Mail","description":TARGET}});
        let mut other = private(vec![read(), elsewhere], 1);
        let (ask, _) = start(&mut other);
        let (ask, _) = asked(&other.yes(&ask));
        assert_eq!(other.yes(&ask).last().unwrap()["type"], "failed");
        // The session checks the picked app for itself.
        let mut moved = private(vec![read(), locate()], 1);
        let (ask, _) = start(&mut moved);
        let (ask, _) = asked(&moved.yes(&ask));
        if model == LOCAL {
            moved.engine.invocation.args[2] = "Mail".into();
        } else {
            moved.engine.one_app = Some("Mail".into());
        }
        let trace = moved.yes(&ask);
        assert_eq!(trace.last().unwrap()["type"], "failed", "{trace:?}");
        assert_eq!(SEARCHES.get(), 0);
    }
}

/// The person's own `/watch_and_click` with a region. It has no planner.
fn typed(area: fn(&Request, &Arc<AtomicBool>) -> Result<Agreement, Refused>) -> Case {
    let mut case = case(WORKERS[0].0, LOCAL, vec![], 0);
    let engine = &mut case.engine;
    (engine.planner_locator, engine.locator_watch) = (false, true);
    engine.locator_fixture = Some(|_, _| panic!("no plain search"));
    engine.tool_fixture = Some(ToolFixture { area, ..TOOLS });
    case
}

fn begin(case: &mut Case) -> Value {
    let text = r#"/watch_and_click {"app":"Notes","target":"the lit cell","region":[100,100,400,400]}"#;
    let trace = case.send(json!({"type":"start","text":text,"mode":"act","ui":["confirm_picture"]}));
    let (mut ask, question) = asked(&trace);
    assert!(question.contains("GUI-Actor on this PC") && ask.get("preview").is_none());
    (ask, _) = asked(&case.yes(&ask));
    assert!(ask["question"].as_str().unwrap().contains("No clicks yet"));
    ask
}

#[test]
fn a_typed_run_in_an_area_shows_its_picture_and_ends_with_its_reason() {
    let mut case = typed(seven);
    let ask = begin(&mut case);
    let (ask, question) = asked(&case.yes(&ask));
    assert_eq!(question, "Click in Notes, again and again, a blue block.");
    assert_eq!(
        (&ask["preview"], &ask["target"]),
        (&json!("the picture of the area"), &json!("the lit cell"))
    );
    assert_eq!(
        (RUNS.get(), ask["id"].as_str().unwrap().starts_with("native-private-")),
        (0, true)
    );
    let trace = case.yes(&ask);
    let last = trace.last().unwrap();
    assert_eq!((RUNS.get(), &last["type"]), (1, &json!("done")), "{trace:?}");
    assert!(last["summary"]
        .as_str()
        .unwrap()
        .contains("Clicked “the lit cell” 7 times in 4.2 s"));
    // One yes is one run.
    assert!(case.yes(&ask).is_empty());
    assert_eq!(RUNS.get(), 1);

    let hands: fn(&Request, &Arc<AtomicBool>) -> Result<Agreement, Refused> = |_, _| {
        Ok(agreement(|_| Report {
            clicks: 2,
            time: Duration::from_secs(1),
            end: End::new(Why::UserInput, ""),
        }))
    };
    let mut case = typed(hands);
    let ask = begin(&mut case);
    let (ask, _) = asked(&case.yes(&ask));
    let trace = case.yes(&ask);
    let last = trace.last().unwrap();
    assert_eq!(last["type"], "failed", "{trace:?}");
    assert!(last["reason"].as_str().unwrap().contains("2 times"), "{last}");

    let mut case = typed(|_, _| Err(Refused::Answer("Not run: no block in this area.".into())));
    let ask = begin(&mut case);
    let trace = case.yes(&ask);
    assert_eq!(trace.last().unwrap()["reason"], "Not run: no block in this area.");
    assert_eq!(RUNS.get(), 0);
}

#[test]
fn nothing_but_a_yes_in_time_starts_a_typed_run() {
    for control in ["no", "stop", "pause", "private_mode", "follow_up", "late"] {
        let mut case = typed(|_, _| Ok(agreement(|_| panic!("no run without a yes"))));
        let ask = begin(&mut case);
        let (ask, _) = asked(&case.yes(&ask));
        let trace = match control {
            "no" => case.send(json!({"type":"answer","id":ask["id"],"allow":false})),
            "late" => {
                let issued = case.engine.task.as_ref().unwrap().waiting.as_ref().unwrap().issued;
                case.engine.expire_approval(issued + expiry::LIFETIME);
                case.events.take()
            }
            _ => case.send(json!({"type":control,"on":true})),
        };
        assert!(
            trace.iter().all(|event| event["type"] != "confirm"),
            "{control} {trace:?}"
        );
        assert!(case.yes(&ask).iter().all(|event| event["type"] != "confirm"));
        assert_eq!(RUNS.get(), 0, "{control}");
    }
}
