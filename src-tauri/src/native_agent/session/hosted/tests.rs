//! No socket and no credential: the model's answer is handed to the engine.
use super::*;
use crate::model_ref::ModelRef;
use std::cell::RefCell;

type Events = RefCell<Vec<Value>>;

const FINAL: bool = cfg!(windows);

fn launch(marker: &str, mode: Mode, model: &str, address: Option<&str>) -> Invocation {
    let mut env: Vec<(String, String)> = ModelRef::parse(model).unwrap().env().into();
    env.extend(address.map(|base| ("VAYUN_API_BASE".to_owned(), base.to_owned())));
    let mut args = vec!["--native-agent".to_owned(), marker.to_owned()];
    args.extend(mode.flag().map(str::to_owned));
    Invocation {
        program: Default::default(),
        cwd: Default::default(),
        args,
        env,
    }
}

fn engine(config: Invocation, events: &Events) -> Engine<impl Fn(String) + '_> {
    let bar = !config.args.iter().any(|flag| flag == "--cloud-handoff");
    let mut e = Engine::new(config, move |s| {
        events.borrow_mut().push(serde_json::from_str(&s).unwrap());
    });
    e.scrubber = std::sync::LazyLock::new(Scrubber::fixture);
    e.key_available = move |_| true;
    if bar {
        e.key_available = |_| panic!("approval must precede credential lookup");
        e.local_bar = Some(Arc::new(|_| false));
    }
    e
}

fn start(mode: Mode) -> Value {
    json!({"dir":"command","type":"start","task":"t","text":"Export from Notes","mode":mode.name(),"ui":["confirm_picture"]})
}

fn token() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

/// Every supported origin and mode, with the worker's marker.
fn workers() -> Vec<(&'static str, Mode)> {
    let markers: &[&str] = if FINAL {
        &["--cloud-bar", "--cloud-handoff"]
    } else {
        &["--cloud-handoff"]
    };
    markers
        .iter()
        .flat_map(|marker| [Mode::Act, Mode::Guide, Mode::Dry].map(|mode| (*marker, mode)))
        .collect()
}

fn asked(events: &Events) -> Value {
    let trace = events.take();
    let last = trace.last().unwrap().clone();
    assert_eq!(last["type"], "confirm", "{last}");
    assert_eq!(trace.iter().filter(|event| event["type"] == "confirm").count(), 1);
    last
}

#[test]
fn each_mode_says_what_it_sends_where_and_to_whom() {
    for (marker, mode) in workers() {
        for (model, address, name, link) in [
            ("anthropic/chosen", None, "anthropic/chosen", "over the network"),
            (
                "custom/chosen",
                Some("https://models.example.test/v1"),
                "custom/chosen at models.example.test",
                "over the network",
            ),
            (
                "custom/chosen",
                Some("http://127.0.0.1:8123/v1"),
                "custom/chosen at 127.0.0.1:8123",
                "on this PC",
            ),
            (
                "custom/chosen",
                Some("http://models.example.test:8000/v1"),
                "custom/chosen at models.example.test:8000",
                "over the network without encryption",
            ),
        ] {
            let events = Events::default();
            let mut e = engine(launch(marker, mode, model, address), &events);
            let cancelled = token();
            e.accept(start(mode), &cancelled);
            let ask = asked(&events);
            let bar = marker == "--cloud-bar";
            assert_eq!(ask["id"].as_str().unwrap().starts_with("native-private-"), bar);
            let question = ask["question"].as_str().unwrap();
            assert!(question.len() <= 4096);
            for part in [name, link, "The provider may keep what it gets."] {
                assert!(question.contains(part), "{part}: {question}");
            }
            assert_eq!(question.contains("paid"), model.starts_with("anthropic"), "{question}");
            assert_eq!(question.contains("requesting MCP client"), !bar);
            let says: &[&str] = match mode {
                Mode::Act => &[
                    "Up to 40",
                    "last 12 actions",
                    "typed text",
                    "short app captions",
                    "separate approval",
                ],
                Mode::Guide => &[
                    "one step at a time",
                    "Up to 40",
                    "last 12 steps it showed",
                    "short app captions",
                    "separate approval",
                    "input.",
                ],
                Mode::Dry => &[
                    "one dry run",
                    "Up to 3 ",
                    "asked about separately",
                    "short caption",
                    "No input.",
                ],
            };
            for part in says {
                assert!(question.contains(part), "{part}: {question}");
            }
            assert_eq!(question.contains("No screenshots"), mode != Mode::Dry);
            assert_eq!(question.contains("VAYUN_API_KEY"), model.starts_with("custom"));
            let open = "the key, this request and any picture cross the network unencrypted";
            assert_eq!(question.contains(open), link.contains("without"), "{question}");
            // Neither the task nor a path of the address is repeated.
            assert!(!question.contains("Export") && !question.contains("/v1"));
            assert!(!e.has_driver());
            e.accept(
                json!({"dir":"command","type":"answer","task":"t","allow":false,"id":ask["id"]}),
                &cancelled,
            );
            assert_eq!(events.take().last().unwrap()["type"], "stopped");
            assert!(e.task.is_none() && !e.has_driver());
        }
    }
}

#[test]
fn a_worker_serves_only_its_own_mode_and_keeps_it_for_the_task_that_runs() {
    for (marker, mode) in workers() {
        for other in [Mode::Act, Mode::Guide, Mode::Dry] {
            let events = Events::default();
            let mut e = engine(launch(marker, mode, "openai/chosen", None), &events);
            let cancelled = token();
            e.accept(start(other), &cancelled);
            if other != mode {
                assert_eq!(events.take().last().unwrap()["type"], "failed");
                assert!(e.task.is_none() && !e.has_driver());
                continue;
            }
            let ask = asked(&events);
            for next in ["act", "guide", "dry"] {
                e.accept(json!({"dir":"command","type":"set_mode","mode":next}), &cancelled);
                let task = e.task.as_ref().unwrap();
                assert!(events.take().is_empty() && task.waiting.is_some());
                assert_eq!(task.mode, mode.name());
            }
            e.accept(
                json!({"dir":"command","type":"answer","task":"t","allow":false,"id":ask["id"]}),
                &cancelled,
            );
            assert_eq!(events.take().last().unwrap()["type"], "stopped");
            assert!(e.task.is_none() && !e.has_driver());
        }
    }
}

#[test]
fn a_remote_task_never_carries_the_persons_notes_app_or_earlier_turn() {
    for mode in [Mode::Act, Mode::Guide, Mode::Dry] {
        for (field, value) in [
            ("notes", json!({"Notes":["private note"]})),
            ("front_app", json!("Notes")),
            ("language", json!("th")),
            ("previous_request", json!("earlier")),
            ("previous_summary", json!("earlier")),
            ("type", json!("follow_up")),
            ("background", json!(true)),
        ] {
            let events = Events::default();
            let mut e = engine(launch("--cloud-handoff", mode, "openai/chosen", None), &events);
            let mut message = start(mode);
            message[field] = value;
            e.accept(message, &token());
            let trace = events.take();
            assert_eq!(trace.last().unwrap()["type"], "failed", "{field}");
            assert!(!json!(trace).to_string().contains("private note"));
            assert!(e.task.is_none());
        }
    }
    // Nor does a task that got them some other way reach a question.
    let events = Events::default();
    let e = engine(launch("--cloud-handoff", Mode::Act, "openai/chosen", None), &events);
    let notes = Some(Box::new(json!({"Notes":["private note"]})));
    let route = Route::PlannerConsent("goal".into(), None);
    assert!(e.hosted_question(&Task::new("t", "act", route, notes)).is_none());
}

#[test]
fn a_model_name_that_holds_a_protected_word_gets_no_question() {
    let events = Events::default();
    let mut e = engine(launch("--cloud-handoff", Mode::Act, "openai/chosen", None), &events);
    let secret = "sk-proj-abcdefghijklmnopqrstuvwxyz012345";
    assert_ne!(e.scrubber.text(secret), secret);
    e.invocation.env[1].1 = format!("vendor/{secret}");
    e.accept(start(Mode::Act), &token());
    let trace = events.take();
    assert_eq!(trace.last().unwrap()["type"], "failed");
    assert!(!json!(trace).to_string().contains(secret));
}

#[test]
fn a_bad_address_names_its_reason_and_starts_nothing() {
    let events = Events::default();
    let mut e = Engine::new(hosted::bad_address(), |s| {
        events.borrow_mut().push(serde_json::from_str(&s).unwrap());
    });
    for mode in [Mode::Act, Mode::Guide, Mode::Dry] {
        e.accept(start(mode), &token());
        let trace = events.take();
        assert_eq!(trace.len(), 1);
        assert_eq!(trace[0]["type"], "failed");
        let reason = trace[0]["reason"].as_str().unwrap();
        assert!(reason.contains("Settings") && reason.ends_with("No action was sent."));
        assert!(e.task.is_none() && !e.has_driver());
    }
    let mut odd = hosted::bad_address();
    odd.args.push("--cloud-bar".into());
    assert!(hosted::refused(&odd).is_none());
}

fn planning(e: &Engine<impl Fn(String)>, mode: Mode) -> Task {
    let planner = Planner::new(&e.invocation, "Export from Notes").unwrap();
    Task::new("t", mode.name(), Route::Model(Box::new(planner)), None)
}

#[test]
fn a_dry_run_shows_its_plan_and_asks_before_its_one_look() {
    for (marker, mode) in workers().into_iter().filter(|(_, mode)| *mode == Mode::Dry) {
        let events = Events::default();
        let mut e = engine(launch(marker, mode, "google/chosen", None), &events);
        let cancelled = token();
        let mut task = planning(&e, mode);
        let plan = json!({"plan":[
            {"version":1,"kind":"click","app":"Notes","x":1,"y":1,"title":"Open File"},
            {"version":1,"kind":"type","app":"Notes","text":"draft words"}]});
        let Some(Turn::DryPlan(steps)) = planner::dry_plan(&plan.to_string()) else {
            panic!("a plan was expected")
        };
        assert!(!e.planned(&mut task, Ok(Turn::DryPlan(steps)), &cancelled));
        let trace = events.take();
        let shown: Vec<_> = trace.iter().filter(|event| event["type"] == "step").collect();
        assert!(shown.iter().all(|event| event["dry"] == true) && shown.len() == 2);
        // Another agent gets the titles alone, as from the bridge. What would be typed stays here.
        if marker == "--cloud-bar" {
            assert_eq!(shown[0]["title"], "Notes · click · “Open File”");
            assert_eq!(shown[1]["title"], "Notes · type the text “draft words”");
        } else {
            assert_eq!(shown[0]["title"], "Open File");
            assert_eq!(shown[1]["title"], "Preview typing in the focused field");
        }
        assert_eq!(trace.last().unwrap()["type"], "done");
        assert!(trace.last().unwrap()["summary"]
            .as_str()
            .unwrap()
            .contains("No input was sent"));
        // A look becomes a question, an input or a list of apps is refused before it is one.
        for (action, asks) in [
            (json!({"version":1,"kind":"read","app":"Notes"}), true),
            (json!({"version":1,"kind":"list_apps"}), false),
            (json!({"version":1,"kind":"activate","app":"Notes"}), false),
            (json!({"version":1,"kind":"click","app":"Notes","x":1,"y":1}), false),
        ] {
            let mut task = planning(&e, mode);
            assert_eq!(e.planned(&mut task, Ok(Turn::Action(action)), &cancelled), asks);
            let trace = events.take();
            assert_eq!(trace.iter().any(|event| event["type"] == "confirm"), asks);
            let last = trace.last().unwrap();
            assert_eq!(last["type"], if asks { "confirm" } else { "failed" });
            let question = last["question"].as_str().unwrap_or_default();
            assert_eq!(question.contains("the only look of this dry run"), asks, "{question}");
        }
        assert!(!e.has_driver());
    }
}

#[cfg(windows)]
#[test]
fn a_guide_asks_before_its_read_and_shows_a_step_only_after_one() {
    for (marker, mode) in workers().into_iter().filter(|(_, mode)| *mode == Mode::Guide) {
        for scenario in ["valid", "slow answer", "no read", "paused", "private", "act"] {
            let events = Events::default();
            let mut e = engine(launch(marker, mode, "deepseek/chosen", None), &events);
            let cancelled = token();
            let mut task = planning(&e, mode);
            if scenario != "no read" {
                let age = if scenario == "slow answer" {
                    FRESH
                } else {
                    Duration::ZERO
                };
                task.observation = Some(("Notes".into(), Instant::now() - age));
                task.steps = 1;
                task.walk = Some(Default::default());
            }
            task.paused = scenario == "paused";
            e.private = scenario == "private";
            if scenario == "act" {
                task.mode = "act".into();
            }
            let step = planner::GuideStep {
                title: "Click File".into(),
                place: planner::Place::Point([3, 4]),
                click: true,
            };
            // Nothing is sent, so an answer that took long is shown as well.
            let shows = matches!(scenario, "valid" | "slow answer");
            assert_eq!(
                e.planned(&mut task, Ok(Turn::GuideStep(step)), &cancelled),
                shows,
                "{scenario}"
            );
            let trace = events.take();
            let end = if shows { "guide" } else { "failed" };
            assert!(trace.iter().all(|event| event["type"] == end), "{scenario} {trace:?}");
            assert!(!e.has_driver());
        }
        let events = Events::default();
        let mut e = engine(launch(marker, mode, "deepseek/chosen", None), &events);
        let cancelled = token();
        let mut task = planning(&e, mode);
        let read = json!({"version":1,"kind":"read","app":"Notes"});
        assert!(e.planned(&mut task, Ok(Turn::Action(read)), &cancelled));
        assert!(asked(&events)["question"].as_str().unwrap().contains("Notes"));
        assert!(!e.has_driver());
    }
}

#[cfg(windows)]
#[test]
fn approved_notes_name_their_number_and_recipient_and_are_checked_again_before_each_request() {
    for (mode, realtime) in [Mode::Act, Mode::Guide, Mode::Dry]
        .into_iter()
        .flat_map(|mode| [(mode, false), (mode, true)])
    {
        let events = Events::default();
        let config = if realtime {
            let mut config = launch("--realtime-bar", mode, "openai/chosen", None);
            config.env[0].1 = crate::brain::Brain::QwenOmni.id().into();
            config.env[1].1 = crate::realtime::brain::QWEN_MODEL.into();
            config
        } else {
            launch("--cloud-bar", mode, "openai/chosen", None)
        };
        let name = format!("{}/{}", config.env[0].1, config.env[1].1);
        let mut e = engine(config, &events);
        let allowed = Arc::new(AtomicBool::new(true));
        let policy = allowed.clone();
        e.local_bar = Some(Arc::new(move |_| policy.load(Ordering::Acquire)));
        let mut message = start(mode);
        message["notes"] = json!({"Notes":["private one","private two"],"Mail":["private three"],"Chat":["unused"]});
        message["front_app"] = json!("mail");
        e.accept(message.clone(), &token());
        let ask = asked(&events);
        let question = ask["question"].as_str().unwrap();
        assert!(question.starts_with("Include 3 saved app note(s)"), "{question}");
        assert!(question.contains("or in front") && question.contains(&format!("each request to {name}")));
        // The person sees a number. No note and no app name is in the event.
        for hidden in ["private one", "unused", "Mail", "mail"] {
            assert!(!ask.to_string().contains(hidden));
        }
        let task = e.task.take().unwrap();
        assert_eq!(
            task.notes.as_deref(),
            Some(&json!({"Notes":["private one","private two"],"Mail":["private three"]}))
        );
        // The choice is read before every request. Turning it off in between drops the notes at once.
        let mut planner = Planner::new(&e.invocation, "Export from Notes").unwrap();
        planner.set_notes(task.notes);
        for (on, left) in [(true, true), (false, false), (true, false)] {
            allowed.store(on, Ordering::Release);
            planner.revalidate_notes(e.local_bar.as_ref());
            assert_eq!(planner.has_notes(), left);
        }
        for (field, value) in [
            ("notes", json!({"Notes":["a\nb"]})),
            ("notes", json!([])),
            ("front_app", json!(7)),
        ] {
            let mut bad = message.clone();
            bad[field] = value;
            e.accept(bad, &token());
            assert_eq!(events.take().last().unwrap()["type"], "failed");
        }
        e.private = true;
        e.accept(message, &token());
        assert_eq!(events.take().last().unwrap()["type"], "failed");
        assert!(e.task.is_none() && !e.has_driver());
    }
}

/// Core sends notes for the app in front too, so the person must learn that a note is the reason.
#[cfg(windows)]
#[test]
fn a_note_that_must_stay_here_is_named_as_the_reason_and_nothing_is_asked() {
    for (note, reason) in [
        (r"Files are in C:\Users\someone\Desktop", NOTE_KEPT),
        ("Sign with Best, Sam", ""),
    ] {
        let events = Events::default();
        let mut e = engine(launch("--cloud-bar", Mode::Act, "openai/chosen", None), &events);
        e.local_bar = Some(Arc::new(|_| true));
        let mut message = start(Mode::Act);
        message["notes"] = json!({"Mail":[note]});
        message["front_app"] = json!("Mail");
        e.accept(message, &token());
        let trace = events.take();
        let last = trace.last().unwrap();
        if reason.is_empty() {
            assert_eq!(last["type"], "confirm");
            continue;
        }
        assert_eq!(
            (last["type"].as_str(), last["reason"].as_str()),
            (Some("failed"), Some(reason))
        );
        assert!(trace.iter().all(|event| !event.to_string().contains("someone")));
        assert!(e.task.is_none() && !e.has_driver());
    }
}

/// A step is approved in the overlay. The window in front is read only after the overlay let go of the focus.
#[test]
fn every_worker_that_uses_the_window_in_front_waits_for_the_overlay() {
    for (marker, mode) in workers() {
        let events = Events::default();
        let mut e = engine(launch(marker, mode, "openai/chosen", None), &events);
        let task = planning(&e, mode);
        assert!(e.waits_for_bar(&task), "{marker} {mode:?}");
        // An MCP task keeps this when input pauses are off.
        if marker == "--cloud-handoff" && mode == Mode::Act {
            e.invocation.args.insert(1, "--no-pause-on-input".into());
            assert!(e.waits_for_bar(&task));
        }
    }
}

/// The app the request names is read first, after the usual question about that read, and its list stays here.
#[cfg(windows)]
#[test]
fn a_running_app_named_in_the_request_is_offered_for_a_read_after_the_model_consent() {
    fn running(_: &mut Desktop, _: Side, _: bool, _: &Arc<AtomicBool>) -> Result<Vec<String>, &'static str> {
        Ok(vec!["Secret Diary".into(), "Notes".into()])
    }
    fn paused(_: &mut Desktop, _: Side, _: bool, stop: &Arc<AtomicBool>) -> Result<Vec<String>, &'static str> {
        stop.store(true, Ordering::Release);
        Ok(vec!["Notes".into()])
    }
    /// The way a command arrives, with the person's own input watched.
    fn run(e: &mut Engine<impl Fn(String)>, command: Value) {
        let mut monitor = input_monitor::Monitor::new(&e.invocation);
        let cancelled = token();
        monitor.accept(e, crate::native_agent::Message { command, cancelled });
    }
    for (marker, mode) in workers() {
        let events = Events::default();
        let mut e = engine(launch(marker, mode, "openai/chosen", None), &events);
        e.running_apps = |_, _, _, _| panic!("nothing is listed before the model is approved");
        e.accept(start(mode), &token());
        let ask = asked(&events);
        let answer = json!({"dir":"command","type":"answer","task":"t","id":ask["id"],"allow":true});
        e.key_available = |_| true;
        e.running_apps = running;
        run(&mut e, answer);
        let trace = events.take();
        let last = trace.last().unwrap();
        assert_eq!(last["type"], "confirm", "{trace:?}");
        let question = last["question"].as_str().unwrap();
        let capture = "Capture Notes for this step? Only a short text result goes to openai/chosen.";
        assert!(question.starts_with(capture), "{question}");
        // A yes to a look of a guide says what else it covers, and a dry run that there is no other.
        assert_eq!(question.len() == capture.len(), mode == Mode::Act, "{question}");
        assert_eq!(question.contains("up to 15 more looks"), mode == Mode::Guide);
        assert_eq!(question.contains("the only look"), mode == Mode::Dry);
        assert!(trace.iter().all(|event| !event.to_string().contains("Diary")));
        assert!(!e.has_driver(), "a proposal opens no window");

        // A pause that arrives while the apps are listed leaves no question behind.
        let events = Events::default();
        let mut e = engine(launch(marker, mode, "openai/chosen", None), &events);
        e.accept(start(mode), &token());
        let answer = json!({"dir":"command","type":"answer","task":"t","id":asked(&events)["id"],"allow":true});
        e.key_available = |_| true;
        e.running_apps = paused;
        run(&mut e, answer);
        assert!(events.take().iter().all(|event| event["type"] != "confirm"));
    }
}

/// The shell can be slow to name a store app, and until then the list has its id.
#[cfg(windows)]
#[test]
fn a_name_that_comes_late_does_not_turn_the_request_to_another_app() {
    for (marker, mode) in workers() {
        let events = Events::default();
        let mut e = engine(launch(marker, mode, "openai/chosen", None), &events);
        let mut command = start(mode);
        command["text"] = json!("Export from Notes Pro");
        e.accept(command, &token());
        e.key_available = |_| true;
        e.running_apps = |_, _, whole, _| {
            let second = if whole { "Notes Pro" } else { "Vendor.NotesPro!App" };
            Ok(vec!["Notes".into(), second.into()])
        };
        let command = json!({"dir":"command","type":"answer","task":"t","id":asked(&events)["id"],"allow":true});
        let cancelled = token();
        input_monitor::Monitor::new(&e.invocation)
            .accept(&mut e, crate::native_agent::Message { command, cancelled });
        let last = events.take().pop().unwrap();
        let question = last["question"].as_str().unwrap();
        assert!(question.starts_with("Capture Notes Pro for this step?"), "{question}");
    }
}
