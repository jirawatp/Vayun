use super::*;
use serde_json::json;
use std::sync::Mutex;

type Events = Arc<Mutex<Vec<Value>>>;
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
        "computer.app('A').read(view='tree')",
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
        engine.accept(step("input", "computer.press_key('enter')"), &token());
        assert_eq!(take(&out).last().unwrap()["outcome"], "not_run");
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
    .with_drive(|| {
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
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut socket = loop {
        match listener.accept() {
            Ok((s, _)) => break s,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => panic!("No request to the local fixture"),
        }
    };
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
    backend.send(&answer(&read["id"], false).to_string()).unwrap();
    assert_eq!(receive()["type"], "stopped");
    assert!(matches!(listener.accept(),Err(e) if e.kind()==io::ErrorKind::WouldBlock));
}
