use super::*;
use serde_json::json;
use std::sync::Mutex;

type Events = Arc<Mutex<Vec<Value>>>;

#[cfg(windows)]
mod dry;
#[cfg(all(windows, feature = "native-runtime"))]
mod pause_off;
#[cfg(all(windows, feature = "native-runtime"))]
mod voice_start;

#[cfg(windows)]
#[test]
#[ignore = "isolated local dry plan host for qa/bench_dry_plan.py"]
fn dry_plan_benchmark() {
    dry::benchmark();
}

#[cfg(windows)]
#[test]
#[ignore = "isolated local follow-up benchmark only"]
fn local_follow_up_benchmark() {
    use std::cell::RefCell;
    use std::collections::HashSet;
    use std::io::{BufRead, Read, Write};
    use std::time::Instant;
    assert!(std::env::var_os("VAYUN_BENCH_LOCAL_FOLLOW_UP").is_some_and(|v| v == "1"));
    assert!(std::env::var_os("PATH").is_none() && std::env::var_os("VAYUN_TASK_POLICY").is_none());
    let cwd = std::env::current_dir().unwrap();
    for key in [
        "TEMP",
        "TMP",
        "USERPROFILE",
        "HOME",
        "APPDATA",
        "LOCALAPPDATA",
        "VAYUN_HOME",
    ] {
        assert!(std::env::var_os(key).is_some_and(|path| path == cwd.as_os_str()));
    }
    let mut reader = std::io::stdin().lock();
    let expect = |reader: &mut std::io::StdinLock<'_>, phase: &str| {
        let mut line = String::new();
        reader.by_ref().take(32).read_line(&mut line).unwrap();
        assert!(line.trim_end() == phase);
    };
    let thai = std::env::var_os("VAYUN_BENCH_FOLLOW_UP_THAI").is_some_and(|v| v == "1");
    println!("\nVAYUN_FOLLOW_UP_READY{}", if thai { "_TH" } else { "" });
    std::io::stdout().flush().unwrap();
    let mut seen = HashSet::new();
    for mode in ["act", "dry", "guide"] {
        let launch = Invocation {
            cwd: "absent".into(),
            program: Default::default(),
            args: vec![
                "--native-agent".into(),
                if mode == "act" {
                    "--local-visual"
                } else {
                    "--local-preview"
                }
                .into(),
            ],
            env: vec![
                ("VAYUN_PROVIDER".into(), "ollama".into()),
                ("VAYUN_MODEL".into(), "offline-check".into()),
            ],
        };
        let launch = if thai {
            let tagged = reply::bind(launch, crate::language::Language::Thai).unwrap();
            assert_eq!(reply::name(&tagged), Some("Thai"));
            tagged
        } else {
            launch
        };
        let events = RefCell::new(Vec::new());
        let mut monitor = input_monitor::Monitor::new(&launch);
        let mut engine = session::Engine::new(launch, |line| events.borrow_mut().push(line));
        engine.key_available = |_| panic!("unexpected credential lookup");
        engine.captures = Some(Arc::new(|_, _| panic!("unexpected capture")));
        let token = Arc::new(AtomicBool::new(false));
        let parse = |line: &str| Message {
            command: parse_json(line.as_bytes()).unwrap(),
            cancelled: token.clone(),
        };
        for (name, range) in [("cold", 0..1), ("warm", 1..31)] {
            let phase = format!("{mode}_{name}");
            expect(&mut reader, &phase);
            let mut prepare = vec![];
            let mut stop = vec![];
            for i in range {
                let task = format!("{mode}-{i}");
                let select = json!({"dir":"command","type":"set_mode","mode":mode}).to_string();
                let mut follow = json!({"dir":"command","type":"follow_up","task":task,"text":"What changed?",
                    "previous_request":"Check the draft.","previous_summary":"The draft says \"Ready\".",
                    "ui":["confirm_picture"]});
                if thai {
                    follow["language"] = json!("th");
                }
                let follow = follow.to_string();
                let end = json!({"dir":"command","type":"stop","task":task}).to_string();
                let start = Instant::now();
                monitor.accept(&mut engine, parse(&select));
                monitor.accept(&mut engine, parse(&follow));
                prepare.push(start.elapsed().as_nanos() as u64);
                let trace = events.take();
                assert_eq!(trace.len(), 2);
                let first = parse_json(trace[0].as_bytes()).unwrap();
                let event = parse_json(trace[1].as_bytes()).unwrap();
                assert!(
                    first["type"] == "thinking"
                        && first["task"] == task
                        && event["type"] == "confirm"
                        && event["task"] == task
                );
                assert!(event["question"]
                    .as_str()
                    .unwrap()
                    .contains("previous request and summary"));
                assert!(seen.insert(event["id"].as_str().unwrap().to_owned()));
                engine.check_bench_recap(mode);
                let start = Instant::now();
                monitor.accept(&mut engine, parse(&end));
                stop.push(start.elapsed().as_nanos() as u64);
                let trace = events.take();
                assert_eq!(trace.len(), 1);
                assert_eq!(
                    parse_json(trace[0].as_bytes()).unwrap(),
                    json!({"dir":"event","type":"stopped","task":task})
                );
            }
            let result = json!({"phase":phase,"prepare_ns":prepare,"stop_ns":stop});
            println!("VAYUN_FOLLOW_UP_RESULT {result}");
            std::io::stdout().flush().unwrap();
        }
    }
    expect(&mut reader, "quit");
    assert!(reader.bytes().next().is_none());
    println!("VAYUN_FOLLOW_UP_CLOSED");
    std::io::stdout().flush().unwrap();
}

#[cfg(windows)]
#[test]
#[ignore = "offline one-app denial host for qa/bench_private_drive.py"]
fn private_drive_benchmark() {
    use std::io::{BufRead, Read, Write};
    assert!(std::env::var_os("VAYUN_BENCH_PRIVATE_DRIVE").is_some_and(|v| v == "1"));
    assert!(std::env::var_os("PATH").is_none() && std::env::var_os("VAYUN_TASK_POLICY").is_none());
    let launch = private_drive::launch(std::path::Path::new("absent"), "Notes");
    let mut monitor = input_monitor::Monitor::new(&launch);
    let mut engine = session::Engine::new(launch, |line| {
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "VAYUN_PRIVATE_EVENT {line}").unwrap();
        stdout.flush().unwrap();
    });
    engine.key_available = |_| panic!("unexpected credential lookup");
    engine.captures = Some(Arc::new(|_, _| panic!("unexpected capture")));
    let mut reader = std::io::stdin().lock();
    println!("\nVAYUN_PRIVATE_READY");
    std::io::stdout().flush().unwrap();
    let token = Arc::new(AtomicBool::new(false));
    for i in 0..33 {
        let mut line = String::new();
        reader.by_ref().take(1024).read_line(&mut line).unwrap();
        let command = parse_json(line.as_bytes()).unwrap();
        let expected = match i {
            0 => json!({"dir":"command","type":"drive","task":"d1","text":"Check Notes","mode":"act"}),
            32 => json!({"dir":"command","type":"finish","task":"d1","summary":"Finished checks"}),
            _ => json!({"dir":"command","type":"step","task":"d1","id":format!("s{}",i-1),
                "title":"Read Mail","code":"computer.app(\"Mail\").read()"}),
        };
        assert!(command == expected);
        monitor.accept(
            &mut engine,
            Message {
                command,
                cancelled: token.clone(),
            },
        );
        assert!(!engine.has_driver());
    }
    assert_eq!(reader.read(&mut [0]).unwrap(), 0);
    println!("VAYUN_PRIVATE_CLOSED");
}

fn hosted(available: fn(&str) -> bool) -> (session::Engine<impl Fn(String)>, Events) {
    let events = Events::default();
    let output = events.clone();
    let mut engine = session::Engine::new(
        Invocation {
            program: Default::default(),
            cwd: Default::default(),
            args: vec!["--native-agent".into(), "--cloud-handoff".into()],
            env: vec![
                ("VAYUN_PROVIDER".into(), "openai".into()),
                ("VAYUN_MODEL".into(), "offline-check".into()),
            ],
        },
        move |line| output.lock().unwrap().push(parse_json(line.as_bytes()).unwrap()),
    );
    engine.key_available = available;
    (engine, events)
}

#[test]
fn cloud_preflight_fails_closed_without_a_key_or_for_unrelated_commands() {
    let (mut engine, events) = hosted(|provider| {
        assert_eq!(provider, "openai");
        false
    });
    let mut start = drive();
    start["type"] = json!("start");
    engine.accept(start.clone(), &token());
    let output = take(&events);
    assert_eq!(output.len(), 2);
    assert_eq!(output[1]["type"], "failed");
    assert_eq!(output[1]["reason"], "The selected cloud model needs an API key.");
    // The bar drops a failed event without a string detail. That leaves
    // the UI busy even though the MCP client has the terminal reply.
    assert_eq!(output[1]["detail"].as_str(), Some(""));
    engine.key_available = |_| panic!("rejected commands cannot look up credentials");
    for (kind, mode) in [
        ("drive", "act"),
        ("start", "dry"),
        ("start", "guide"),
        ("follow_up", "act"),
    ] {
        start["type"] = json!(kind);
        start["mode"] = json!(mode);
        engine.accept(start.clone(), &token());
        let output = take(&events);
        assert_eq!(output.len(), 1);
        assert_eq!(output[0]["type"], "failed");
    }
}

#[test]
fn cloud_consent_names_the_destination_and_revocation_blocks_late_answers() {
    let (mut engine, events) = hosted(|_| true);
    let mut start = drive();
    start["type"] = json!("start");
    engine.accept(start, &token());
    let out = take(&events);
    assert_eq!(out[1]["type"], "confirm");
    for notice in [
        "openai/offline-check",
        "paid",
        "typed text",
        "No screenshots",
        "separate approval",
    ] {
        assert!(out[1]["question"].as_str().unwrap().contains(notice));
    }
    engine.accept(json!({"dir":"command","type":"pause","task":"t"}), &token());
    engine.accept(answer(&out[1]["id"], true), &token());
    engine.accept(json!({"dir":"command","type":"resume","task":"t"}), &token());
    let updated = take(&events);
    let fresh = updated.iter().find(|event| event["type"] == "confirm").unwrap();
    assert_ne!(fresh["id"], out[1]["id"]);
    engine.accept(answer(&fresh["id"], false), &token());
    assert_eq!(take(&events).last().unwrap()["type"], "stopped");
    assert!(!updated.iter().any(|event| event["type"] == "step"));
}
fn harness(flags: &[&str]) -> (session::Engine<impl Fn(String)>, Events) {
    let out: Events = Arc::default();
    let sink = out.clone();
    let mut invocation = Invocation::bridge(std::path::Path::new("nonexistent-test-directory"), false, cfg!(windows));
    invocation.args.extend(flags.iter().map(|s| s.to_string()));
    (
        session::Engine::new(invocation, move |line| {
            sink.lock().unwrap().push(parse_json(line.as_bytes()).unwrap())
        }),
        out,
    )
}

fn take(out: &Events) -> Vec<Value> {
    std::mem::take(&mut *out.lock().unwrap())
}
fn drive() -> Value {
    json!({"dir":"command","type":"drive","task":"t","mode":"act","text":"check"})
}
fn step(id: &str, code: &str) -> Value {
    json!({"dir":"command","type":"step","task":"t","id":id,"code":code,"title":"Check"})
}
fn answer(id: &Value, allow: bool) -> Value {
    json!({"dir":"command","type":"answer","task":"t","id":id,"allow":allow})
}
fn token() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

fn overlay_start(mode: &str) -> Value {
    json!({"dir":"command","type":"start","task":"t","mode":mode,"text":"demo"})
}

fn after_demo_step() -> std::time::Instant {
    std::time::Instant::now() + std::time::Duration::from_secs(2)
}

#[test]
fn scripted_drive_never_captures_and_echoes_the_validated_demo_read_only_after_delay() {
    let (mut engine, out) = harness(&["--fake", "--demo-drive"]);
    engine.captures = Some(Arc::new(|_, _| panic!("a demo must never acquire a frame")));
    engine.key_available = |_| panic!("a demo must never ask for a credential");
    let before = std::time::Instant::now();
    engine.accept(drive(), &token());
    let code = r#"computer.app("Demo").read()"#;
    engine.accept(step("read", code), &token());
    let events = take(&out);
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["type"], "thinking");
    assert_eq!(events[1]["type"], "step");
    assert_eq!(events[1]["title"], "Check");
    assert_eq!(events[1]["n"], 1);
    assert!(!engine.watching_input(false));
    assert!(engine.demo_timeout().is_some());
    engine.advance_demo(before);
    assert!(take(&out).is_empty());
    engine.accept(step("overlap", "computer.read()"), &token());
    assert_eq!(take(&out)[0]["outcome"], "not_run");
    engine.advance_demo(after_demo_step());
    let done = take(&out);
    assert_eq!(done.len(), 2);
    assert_eq!(done[0]["type"], "thinking");
    assert_eq!(done[1]["id"], "read");
    assert_eq!(done[1]["outcome"], "ran");
    assert_eq!(
        done[1]["content"],
        json!([{
            "type":"text","text":format!("Demo: nothing was clicked. Would have run:\n{code}")
        }])
    );
    assert!(engine.demo_timeout().is_none());
    engine.accept(step("bad", "computer.read(); computer.read()"), &token());
    assert_eq!(take(&out)[0]["outcome"], "not_run");
    engine.accept(json!({"type":"finish","task":"t","summary":"Demo finished"}), &token());
    let end = take(&out);
    assert_eq!(end[0]["type"], "done");
    assert_eq!(end[0]["steps"], 1);
    assert!(!engine.has_driver());
}

#[test]
fn risk_flags_and_words_warn_without_granting_permission_or_echoing_typed_words() {
    let (mut engine, out) = harness(&["--fake", "--demo-drive"]);
    engine.accept(drive(), &token());
    take(&out);
    let long_title = format!("{} ชำระเงิน", "ก".repeat(90));
    for (id, title, flagged, code, warn) in [
        (
            "long",
            long_title.as_str(),
            false,
            r#"computer.app("Demo").element(1).click()"#,
            true,
        ),
        (
            "plain",
            "Check",
            false,
            r#"computer.app("Demo").element(1).click()"#,
            false,
        ),
        (
            "marked",
            "Check",
            true,
            r#"computer.app("Demo").element(1).click()"#,
            true,
        ),
        (
            "thai",
            "ชำระเงิน",
            false,
            r#"computer.app("Demo").element(1).click()"#,
            true,
        ),
        (
            "typing",
            "Check",
            false,
            r#"computer.app("Demo").type_text("submit")"#,
            true,
        ),
    ] {
        let mut request = step(id, code);
        request["title"] = json!(title);
        request["risky"] = json!(flagged);
        engine.accept(request, &token());
        let prompts = take(&out);
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0]["type"], "confirm");
        assert_eq!(prompts[0]["step_id"], id);
        let question = prompts[0]["question"].as_str().unwrap();
        assert_eq!(question.starts_with("Potentially sensitive action."), warn);
        if id == "long" {
            assert!(question.contains(&long_title));
        }
        assert_eq!(prompts[0]["id"].as_str().unwrap().starts_with("native-visual-"), warn);
        assert!(question.contains("Allow this simulated action?"));
        assert!(!question.contains("submit"));
        engine.accept(answer(&prompts[0]["id"], false), &token());
        let denied = take(&out);
        assert_eq!(denied.len(), 2);
        assert_eq!(denied[0]["type"], "thinking");
        assert_eq!(denied[1]["type"], "step_result");
        assert_eq!(denied[1]["id"], id);
        assert_eq!(denied[1]["outcome"], "not_run");
        assert!(engine.demo_timeout().is_none() && !engine.has_driver());
    }
}

fn simulated_profile(mode: &str) -> (session::Engine<impl Fn(String)>, Events) {
    let out: Events = Arc::default();
    let sink = out.clone();
    let launch = Invocation {
        args: vec![
            "--native-agent".into(),
            "--fake".into(),
            "--demo-drive".into(),
            format!("--demo-policy={mode}"),
        ],
        cwd: Default::default(),
        program: Default::default(),
        env: Vec::new(),
    };
    let mut engine = session::Engine::new(launch, move |line| {
        sink.lock().unwrap().push(parse_json(line.as_bytes()).unwrap())
    });
    engine.accept(drive(), &token());
    take(&out);
    (engine, out)
}

fn input_policy(all: bool, risky: bool) -> Value {
    json!({"dir":"command","type":"input_settings","confirm_all":all,"confirm_risky":risky,"pause_on_input":true})
}

#[test]
fn demo_drive_selective_checks_the_raw_title_global_input_and_code_before_simulating() {
    let (mut engine, out) = simulated_profile("risky");
    let click = r#"computer.app("Demo").element(1).click()"#;
    let long = format!("{}\nDelete", "a".repeat(728));
    for (id, title, code, risky) in [
        ("flag", "Check", click, true),
        ("global", "Check", "computer.click(at=(20, 30))", false),
        ("title", "Delete", click, false),
        ("long", &long[..], click, false),
        ("typed", "Check", r#"computer.app("Demo").type_text("submit")"#, false),
    ] {
        let mut request = step(id, code);
        request["risky"] = json!(risky);
        request["title"] = json!(title);
        engine.accept(request, &token());
        let events = take(&out);
        assert_eq!(events[0]["type"], "confirm", "{id}");
        assert!(!events[0]["question"].as_str().unwrap().contains("submit"));
        engine.accept(answer(&events[0]["id"], false), &token());
        assert_eq!(take(&out).last().unwrap()["outcome"], "not_run");
    }
    // Declining a risky step does not record an input or authorize another.
    engine.accept(step("ordinary", click), &token());
    assert_eq!(take(&out)[0]["type"], "step");
    engine.advance_demo(after_demo_step());
    let reply = take(&out).pop().unwrap();
    assert_eq!(reply["outcome"], "ran");
    assert!(reply["content"][0]["text"]
        .as_str()
        .unwrap()
        .starts_with("Demo: nothing was clicked."));
    assert!(!engine.has_driver());
}

#[test]
fn demo_drive_requires_observation_for_a_repeat_even_after_policy_change() {
    let (mut engine, out) = simulated_profile("all");
    let click = r#"computer.app("Demo").element(1).click()"#;
    engine.accept(step("first", click), &token());
    let prompt = take(&out).pop().unwrap();
    assert_eq!(prompt["type"], "confirm");
    engine.accept(answer(&prompt["id"], true), &token());
    engine.advance_demo(after_demo_step());
    assert_eq!(take(&out).last().unwrap()["outcome"], "ran");
    engine.accept(input_policy(false, true), &token());
    take(&out);
    for (id, code) in [
        ("dup", click),
        ("hint", click),
        ("equiv", r#"computer.app('Demo').element(1).click()"#),
    ] {
        let mut request = step(id, code);
        request["risky"] = json!(id == "hint");
        engine.accept(request, &token());
        let reply = take(&out).pop().unwrap();
        assert_eq!(reply["outcome"], "not_run");
        assert!(reply["note"].as_str().unwrap().contains("already sent"), "{id}");
    }
    let mut explicit = step("explicit", click);
    explicit["title"] = json!("Delete");
    engine.accept(explicit, &token());
    let prompt = take(&out).pop().unwrap();
    assert_eq!(prompt["type"], "confirm");
    engine.accept(answer(&prompt["id"], false), &token());
    take(&out);
    for (id, read) in [
        ("other", r#"computer.app("Other").read()"#),
        ("partial", r#"computer.app("Demo").read(full=False)"#),
    ] {
        engine.accept(step(id, read), &token());
        engine.advance_demo(after_demo_step());
        assert_eq!(take(&out).last().unwrap()["outcome"], "ran");
        engine.accept(step(&format!("repeat-{id}"), click), &token());
        assert_eq!(take(&out)[0]["outcome"], "not_run");
    }
    engine.accept(step("cover", r#"computer.app("Demo").read()"#), &token());
    engine.advance_demo(after_demo_step());
    assert_eq!(take(&out).last().unwrap()["outcome"], "ran");
    engine.accept(step("again", click), &token());
    assert_eq!(take(&out)[0]["type"], "step");
    assert!(!engine.has_driver());
}

#[test]
fn demo_drive_settings_invalidate_prompts_and_pending_simulations_without_resuming() {
    let click = r#"computer.app("Demo").element(1).click()"#;
    let (mut engine, out) = simulated_profile("all");
    engine.accept(step("first", click), &token());
    let prompt = take(&out).pop().unwrap();
    engine.accept(input_policy(false, false), &token());
    assert_eq!(take(&out)[0]["outcome"], "not_run");
    engine.accept(answer(&prompt["id"], true), &token());
    assert!(take(&out).is_empty() && engine.demo_timeout().is_none());
    let mut marked = step("next", click);
    marked["risky"] = json!(true);
    engine.accept(marked, &token());
    assert_eq!(take(&out)[0]["type"], "step");
    engine.accept(input_policy(true, true), &token());
    assert_eq!(take(&out)[0]["outcome"], "not_run");
    engine.advance_demo(after_demo_step());
    assert!(take(&out).is_empty());
    engine.accept(step("unknown", click), &token());
    assert!(take(&out)[0]["note"].as_str().unwrap().contains("uncertain"));
    engine.accept(step("check", "computer.read()"), &token());
    engine.advance_demo(after_demo_step());
    take(&out);
    engine.accept(step("now", click), &token());
    assert_eq!(take(&out)[0]["type"], "confirm");
    engine.accept(json!({"type":"pause","task":"t"}), &token());
    engine.accept(input_policy(false, false), &token());
    take(&out);
    engine.accept(step("paused", click), &token());
    assert_eq!(take(&out)[0]["outcome"], "not_run");
    assert!(!engine.has_driver());
}

#[test]
fn demo_drive_invalid_profiles_or_incomplete_settings_stay_strict() {
    for (mode, msg) in [
        ("unexpected", input_policy(false, false)),
        (
            "off",
            json!({"dir":"command","type":"input_settings","confirm_all":false}),
        ),
        (
            "off",
            json!({"type":"input_settings","confirm_all":false,"confirm_risky":false,"pause_on_input":true}),
        ),
    ] {
        let (mut engine, out) = simulated_profile(mode);
        engine.accept(msg, &token());
        engine.accept(step("one", r#"computer.app("Demo").element(1).click()"#), &token());
        assert_eq!(take(&out).last().unwrap()["type"], "confirm");
        assert!(!engine.has_driver());
    }
    let (mut engine, out) = harness(&["--fake", "--demo-drive"]);
    engine.accept(drive(), &token());
    engine.accept(input_policy(false, false), &token());
    engine.accept(step("fixed", r#"computer.app("Demo").element(1).click()"#), &token());
    assert_eq!(take(&out).last().unwrap()["type"], "confirm");
    assert!(!engine.has_driver());
}

#[test]
fn scripted_drive_binds_approval_to_one_step_and_cancels_the_matching_timer() {
    let (mut engine, out) = harness(&["--fake", "--demo-drive"]);
    engine.accept(drive(), &token());
    let click = r#"computer.app("Demo").element(1).click()"#;
    engine.accept(step("one", click), &token());
    let old = take(&out).pop().unwrap();
    assert_eq!(old["type"], "confirm");
    assert_eq!(old["step_id"], "one");
    engine.accept(json!({"type":"input_settings","confirm_all":false}), &token());
    assert_eq!(take(&out)[0]["outcome"], "not_run");
    engine.accept(step("two", click), &token());
    let fresh = take(&out).pop().unwrap();
    assert_eq!(fresh["type"], "confirm");
    assert_ne!(fresh["id"], old["id"]);
    engine.accept(answer(&old["id"], true), &token());
    assert!(take(&out).is_empty());
    let owner = token();
    engine.accept(answer(&fresh["id"], true), &owner);
    assert_eq!(take(&out)[0]["type"], "step");
    owner.store(true, Ordering::Release);
    engine.advance_demo(after_demo_step());
    assert!(take(&out).is_empty());
    engine.accept(json!({"type":"stop","task":"t"}), &token());
    let stopped = take(&out);
    assert_eq!(stopped[0]["outcome"], "stopped");
    assert_eq!(stopped[0]["id"], "two");
    assert_eq!(stopped[1]["type"], "stopped");
    engine.advance_demo(after_demo_step());
    assert!(take(&out).is_empty());
    assert!(engine.demo_timeout().is_none() && !engine.has_driver());
}

#[test]
fn scripted_drive_after_interrupted_input_requires_a_completed_observation_covering_it() {
    for observation in [r#"computer.app("Demo").read()"#, "computer.read()"] {
        let (mut engine, out) = harness(&["--fake", "--demo-drive"]);
        let click = r#"computer.app("Demo").element(1).click()"#;
        engine.accept(drive(), &token());
        engine.accept(step("click", click), &token());
        let prompt = take(&out).pop().unwrap();
        assert_eq!(prompt["type"], "confirm");
        engine.accept(answer(&prompt["id"], true), &token());
        assert_eq!(take(&out)[0]["type"], "step");
        let pause = json!({"type":"pause","task":"t"});
        let resume = json!({"type":"resume","task":"t"});
        engine.accept(pause.clone(), &token());
        assert_eq!(take(&out)[0]["outcome"], "not_run");
        engine.accept(resume.clone(), &token());
        engine.accept(step("elsewhere", r#"computer.app("Other").read()"#), &token());
        engine.advance_demo(after_demo_step());
        assert_eq!(take(&out).last().unwrap()["outcome"], "ran");
        for (id, source) in [
            ("again", click),
            ("listing", "computer.list_apps()"),
            ("partial", r#"computer.app("Demo").read(full=False)"#),
        ] {
            engine.accept(step(id, source), &token());
            let denied = take(&out);
            assert_eq!(denied[0]["outcome"], "not_run");
            assert!(denied[0]["note"].as_str().unwrap().contains("uncertain"));
        }
        engine.accept(step("cancelled", observation), &token());
        engine.accept(pause, &token());
        engine.accept(resume, &token());
        engine.advance_demo(after_demo_step());
        engine.accept(step("still-uncertain", click), &token());
        assert_eq!(take(&out).last().unwrap()["outcome"], "not_run");
        engine.accept(step("complete", observation), &token());
        engine.advance_demo(after_demo_step());
        let read = take(&out).pop().unwrap();
        assert_eq!(read["outcome"], "ran");
        assert!(read["content"][0]["text"].as_str().unwrap().contains("full=True"));
        engine.accept(step("next", click), &token());
        let next = take(&out);
        assert_eq!(next[0]["type"], "confirm");
        assert_ne!(next[0]["id"], prompt["id"]);
        assert!(!engine.has_driver());
    }
}

#[test]
fn scripted_drive_rechecks_focus_after_a_completed_observation_of_the_same_target() {
    let (mut engine, out) = harness(&["--fake", "--demo-drive"]);
    engine.accept(drive(), &token());
    engine.accept(step("click", r#"computer.app("Demo").element(1).click()"#), &token());
    let prompt = take(&out).pop().unwrap();
    engine.accept(answer(&prompt["id"], true), &token());
    engine.advance_demo(after_demo_step());
    assert_eq!(take(&out).last().unwrap()["outcome"], "ran");
    let keys = r#"computer.app("Demo").type_text("Test")"#;
    let read = r#"computer.app("Demo").read()"#;
    engine.accept(step("elsewhere", r#"computer.app("Other").read()"#), &token());
    engine.advance_demo(after_demo_step());
    take(&out);
    engine.accept(step("k1", keys), &token());
    assert_eq!(take(&out)[0]["outcome"], "not_run");
    engine.accept(step("aborted", read), &token());
    engine.accept(json!({"type":"pause","task":"t"}), &token());
    assert_eq!(take(&out)[1]["outcome"], "not_run");
    engine.accept(json!({"type":"resume","task":"t"}), &token());
    engine.accept(step("k2", keys), &token());
    assert_eq!(take(&out).last().unwrap()["outcome"], "not_run");
    engine.accept(step("full", read), &token());
    engine.advance_demo(after_demo_step());
    engine.accept(step("k3", keys), &token());
    let fresh = take(&out).pop().unwrap();
    assert_eq!(fresh["type"], "confirm");
    assert_eq!(fresh["step_id"], "k3");
    engine.accept(answer(&fresh["id"], false), &token());
    assert_eq!(take(&out).last().unwrap()["outcome"], "not_run");
    assert!(engine.demo_timeout().is_none() && !engine.has_driver());
}

#[test]
fn scripted_drive_preserves_dry_and_guide_and_rejects_invalid_profiles() {
    for (mode, event) in [("dry", "step"), ("guide", "guide")] {
        let (mut engine, out) = harness(&["--fake", "--demo-drive"]);
        let mut start = drive();
        start["mode"] = json!(mode);
        engine.accept(start, &token());
        engine.accept(step("click", r#"computer.app("Demo").element(2).click()"#), &token());
        let events = take(&out);
        assert_eq!(events[1]["type"], event);
        assert_eq!(events.last().unwrap()["outcome"], "not_run");
        assert!(engine.demo_timeout().is_none() && !engine.has_driver());
    }
    for args in [
        vec!["--demo-drive"],
        vec!["--fake", "--demo-drive", "--private-app"],
        vec!["--fake", "--demo-drive", "--restricted"],
        vec!["--fake", "--demo-drive", "--ui-demo"],
    ] {
        let (mut engine, out) = harness(&args);
        engine.accept(drive(), &token());
        assert_eq!(take(&out)[0]["type"], "failed");
        assert!(!engine.has_driver());
    }
    let (mut engine, out) = harness(&["--fake", "--demo-drive"]);
    engine.accept(overlay_start("act"), &token());
    assert_eq!(take(&out)[0]["type"], "failed");
    assert!(!engine.has_driver());
}

#[test]
fn overlay_demo_waits_without_a_driver_and_stop_clears_the_deadline() {
    let (mut engine, out) = harness(&["--fake", "--ui-demo", "--confirm-all"]);
    let monitor = input_monitor::Monitor::new(&Invocation::bridge(std::path::Path::new(""), true, cfg!(windows)));
    let before = std::time::Instant::now();
    engine.accept(overlay_start("act"), &token());
    assert_eq!(take(&out).last().unwrap()["title"], "Reading the window");
    assert!(monitor.timeout(&engine).is_some());
    engine.advance_demo(before);
    assert!(take(&out).is_empty());
    engine.accept(json!({"dir":"command","type":"pause","task":"t"}), &token());
    assert_eq!(take(&out).last().unwrap()["type"], "paused");
    assert!(monitor.timeout(&engine).is_none());
    engine.advance_demo(after_demo_step());
    assert!(take(&out).is_empty());
    engine.accept(json!({"dir":"command","type":"resume","task":"t"}), &token());
    let prompt = take(&out).pop().unwrap();
    assert_eq!(prompt["type"], "confirm");
    engine.accept(answer(&prompt["id"], true), &token());
    assert_eq!(take(&out).last().unwrap()["title"], "Opening the File menu");
    assert!(monitor.timeout(&engine).is_some());
    engine.accept(json!({"dir":"command","type":"stop","task":"t"}), &token());
    assert_eq!(take(&out).last().unwrap()["type"], "stopped");
    assert!(monitor.timeout(&engine).is_none());
    engine.advance_demo(after_demo_step());
    assert!(take(&out).is_empty());
    assert!(!engine.has_driver());
}

#[test]
fn overlay_demo_uses_the_live_confirmation_setting_after_review() {
    let (mut engine, out) = harness(&["--fake", "--ui-demo"]);
    engine.accept(overlay_start("act"), &token());
    engine.accept(
        json!({"dir":"command","type":"input_settings","confirm_all":true}),
        &token(),
    );
    assert_eq!(take(&out).last().unwrap()["type"], "paused");
    engine.accept(json!({"dir":"command","type":"resume","task":"t"}), &token());
    let prompt = take(&out).pop().unwrap();
    assert_eq!(prompt["type"], "confirm");
    engine.accept(
        json!({"dir":"command","type":"input_settings","confirm_all":false}),
        &token(),
    );
    assert!(take(&out).iter().any(|e| e["type"] == "paused"));
    engine.accept(answer(&prompt["id"], true), &token());
    assert!(take(&out).is_empty());
    engine.accept(json!({"dir":"command","type":"resume","task":"t"}), &token());
    assert_eq!(take(&out).last().unwrap()["title"], "Opening the File menu");
    engine.advance_demo(after_demo_step());
    assert_eq!(take(&out).last().unwrap()["title"], "Clicking Export");
    assert!(!engine.has_driver());
}

#[test]
fn overlay_demo_ignores_a_stale_stop_and_matches_the_script_in_each_mode() {
    for (mode, steps, guides) in [("act", 4, 0), ("dry", 4, 0), ("guide", 2, 2)] {
        let (mut engine, out) = harness(&["--fake", "--ui-demo"]);
        let t = token();
        engine.accept(overlay_start(mode), &t);
        t.store(true, Ordering::Release);
        engine.advance_demo(after_demo_step());
        assert_eq!(out.lock().unwrap().len(), 2);
        engine.accept(json!({"dir":"command","type":"stop","task":"old"}), &token());
        for _ in 0..4 {
            engine.advance_demo(after_demo_step());
        }
        let events = take(&out);
        let end = events.last().unwrap();
        assert_eq!(end["type"], "done");
        assert_eq!(end["steps"], steps);
        assert_eq!(
            end["summary"],
            if mode == "act" {
                "Finished all 4 steps"
            } else {
                "Finished 2 of 4 steps"
            }
        );
        assert_eq!(events.iter().filter(|e| e["type"] == "guide").count(), guides);
        assert!(!events.iter().any(|e| e["type"] == "confirm"));
        assert!(engine.demo_timeout().is_none());
        assert!(!engine.has_driver());
    }
}

#[test]
fn local_demo_counts_completed_reads_separately_from_the_steps_shown() {
    // Matches bridge/tests/test_session.py for dry runs and guided input.
    for (mode, shown, steps) in [("dry", "step", 4), ("guide", "guide", 2)] {
        let (mut engine, out) = harness(&["--fake"]);
        engine.accept(
            json!({"dir":"command","type":"start","task":"t","mode":mode,"text":"check"}),
            &token(),
        );
        let events = take(&out);
        let types: Vec<_> = events.iter().map(|e| e["type"].as_str().unwrap()).collect();
        assert_eq!(
            types,
            ["thinking", "step", "thinking", shown, shown, "step", "thinking", "done"]
        );
        assert_eq!(events[1]["dry"], false);
        assert_eq!(events[5]["dry"], false);
        if mode == "dry" {
            assert_eq!(events[3]["dry"], true);
            assert_eq!(events[4]["dry"], true);
        } else {
            assert_eq!(events[3]["n"], 1);
            assert_eq!(events[4]["n"], 2);
        }
        assert_eq!(events[7]["summary"], "Finished 2 of 4 steps");
        assert_eq!(events[7]["steps"], steps);
        assert!(!engine.has_driver());
    }
}

#[test]
fn a_paced_demo_holds_each_step_and_keeps_its_own_questions() {
    for flags in [
        &["--fake", "--demo-pace"][..],
        &["--fake", "--demo-pace", "--confirm-all"],
    ] {
        let (mut engine, out) = harness(flags);
        let monitor = input_monitor::Monitor::new(&Invocation::bridge(std::path::Path::new(""), true, cfg!(windows)));
        // Just under the second that a person gets to see a step and stop it.
        let almost = || std::time::Instant::now() + std::time::Duration::from_millis(900);
        let early = almost();
        engine.accept(overlay_start("act"), &token());
        let first = take(&out);
        assert_eq!(first.last().unwrap()["title"], "Reading the window");
        assert!(monitor.timeout(&engine).is_some());
        engine.advance_demo(early);
        assert!(take(&out).is_empty());
        for title in ["Opening the File menu", "Clicking Export"] {
            engine.advance_demo(after_demo_step());
            let prompt = take(&out).pop().unwrap();
            assert_eq!(prompt["type"], "confirm");
            assert_eq!(prompt["question"], format!("Demo: {title}?"));
            assert_eq!(prompt["allow"], "Allow");
            // Only the question's own deadline runs now.
            assert!(engine.demo_timeout().is_none());
            let early = almost();
            engine.accept(answer(&prompt["id"], true), &token());
            let shown = take(&out);
            assert_eq!(shown.last().unwrap()["title"], title);
            assert!(engine.demo_timeout().is_some());
            engine.advance_demo(early);
            assert!(take(&out).is_empty());
        }
        engine.advance_demo(after_demo_step());
        assert_eq!(take(&out).last().unwrap()["title"], "Checking the saved file");
        engine.advance_demo(after_demo_step());
        let end = take(&out).pop().unwrap();
        assert_eq!(
            (&end["type"], &end["summary"]),
            (&json!("done"), &json!("Finished all 4 steps"))
        );
        assert!(monitor.timeout(&engine).is_none() && !engine.has_driver());
    }
}

#[test]
fn a_changed_setting_never_takes_the_questions_from_a_paced_demo() {
    let (mut engine, out) = harness(&["--fake", "--demo-pace"]);
    engine.accept(overlay_start("act"), &token());
    assert_eq!(take(&out).last().unwrap()["type"], "step");
    engine.accept(
        json!({"dir":"command","type":"input_settings","confirm_all":false,"confirm_risky":false}),
        &token(),
    );
    assert_eq!(take(&out).last().unwrap()["type"], "paused");
    for _ in 0..2 {
        engine.accept(json!({"dir":"command","type":"resume","task":"t"}), &token());
        let prompt = take(&out).pop().unwrap();
        assert_eq!(prompt["question"], "Demo: Opening the File menu?");
        // A pause withdraws the question. The next one is new.
        engine.accept(json!({"dir":"command","type":"pause","task":"t"}), &token());
        assert_eq!(take(&out).last().unwrap()["type"], "paused");
        engine.accept(answer(&prompt["id"], true), &token());
        assert!(take(&out).is_empty());
    }
    assert!(!engine.has_driver());
}

#[test]
fn a_paced_demo_stops_between_its_steps_in_each_mode() {
    for mode in ["act", "dry", "guide"] {
        let (mut engine, out) = harness(&["--fake", "--demo-pace"]);
        engine.accept(overlay_start(mode), &token());
        let events = take(&out);
        let types: Vec<_> = events.iter().map(|e| e["type"].as_str().unwrap()).collect();
        assert_eq!(types, ["thinking", "step"]);
        engine.accept(json!({"dir":"command","type":"stop","task":"t"}), &token());
        assert_eq!(take(&out).last().unwrap()["type"], "stopped");
        engine.advance_demo(after_demo_step());
        assert!(take(&out).is_empty());
        assert!(engine.demo_timeout().is_none() && !engine.has_driver());
    }
}

#[test]
fn scripted_agent_requires_two_distinct_approvals_and_never_performs_input() {
    let (mut engine, out) = harness(&["--fake", "--confirm-all"]);
    let t = token();
    engine.accept(
        json!({"dir":"command","type":"start","task":"t","mode":"act","text":"Export"}),
        &t,
    );
    let first = take(&out);
    let id = first.last().unwrap()["id"].clone();
    assert_eq!(first.last().unwrap()["type"], "confirm");
    engine.accept(answer(&id, true), &t);
    let second = take(&out);
    let next = &second.last().unwrap()["id"];
    assert_ne!(*next, id);
    engine.accept(answer(&id, true), &t);
    assert!(take(&out).is_empty());
    engine.accept(answer(next, false), &t);
    let events = take(&out);
    assert_eq!(events.last().unwrap()["type"], "done");
    assert_eq!(events.last().unwrap()["steps"], 3);
}

#[test]
fn drive_validates_data_and_requires_a_new_observation_before_input() {
    let (mut engine, out) = harness(&[]);
    let t = token();
    engine.accept(drive(), &t);
    take(&out);
    for (i, code) in [
        "computer.read(); computer.click(at=(1, 1))",
        "computer.click(at=(2, 2))",
        "computer.app('A').element(7).click()",
        "computer.read(view='tree')",
    ]
    .iter()
    .enumerate()
    {
        engine.accept(step(&i.to_string(), code), &t);
        assert_eq!(take(&out)[0]["outcome"], "not_run");
    }
    engine.accept(step("read", "computer.read()"), &t);
    let prompt = take(&out);
    assert_eq!(prompt[0]["type"], "confirm");
    assert_eq!(prompt[0]["step_id"], "read");
    engine.accept(answer(&prompt[0]["id"], false), &t);
    assert_eq!(take(&out).last().unwrap()["outcome"], "not_run");
    engine.accept(step("read", "computer.read()"), &t);
    assert_eq!(take(&out)[0]["outcome"], "not_run");
}

#[test]
fn local_stream_requires_a_named_monitored_drive_read_and_its_own_consent() {
    for (opt_in, watch, mode, app, expected) in [
        (true, true, "act", true, true),
        (false, true, "act", true, false),
        (true, false, "act", true, false),
        (true, true, "dry", true, false),
        (true, true, "act", false, false),
    ] {
        let (mut engine, out) = harness(&[]);
        if opt_in {
            engine.captures = Some(Arc::new(|task, step| {
                assert_eq!((task, step), ("t", "request"));
                Some(token())
            }));
        }
        let mut spec = Invocation::bridge(std::path::Path::new("unused"), false, cfg!(windows));
        if !watch {
            spec.args.push("--no-pause-on-input".into());
        }
        let mut monitor = input_monitor::Monitor::new(&spec);
        let t = token();
        let mut start = drive();
        start["mode"] = json!(mode);
        engine.accept(start, &t);
        take(&out);
        let code = if app {
            r#"computer.app("Display").read(view="image")"#
        } else {
            "computer.read()"
        };
        monitor.accept(
            &mut engine,
            Message {
                command: step("request", code),
                cancelled: t.clone(),
            },
        );
        let events = take(&out);
        let prompt = events[0]["question"].as_str().expect("expected an approval request");
        assert_eq!(prompt.contains("3 local frames"), expected);
        if expected {
            assert!(prompt.contains("Display") && prompt.contains("last frame"));
        }
        engine.accept(answer(&events[0]["id"], false), &t);
        assert_eq!(take(&out).last().unwrap()["outcome"], "not_run");
        assert!(!engine.has_driver());
    }
}

#[test]
fn revoked_stream_consent_cannot_start_the_desktop() {
    let (mut engine, out) = harness(&[]);
    let revoked = token();
    let signal = revoked.clone();
    engine.captures = Some(Arc::new(move |_, _| Some(signal.clone())));
    let spec = Invocation::bridge(std::path::Path::new("unused"), false, cfg!(windows));
    let mut monitor = input_monitor::Monitor::new(&spec);
    let t = token();
    engine.accept(drive(), &t);
    take(&out);
    let mut send = |command| {
        monitor.accept(
            &mut engine,
            Message {
                command,
                cancelled: t.clone(),
            },
        )
    };
    send(step("once", r#"computer.app("Display").read(view="both")"#));
    let prompt = take(&out);
    assert!(prompt[0]["question"].as_str().unwrap().contains("3 local frames"));
    revoked.store(true, Ordering::Release);
    send(answer(&prompt[0]["id"], true));
    let events = take(&out);
    assert_eq!(events.last().unwrap()["outcome"], "not_run");
    assert!(!events.iter().any(|v| v["type"] == "step"));
    assert!(!engine.has_driver());
}

#[test]
fn visual_plan_reads_and_foreground_listing_have_distinct_consent() {
    let (mut engine, out) = harness(&[]);
    let t = token();
    engine.accept(drive(), &t);
    take(&out);
    for (id, code, scope) in [
        (
            "ocr",
            r#"computer.app("Display").read(view="tree", full=True)"#,
            "text recognized locally",
        ),
        ("both", r#"computer.app("Display").read(view="both")"#, "image and text"),
        ("image", r#"computer.app("Display").read(view="image")"#, "window image"),
        ("list", "computer.list_apps()", "names of all running apps"),
    ] {
        let mut request = step(id, code);
        request["risky"] = json!(false);
        engine.accept(request, &t);
        let prompt = take(&out);
        assert_eq!(prompt[0]["type"], "confirm");
        assert_eq!(prompt[0]["step_id"], id);
        assert!(prompt[0]["question"].as_str().unwrap().contains(scope));
        engine.accept(answer(&prompt[0]["id"], false), &t);
        assert_eq!(take(&out).last().unwrap()["outcome"], "not_run");
        assert!(!engine.has_driver());
    }
}

#[test]
fn only_a_plan_may_check_its_previously_approved_window() {
    let (mut engine, out) = harness(&[]);
    let t = token();
    engine.accept(drive(), &t);
    take(&out);
    let check = r#"print(computer.list_windows(app_name="Display"))"#;
    for (id, code, risk, requires_read) in [
        ("plain", check, None, false),
        ("marked", check, Some(true), false),
        ("valid", check, Some(false), true),
        (
            "expression",
            r#"print(computer.list_windows(app_name="Display"+""))"#,
            Some(false),
            false,
        ),
        (
            "quoted",
            "print(computer.list_windows(app_name='Display'))",
            Some(false),
            false,
        ),
        (
            "escape",
            r#"print(computer.list_windows(app_name="D\u0069splay"))"#,
            Some(false),
            false,
        ),
        (
            "extra",
            r#"print(computer.list_windows(app_name="Display")); computer.read()"#,
            Some(false),
            false,
        ),
    ] {
        let mut request = step(id, code);
        if let Some(risk) = risk {
            request["risky"] = json!(risk);
        }
        engine.accept(request, &t);
        let denied = take(&out);
        assert_eq!(denied[0]["outcome"], "not_run");
        assert_eq!(
            denied[0]["note"].as_str().unwrap().contains("observation"),
            requires_read
        );
        assert!(!engine.has_driver());
    }
}

#[test]
fn native_scroll_drag_and_ocr_targets_require_observation_before_consent() {
    let (mut engine, out) = harness(&[]);
    let t = token();
    engine.accept(drive(), &t);
    take(&out);
    for (id, code) in [
        ("scroll", r#"computer.scroll("down", at=(20, 30), pages=0.5)"#),
        ("drag", "computer.drag((20, 30), (25, 35))"),
        ("click", r#"computer.app("Display").element(1).click()"#),
        ("type", r#"computer.app("Display").element(1).type_text("demo")"#),
    ] {
        engine.accept(step(id, code), &t);
        let refused = take(&out);
        assert_eq!(refused[0]["outcome"], "not_run");
        assert!(refused[0]["note"].as_str().unwrap().contains("observation"));
        assert!(!engine.has_driver());
    }
}

#[test]
fn stop_pause_settings_and_private_mode_revoke_approval() {
    for control in ["stop", "pause", "input_settings", "private_mode", "set_mode"] {
        let (mut engine, out) = harness(&[]);
        let t = token();
        engine.accept(drive(), &t);
        engine.accept(step("a", "computer.app('Editor').read()"), &t);
        let question = take(&out).pop().unwrap();
        assert_eq!(question["type"], "confirm");
        engine.accept(
            json!({"dir":"command","type":control,"task":"t","on":true,"mode":"dry"}),
            &t,
        );
        let revoked = take(&out);
        assert!(revoked.iter().any(|v| v["id"] == "a" && v["outcome"] != "ran"));
        engine.accept(answer(&question["id"], true), &t);
        assert!(take(&out).is_empty());
    }
}

#[test]
fn cold_drive_refuses_unavailable_policy_and_private_modes() {
    for flags in [vec!["--restricted"], vec!["--private-app", "Editor"]] {
        let (mut engine, out) = harness(&flags);
        engine.accept(drive(), &token());
        assert_eq!(take(&out)[0]["type"], "failed");
    }
    let (mut engine, out) = harness(&[]);
    let mut m = drive();
    m["background"] = json!(true);
    engine.accept(m, &token());
    assert_eq!(take(&out)[0]["type"], "failed");
}

#[test]
fn only_the_correct_task_can_release_a_waiting_step() {
    let (mut engine, out) = harness(&["--fake"]);
    let t = token();
    engine.accept(drive(), &t);
    engine.accept(step("a", "computer.click(at=(10, 20))"), &t);
    let prompt = take(&out).pop().unwrap();
    let mut response = answer(&prompt["id"], true);
    response["task"] = json!("other");
    engine.accept(response, &t);
    assert!(take(&out).is_empty());
    engine.accept(answer(&prompt["id"], true), &Arc::new(AtomicBool::new(true)));
    let events = take(&out);
    assert_eq!(events.last().unwrap()["outcome"], "not_run");
    assert!(!events.iter().any(|e| e["type"] == "step"));
}

#[test]
fn dry_and_guide_never_send_input_and_no_model_is_contacted_on_refusal() {
    for mode in ["dry", "guide"] {
        let (mut engine, out) = harness(&[]);
        let mut m = drive();
        m["mode"] = json!(mode);
        engine.accept(m, &token());
        take(&out);
        for (id, code) in [
            ("input", "computer.press_key('enter')"),
            ("drag", "computer.drag((20, 30), (25, 35))"),
        ] {
            engine.accept(step(id, code), &token());
            let events = take(&out);
            if mode == "guide" {
                assert_eq!(events[0]["type"], "guide");
                assert_eq!(events[0]["shape"], "none");
                assert_eq!(events[0]["title"], "Check");
            } else {
                assert_eq!(events[0]["type"], "step");
                assert_eq!(events[0]["dry"], true);
            }
            let reply = events.last().unwrap();
            assert_eq!(reply["outcome"], "not_run");
            assert_eq!(reply["is_error"], false);
            assert_eq!(
                reply["note"],
                if mode == "dry" {
                    crate::mcp_native::DRY
                } else {
                    crate::mcp_native::GUIDE
                }
            );
            assert!(!engine.has_driver());
        }
    }
    let (mut engine, out) = harness(&[]);
    engine.accept(
        json!({"dir":"command","type":"start","task":"t","mode":"act","text":"check"}),
        &token(),
    );
    let consent = take(&out).pop().unwrap();
    assert_eq!(consent["type"], "confirm");
    engine.accept(answer(&consent["id"], false), &token());
    assert_eq!(take(&out)[0]["type"], "stopped");
}

#[test]
fn duplicate_json_keys_do_not_enter_the_queue() {
    let invocation = Invocation::bridge(std::path::Path::new("absent"), true, cfg!(windows));
    let mut worker = Backend::start(&invocation, |_| panic!("no event"), || {}).unwrap();
    let line = r#"{"dir":"command","type":"start","type":"stop","task":"t"}"#;
    assert_eq!(worker.send(line).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
    assert!(worker.send(&drive().to_string()).is_err());
}

#[test]
fn cold_drive_cannot_touch_the_process_backend_or_skip_point_safety() {
    use crate::agent::Agent;
    let (tx, rx) = mpsc::channel();
    let agent = Agent::new(
        || panic!("a native task must not touch the old bridge"),
        Arc::new(move |line| {
            let _ = tx.send(parse_json(line.as_bytes()).unwrap());
        }),
    )
    .with_drive(|_| {
        Some(invocation(
            std::path::Path::new("absent"),
            &crate::settings::Settings {
                model: crate::model_ref::ModelRef::parse("ollama/drive").unwrap(),
                ..Default::default()
            },
            false,
            false,
        ))
    });
    let receive = || rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
    agent.send(&drive().to_string());
    assert_eq!(receive()["type"], "thinking");
    agent.send(&step("point", "computer.point((100, 100))").to_string());
    let refused = receive();
    assert_eq!(refused["outcome"], "not_run");
    assert!(refused["note"].as_str().unwrap().contains("observation"));
    agent.send(&step("read", "computer.read()").to_string());
    assert_eq!(receive()["type"], "confirm");
    agent.send(&json!({"dir":"command","type":"stop","task":"t"}).to_string());
    assert_eq!(receive()["outcome"], "stopped");
    assert_eq!(receive()["type"], "stopped");
}

#[test]
fn private_drive_checks_a_fresh_task_after_an_app_change_without_opening_any_device() {
    use crate::agent::Agent;
    let (tx, rx) = mpsc::channel();
    let selected = Arc::new(Mutex::new("Notes"));
    let picker = selected.clone();
    let agent = Agent::new(
        || panic!("unexpected interpreter"),
        Arc::new(move |line| {
            tx.send(parse_json(line.as_bytes()).unwrap()).unwrap();
        }),
    )
    .with_drive(move |_| {
        Some(private_drive::launch(
            std::path::Path::new("absent-test-runtime"),
            *picker.lock().unwrap(),
        ))
    })
    .with_capture_source(Arc::new(|_, _| panic!("unexpected frame burst")));
    let receive = || rx.recv_timeout(std::time::Duration::from_secs(4)).unwrap();
    agent.send_remote(&drive().to_string());
    assert_eq!(receive()["type"], "thinking");
    agent.send(&step("one", "computer.app('Notes').read()").to_string());
    let pending = receive();
    assert_eq!(pending["type"], "confirm");
    assert!(pending["id"].as_str().unwrap().starts_with("native-private-"));
    assert!(pending.get("client_form").is_none());
    *selected.lock().unwrap() = "Mail";
    agent.cancel_drive();
    let revoked = receive();
    assert_eq!(revoked["id"], "one");
    assert_ne!(revoked["outcome"], "ran");
    assert_eq!(revoked["content"], json!([]));
    assert_eq!(receive()["type"], "stopped");
    agent.send_remote(&drive().to_string());
    assert_eq!(receive()["type"], "thinking");
    agent.send(&step("one", "computer.app('Notes').read()").to_string());
    let refusal = receive();
    assert_eq!(refusal["note"], private_drive::REFUSAL);
    agent.send(&step("two", "computer.app('Mail').read(view=\"image\")").to_string());
    let next = receive();
    assert_eq!(next["type"], "confirm");
    assert_ne!(next["id"], pending["id"]);
    agent.send(&answer(&pending["id"], false).to_string());
    agent.send(&answer(&next["id"], false).to_string());
    assert_eq!(receive()["type"], "thinking");
    assert_eq!(receive()["outcome"], "not_run");
    agent.send(&json!({"dir":"command","type":"finish","task":"t","summary":"Finished"}).to_string());
    assert_eq!(receive()["type"], "done");
    assert!(!agent.is_busy());
}

#[test]
fn app_backend_finishes_drive_without_an_interpreter() {
    use crate::agent::Agent;
    let (tx, rx) = mpsc::channel();
    let agent = Agent::new(
        || {
            invocation(
                std::path::Path::new("absent-test-runtime"),
                &crate::settings::Settings::default(),
                true,
                false,
            )
        },
        Arc::new(move |line| {
            let _ = tx.send(parse_json(line.as_bytes()).unwrap());
        }),
    );
    let receive = || rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    agent.send(&drive().to_string());
    assert_eq!(receive()["type"], "thinking");
    assert!(agent.is_busy());
    agent.send(&step("read", "computer.read()").to_string());
    assert_eq!(receive()["type"], "step");
    assert_eq!(receive()["type"], "thinking");
    assert_eq!(receive()["outcome"], "ran");
    agent.send(&json!({"dir":"command","type":"finish","task":"t","summary":"Finished"}).to_string());
    assert_eq!(receive()["type"], "done");
    assert!(!agent.is_busy());
}

#[test]
fn restricted_launch_never_opens_the_driver_or_falls_back_to_a_child() {
    use crate::settings::Settings;
    let dir = std::path::Path::new("absent");
    for (settings, policy) in [
        (Settings::default(), true),
        (
            Settings {
                private_mode: true,
                ..Settings::default()
            },
            false,
        ),
        (
            Settings {
                voice_on: Some(true),
                ..Settings::default()
            },
            false,
        ),
        (
            Settings {
                mic_on: true,
                ..Settings::default()
            },
            false,
        ),
    ] {
        let config = invocation(dir, &settings, false, policy);
        assert!(selected(&config));
        assert!(config
            .env
            .iter()
            .all(|(name, _)| matches!(name.as_str(), "VAYUN_PROVIDER" | "VAYUN_MODEL")));
        let (tx, rx) = mpsc::channel();
        let mut engine = session::Engine::new(config, move |line| tx.send(line).unwrap());
        engine.accept(drive(), &token());
        assert_eq!(parse_json(rx.try_recv().unwrap().as_bytes()).unwrap()["type"], "failed");
        assert!(!engine.has_driver());
    }
    let mut bridge = Invocation::bridge(dir, false, cfg!(windows));
    bridge.args.extend(["--private-app".into(), "--native-agent".into()]);
    assert!(!selected(&bridge));
}

#[test]
fn local_handoff_pause_revokes_consent_and_resume_needs_a_new_answer() {
    for control in ["pause", "input_settings", "hands_off"] {
        let (mut engine, out) = harness(&[]);
        let mut start = drive();
        start["type"] = json!("start");
        engine.accept(start, &token());
        let old = take(&out).pop().unwrap();
        assert_eq!(old["type"], "confirm");
        assert!(engine.watching_input(true));
        if control == "hands_off" {
            engine.pause_for_input();
        } else {
            engine.accept(answer(&old["id"], true), &Arc::new(AtomicBool::new(true)));
            assert!(take(&out).is_empty());
            engine.accept(json!({"type":control,"task":"t"}), &token());
        }
        assert_eq!(take(&out)[0]["type"], "paused");
        engine.accept(json!({"type":"pause","task":"t"}), &token());
        engine.accept(answer(&old["id"], true), &token());
        assert!(take(&out).is_empty());
        engine.accept(json!({"type":"resume","task":"t"}), &token());
        let resumed = take(&out);
        assert_eq!(resumed[0]["type"], "resumed");
        let fresh = resumed.last().unwrap();
        assert_eq!(fresh["type"], "confirm");
        assert_eq!(fresh["question"], old["question"]);
        assert_ne!(fresh["id"], old["id"]);
        engine.accept(answer(&old["id"], true), &token());
        assert!(take(&out).is_empty());
        engine.accept(answer(&fresh["id"], false), &token());
        assert_eq!(take(&out)[0]["type"], "stopped");
        assert!(!engine.has_driver());
    }
}

#[test]
fn local_handoff_restricted_changes_end_the_task_and_revoke_all_consent() {
    for control in [
        json!({"type":"private_mode","on":true}),
        json!({"type":"set_mode","mode":"dry"}),
        json!({"type":"set_mode","mode":"act","background":true}),
    ] {
        let (mut engine, out) = harness(&[]);
        let mut start = drive();
        start["type"] = json!("start");
        engine.accept(start, &token());
        let prompt = take(&out).pop().unwrap();
        engine.accept(json!({"type":"pause","task":"t"}), &token());
        assert_eq!(take(&out)[0]["type"], "paused");
        engine.accept(control, &token());
        assert_eq!(take(&out)[0]["type"], "failed");
        engine.accept(json!({"type":"resume","task":"t"}), &token());
        engine.accept(answer(&prompt["id"], true), &token());
        assert!(take(&out).is_empty());
        assert!(!engine.has_driver());
    }
}

#[test]
fn local_demo_settings_revoke_the_pending_click_until_explicit_review() {
    let (mut engine, out) = harness(&["--fake"]);
    let mut start = drive();
    start["type"] = json!("start");
    engine.accept(start, &token());
    let pending = take(&out).pop().unwrap();
    assert_eq!(pending["type"], "confirm");
    engine.accept(
        json!({"dir":"command","type":"input_settings","pause_on_input":true,"confirm_all":true}),
        &token(),
    );
    let paused = take(&out);
    assert_eq!(paused[0]["type"], "paused");
    assert_eq!(paused[0]["resumable"], true);
    // A thinking event *during* the pause clears the overlay's resumeTo
    // prompt, so the revoked question cannot flash back into view on resume.
    assert_eq!(paused[1]["type"], "thinking");
    engine.accept(answer(&pending["id"], true), &token());
    assert!(take(&out).is_empty());
    engine.accept(json!({"type":"resume","task":"t"}), &token());
    let events = take(&out);
    assert_eq!(events[0]["type"], "resumed");
    let fresh = events.last().unwrap();
    assert_eq!(fresh["type"], "confirm");
    assert_eq!(fresh["question"], pending["question"]);
    assert_ne!(fresh["id"], pending["id"]);
    engine.accept(answer(&pending["id"], true), &token());
    assert!(take(&out).is_empty());
    assert!(!engine.has_driver());
}

#[test]
fn local_handoff_declines_steering_and_holds_the_original_goal_for_review() {
    for flags in [vec![], vec!["--fake"]] {
        let (mut engine, out) = harness(&flags);
        let mut start = drive();
        start["type"] = json!("start");
        engine.accept(start, &token());
        let pending = take(&out).pop().unwrap();
        let steer = json!({"dir":"command","type":"follow_up","task":"t","steer":true,"text":"changed goal"});
        let declined = json!({"dir":"event","type":"steer","task":"t","state":"not_taken"});
        let mut other = steer.clone();
        other["task"] = json!("other");
        engine.accept(other, &token());
        assert!(take(&out).is_empty());
        engine.accept(steer.clone(), &token());
        let paused = take(&out);
        assert_eq!(paused[0], declined);
        assert_eq!(paused[1]["type"], "paused");
        assert_eq!(paused[1]["resumable"], true);
        assert_eq!(paused[2]["type"], "thinking");
        assert!(!json!(paused).to_string().contains("changed goal"));
        engine.accept(steer, &token());
        assert_eq!(take(&out), vec![declined]);
        engine.accept(answer(&pending["id"], true), &token());
        assert!(take(&out).is_empty());
        engine.accept(json!({"type":"resume","task":"t"}), &token());
        let events = take(&out);
        assert_eq!(events[0]["type"], "resumed");
        let fresh = events.last().unwrap();
        assert_eq!(fresh["type"], "confirm");
        assert_eq!(fresh["question"], pending["question"]);
        assert_ne!(fresh["id"], pending["id"]);
        engine.accept(answer(&pending["id"], true), &token());
        assert!(take(&out).is_empty());
        engine.accept(json!({"type":"stop","task":"t"}), &token());
        assert_eq!(take(&out)[0]["type"], "stopped");
        assert!(!engine.has_driver());
    }
}

#[test]
fn local_demo_pause_does_not_skip_a_simulated_click_or_reuse_its_consent() {
    let (mut engine, out) = harness(&["--fake"]);
    let mut start = drive();
    start["type"] = json!("start");
    engine.accept(start, &token());
    let prompt = take(&out).pop().unwrap();
    engine.accept(json!({"type":"pause","task":"t"}), &token());
    assert_eq!(take(&out)[0]["type"], "paused");
    engine.accept(json!({"type":"resume","task":"t"}), &token());
    let fresh = take(&out).pop().unwrap();
    assert_eq!(fresh["type"], "confirm");
    assert_eq!(fresh["question"], prompt["question"]);
    assert_ne!(fresh["id"], prompt["id"]);
    engine.accept(answer(&prompt["id"], true), &token());
    assert!(take(&out).is_empty());
    engine.accept(answer(&fresh["id"], true), &token());
    let second = take(&out).pop().unwrap();
    assert_ne!(second["question"], prompt["question"]);
    engine.accept(answer(&second["id"], true), &token());
    let done = take(&out).pop().unwrap();
    assert_eq!(done["summary"], "Finished all 4 steps");
    assert!(!engine.has_driver());
}

#[test]
fn local_planner_needs_two_separate_permissions_before_it_can_read() {
    use std::io::BufReader;
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let config = Invocation {
        program: Default::default(),
        args: vec!["--native-agent".into()],
        cwd: "no-driver".into(),
        env: vec![
            ("VAYUN_PROVIDER".into(), "custom".into()),
            ("VAYUN_MODEL".into(), "local-test".into()),
            ("VAYUN_API_BASE".into(), url),
        ],
    };
    let (tx, rx) = mpsc::channel();
    let mut backend = Backend::start(
        &config,
        move |line| {
            let _ = tx.send(parse_json(line.as_bytes()).unwrap());
        },
        || {},
    )
    .unwrap();
    let receive = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let start = json!({"dir":"command","type":"start","task":"t","mode":"act","text":"check demo"});
    backend.send(&start.to_string()).unwrap();
    assert_eq!(receive()["type"], "thinking");
    let ask = receive();
    assert_eq!(ask["type"], "confirm");
    assert!(matches!(listener.accept(),Err(e) if e.kind()==io::ErrorKind::WouldBlock));
    backend.send(&answer(&ask["id"], true).to_string()).unwrap();
    let accept = || {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match listener.accept() {
                Ok((s, _)) => break s,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => panic!("No request to the local fixture"),
            }
        }
    };
    let mut socket = accept();
    socket.set_nonblocking(false).unwrap();
    socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut reader = BufReader::new(&mut socket);
    let mut header = String::new();
    let mut length = None;
    loop {
        header.clear();
        assert!(reader.read_line(&mut header).unwrap() > 0);
        if header == "\r\n" {
            break;
        }
        let lower = header.to_ascii_lowercase();
        assert!(!lower.starts_with("authorization:"));
        if lower.starts_with("post ") {
            assert!(lower.starts_with("post /v1/chat/completions "));
        }
        if let Some(raw) = lower.strip_prefix("content-length:") {
            length = Some(raw.trim().parse::<usize>().unwrap());
        }
    }
    let mut body = vec![0; length.filter(|value| *value < 32 * 1024).unwrap()];
    reader.read_exact(&mut body).unwrap();
    let request = parse_json(&body).unwrap();
    assert_eq!(request["model"], "local-test");
    let message = request["messages"][1]["content"].as_str().unwrap();
    assert_eq!(
        parse_json(message.as_bytes()).unwrap(),
        json!({"goal":"check demo","recent_steps":[]})
    );
    let content = json!({"action":{"version":1,"kind":"read","app":"Demo"}}).to_string();
    let reply =
        json!({"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":content}}]}).to_string();
    write!(
        socket,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        reply.len(),
        reply
    )
    .unwrap();
    let read = receive();
    assert_eq!(read["type"], "confirm");
    assert_ne!(ask["id"], read["id"]);
    backend.send(r#"{"dir":"command","type":"pause","task":"t"}"#).unwrap();
    assert_eq!(receive()["type"], "paused");
    backend.send(r#"{"dir":"command","type":"resume","task":"t"}"#).unwrap();
    assert_eq!(receive()["type"], "resumed");
    let fresh = receive();
    assert_eq!(fresh["type"], "confirm");
    assert_eq!(fresh["question"], read["question"]);
    assert_ne!(fresh["id"], read["id"]);
    backend.send(&answer(&read["id"], false).to_string()).unwrap();
    backend
        .send(r#"{"dir":"command","type":"set_live_voice","on":false}"#)
        .unwrap();
    assert_eq!(receive()["type"], "live_voice");
    backend.send(&answer(&fresh["id"], false).to_string()).unwrap();
    assert_eq!(receive()["type"], "stopped");
    assert!(matches!(listener.accept(),Err(e) if e.kind()==io::ErrorKind::WouldBlock));

    // A pause during model I/O has no pending user decision to resume. The
    // request may have been received, so only a new yes may send another.
    backend.send(&start.to_string()).unwrap();
    assert_eq!(receive()["type"], "thinking");
    let ask = receive();
    assert_eq!(ask["type"], "confirm");
    backend.send(&answer(&ask["id"], true).to_string()).unwrap();
    let _stalled = accept();
    backend.send(r#"{"dir":"command","type":"pause","task":"t"}"#).unwrap();
    assert_eq!(receive()["type"], "paused");
    backend.send(&answer(&ask["id"], true).to_string()).unwrap();
    backend.send(r#"{"dir":"command","type":"resume","task":"t"}"#).unwrap();
    assert_eq!(receive()["type"], "resumed");
    let next = receive();
    assert_eq!(next["type"], "confirm");
    assert_ne!(next["id"], ask["id"]);
    let question = next["question"].as_str().unwrap();
    let first = ask["question"].as_str().unwrap();
    assert!(question.contains("may have been received") && question.contains("39 of 40 requests are left"));
    assert!(question.ends_with(first), "the same request needs the same disclosure");
    assert!(matches!(listener.accept(),Err(e) if e.kind()==io::ErrorKind::WouldBlock));
    backend.send(&answer(&next["id"], false).to_string()).unwrap();
    assert_eq!(receive()["type"], "stopped");
    assert!(matches!(listener.accept(),Err(e) if e.kind()==io::ErrorKind::WouldBlock));
}

#[test]
fn thai_input_uses_the_same_character_limit_as_mcp_and_stays_out_of_preview() {
    let (mut engine, out) = harness(&[]);
    let mut start = drive();
    start["mode"] = json!("dry");
    engine.accept(start, &token());
    take(&out);
    let text = "ก".repeat(180);
    let code = format!("computer.app(\"Demo\").type_text(\"{text}\")");
    engine.accept(step("p", &code), &token());
    let events = take(&out);
    assert_eq!(events.last().unwrap()["note"], crate::mcp_native::DRY);
    assert!(!json!(events).to_string().contains(&text));
    assert!(!engine.has_driver());
}
