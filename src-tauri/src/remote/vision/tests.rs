use super::*;
use crate::remote::{parse_action, status::StatusChecks};
use std::io::Write;
use std::net::TcpStream;
use std::sync::mpsc;

const FIXTURE: &str = include_str!("../../../../protocol/mcp-vision.jsonl");
const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
const CODE: &str = r#"computer.app("Notes").read(view="image")"#;
const BODY: &str = "Window 0: \"Example\", App: \"Notes\"; computer.app('instance:1').read(window=0).\nImage: Window 0\nImage note (Window 0): Window state (independent samples during capture): onScreen=true; ownerForeground=false.";
const CAPTION: &str =
    "Image 1.1\nImage: window 1x1 px\nWindow reference: 0\nDisplayed pixels from top-left (x right, y down).";

fn input() -> VisionCheck {
    let request = parse_action(FIXTURE.lines().next().unwrap()).unwrap();
    assert!(request.overlay_request().is_none() && request.worker_line().is_none());
    let RemoteAction::Vision(check) = request else { panic!() };
    check
}

fn settings() -> Settings {
    Settings {
        mcp_enabled: true,
        local_decision_model: true,
        decision_vision: true,
        decision_provider: "ollama".into(),
        decision_model: "fixture".into(),
        ..Settings::default()
    }
}

fn code(text: &str) -> RemoteAction {
    let check = input();
    RemoteAction::Step {
        task: check.task,
        id: check.step,
        title: "Observe".into(),
        code: text.into(),
        risky: Some(false),
    }
}

fn observation() -> Value {
    json!({"dir":"reply","type":"step_result","id":input().step,"outcome":"ran","is_error":false,"note":"",
        "content":[{"type":"text","text":BODY},{"type":"text","text":CAPTION},
                   {"type":"image","mimeType":"image/png","data":PIXEL}]})
}

fn deliver(checks: &mut StatusChecks, s: &Settings, action: RemoteAction) {
    checks.configure(s);
    checks.step(&action);
    checks.answered(&input().step, &observation().to_string());
}

#[test]
fn schema_gives_no_control_to_the_provider_or_socket() {
    let request = input();
    let reply: Value = serde_json::from_str(&request.result(2)).unwrap();
    assert_eq!(
        reply,
        serde_json::from_str::<Value>(FIXTURE.lines().nth(1).unwrap()).unwrap()
    );
    assert!(parse_action(&reply.to_string()).is_none());
    assert!(!format!("{request:?}").contains(&request.goal));
    for index in [-55, 0, 1, 2, 3, 70] {
        let parsed: Value = serde_json::from_str(&request.result(index)).unwrap();
        assert_eq!(parsed["choice"], if (0..=2).contains(&index) { index } else { -1 });
    }
    let raw: Value = serde_json::from_str(FIXTURE.lines().next().unwrap()).unwrap();
    for (key, bad) in [
        ("step", json!("s")),
        ("goal", json!(" ")),
        ("address", json!("https://example.test")),
        ("image", json!("forged")),
        ("model", json!("other")),
        ("options", json!([])),
        ("options", json!(vec![raw["options"][0].clone(); 7])),
    ] {
        let mut value = raw.clone();
        value[key] = bad;
        assert!(parse_action(&value.to_string()).is_none());
    }
    for (key, bad) in [
        ("kind", "code"),
        ("when", "\n"),
        ("text", "other"),
        ("allow", "yes"),
        ("code", "cmd"),
    ] {
        let mut value = raw.clone();
        value["options"][0][key] = bad.into();
        assert!(parse_action(&value.to_string()).is_none());
    }
}

#[test]
fn requires_both_switches_and_a_plan_read_of_one_specific_window() {
    let mut checks = StatusChecks::default();
    let check = input();
    for s in [
        Settings {
            private_mode: true,
            ..settings()
        },
        Settings {
            mcp_enabled: false,
            ..settings()
        },
        Settings {
            local_decision_model: false,
            ..settings()
        },
        Settings {
            decision_vision: false,
            ..settings()
        },
        Settings {
            decision_provider: "builtin".into(),
            ..settings()
        },
        Settings {
            decision_model: String::new(),
            ..settings()
        },
    ] {
        deliver(&mut checks, &s, code(CODE));
        assert!(checks.vision.read.is_none());
    }
    for read in [
        r#"computer.read(view="image")"#,
        r#"computer.app(2).read(view="image")"#,
        r#"computer.app("Other").read(view="image")"#,
        r#"computer.app("Notes").read()"#,
        r#"computer.app("Other"); computer.app("Notes").read(view="image")"#,
    ] {
        deliver(&mut checks, &settings(), code(read));
        assert!(checks.vision.take(&check, 1, Instant::now()).is_none());
    }
    let mut ordinary = code(CODE);
    if let RemoteAction::Step { risky, .. } = &mut ordinary {
        *risky = None;
    }
    deliver(&mut checks, &settings(), ordinary);
    assert!(checks.vision.read.is_none());
}

#[test]
fn only_one_onscreen_window_and_one_image_can_leave() {
    let id = input().step;
    let valid = observation();
    assert_eq!(window_image(&valid.to_string(), &id, "Notes").as_deref(), Some(PIXEL));
    assert!(caption_matches("Image 1.1\nImage: window 20x30 px\nWindow 0: \"Doc\", App: Notes\nWindow state (independent samples during capture): onScreen=true; ownerForeground=true.", "notes"));
    assert!(window_image(&valid.to_string(), "wrong", "Notes").is_none());
    for (key, bad) in [
        ("outcome", json!("not_run")),
        ("is_error", json!(true)),
        ("note", json!("review")),
    ] {
        let mut v = valid.clone();
        v[key] = bad;
        assert!(window_image(&v.to_string(), &id, "Notes").is_none());
    }
    for (old, new) in [
        ("onScreen=true", "onScreen=false"),
        ("onScreen=true", "onScreen=unknown"),
        ("Image: Window 0", "Image: windows 0, 1"),
        ("Window reference: 0", "Window reference: 1"),
        ("Image: window", "Image: desktop"),
        ("Displayed pixels", "Coordinate mapping: stale"),
        ("Image: window", "Image: app overview"),
        ("Image: Window 0", "Image: Window 1"),
        ("Example", "onScreen=false"),
        ("Window 0:", "Window 1:"),
    ] {
        let changed = valid.to_string().replace(old, new);
        assert!(window_image(&changed, &id, "Notes").is_none(), "{new}");
    }
    let mut two = valid.clone();
    two["content"].as_array_mut().unwrap().push(valid["content"][2].clone());
    assert!(window_image(&two.to_string(), &id, "Notes").is_none());
    for (key, bad) in [("mimeType", "image/jpeg"), ("data", "unknown")] {
        let mut v = valid.clone();
        v["content"][2][key] = bad.into();
        assert!(window_image(&v.to_string(), &id, "Notes").is_none());
    }
}

#[test]
fn the_same_socket_may_claim_a_fresh_frame_once_and_settings_cancel_the_ticket() {
    let (tx, rx) = mpsc::channel();
    let hub = RemoteHub::start("test".into(), move |_, reply| {
        let _ = tx.send(reply);
    })
    .unwrap();
    let connect = || {
        let mut stream = TcpStream::connect(("127.0.0.1", hub.port())).unwrap();
        writeln!(stream, "{}", json!({"token":"test"})).unwrap();
        writeln!(stream, "{}", FIXTURE.lines().next().unwrap()).unwrap();
        (stream, rx.recv_timeout(Duration::from_secs(4)).unwrap())
    };
    let (_first, owner) = connect();
    let (_second, other) = connect();
    let check = input();
    hub.started_by("t6", Some(&owner));
    let deliver_now = || deliver(&mut hub.checks.lock().unwrap(), &settings(), code(CODE));
    deliver_now();
    assert!(hub.take_vision(&check, &other).is_none());
    let mut wrong = check.clone();
    wrong.step = "f".repeat(32);
    assert!(hub.take_vision(&wrong, &owner).is_none());
    let shot = hub.take_vision(&check, &owner).unwrap();
    assert_eq!(shot.image, PIXEL);
    assert!(hub.take_vision(&check, &owner).is_none());
    assert!(hub.viewing(&check, &owner, &shot, &settings()));
    for after in [
        Settings {
            private_mode: true,
            ..settings()
        },
        Settings {
            decision_vision: false,
            ..settings()
        },
        Settings {
            decision_provider: "lmstudio".into(),
            ..settings()
        },
        Settings {
            decision_model: "another".into(),
            ..settings()
        },
    ] {
        assert!(!hub.viewing(&check, &owner, &shot, &after));
    }
    hub.checks.lock().unwrap().clear();
    assert!(!hub.viewing(&check, &owner, &shot, &settings()));
    deliver_now();
    assert!(hub
        .checks
        .lock()
        .unwrap()
        .vision
        .take(&check, 1, Instant::now() + FRESH)
        .is_none());
    deliver_now();
    hub.checks.lock().unwrap().step(&code("other"));
    assert!(hub.take_vision(&check, &owner).is_none());
}

#[test]
fn a_frame_goes_with_the_connection_that_read_the_window() {
    let (tx, rx) = mpsc::channel();
    let hub = RemoteHub::start("test".into(), move |_, reply| drop(tx.send(reply))).unwrap();
    let connect = || {
        let mut stream = TcpStream::connect(("127.0.0.1", hub.port())).unwrap();
        writeln!(stream, "{}", json!({"token":"test"})).unwrap();
        writeln!(stream, "{}", FIXTURE.lines().next().unwrap()).unwrap();
        (stream, rx.recv_timeout(Duration::from_secs(4)).unwrap())
    };
    let gone = |reply: &Reply| {
        let end = Instant::now() + Duration::from_secs(4);
        while reply.0.upgrade().is_some() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let ((first, owner), (second, other)) = (connect(), connect());
    hub.started_by("t6", Some(&owner));
    deliver(&mut hub.checks.lock().unwrap(), &settings(), code(CODE));
    drop(second);
    gone(&other);
    assert!(hub.checks.lock().unwrap().vision.read.is_some());
    let ticket = hub.checks.lock().unwrap().generation;
    drop(first);
    gone(&owner);
    let checks = hub.checks.lock().unwrap();
    // A request that is on its way has no ticket any more either.
    assert!(checks.vision.read.is_none() && checks.generation != ticket);
}

#[test]
fn a_frame_is_released_even_when_the_client_never_requests_a_choice() {
    let mut checks = StatusChecks::default();
    deliver(&mut checks, &settings(), code(CODE));
    let frame = checks.vision.read.as_ref().unwrap().frame.as_ref().unwrap();
    assert!(frame.data.lock().unwrap().is_some());
    let stop = Instant::now() + FRESH + Duration::from_secs(2);
    while frame.data.lock().unwrap().is_some() {
        assert!(Instant::now() < stop);
        std::thread::sleep(Duration::from_millis(30));
    }
}
