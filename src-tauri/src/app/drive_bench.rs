//! How long the agent takes to admit and stop a task of another agent, without
//! a driver, model or key. Use the guarded runner once per build.
use super::{Agent, Settings};
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};
use std::path::Path;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

fn check_input(input: &mut impl BufRead, expected: &str) {
    let mut row = String::new();
    input.take(16).read_line(&mut row).unwrap();
    assert_eq!(row, format!("{expected}\n"));
}

fn marker(label: &str) {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "\nVAYUN_QUIET_{label}").unwrap();
    stdout.flush().unwrap();
}

fn task(agent: &Agent, events: &mpsc::Receiver<Value>, n: usize) -> u128 {
    let id = format!("drive-{n}");
    let competing = format!("other-{n}");
    let request =
        |name: &str| json!({"dir":"command","type":"drive","task":name,"mode":"act","text":"Test"}).to_string();
    let start = request(&id);
    let busy = request(&competing);
    let stop = json!({"dir":"command","type":"stop","task":id}).to_string();
    let next = || events.recv_timeout(Duration::from_secs(10)).expect("no event");
    let begin = Instant::now();
    agent.send_remote(&start);
    assert_eq!(next(), json!({"dir":"event","type":"thinking","task":id}));
    assert!(agent.is_busy());
    agent.send_remote(&busy);
    assert_eq!(
        next(),
        json!({"dir":"event","type":"failed","task":competing,
        "reason":"Another task is running","detail":"nothing changed"})
    );
    assert!(agent.is_busy());
    agent.send(&stop);
    assert_eq!(next(), json!({"dir":"event","type":"stopped","task":id}));
    assert!(!agent.is_busy());
    begin.elapsed().as_nanos()
}

#[test]
#[ignore = "run one version through qa/bench_quiet_drive.py with a fresh Windows profile"]
fn quiet_drive() {
    assert_eq!(std::env::var("VAYUN_BENCH_QUIET_DRIVE").as_deref(), Ok("rust"));
    let home = std::env::current_dir().unwrap();
    assert!(std::env::var_os("PATH").is_none() && home.read_dir().unwrap().next().is_none());
    for key in [
        "TEMP",
        "TMP",
        "HOME",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "VAYUN_HOME",
    ] {
        assert_eq!(std::env::var_os(key).as_deref(), Some(home.as_os_str()));
    }
    let settings = Settings {
        model: crate::model_ref::ModelRef::parse("ollama/unused").unwrap(),
        ..Settings::default()
    };
    let (tx, rx) = mpsc::channel();
    let agent = Agent::new(Arc::new(move |line| {
        tx.send(serde_json::from_str(&line).unwrap()).unwrap()
    }))
    .with_drive(move |_| {
        let mut launch = crate::native_agent::invocation(Path::new("absent"), &settings, false, false);
        launch.env.clear();
        assert!(crate::native_agent::selected(&launch));
        assert_eq!(launch.args, ["--native-agent"]);
        Some(launch)
    })
    .with_capture_source(Arc::new(|_, _| panic!("unexpected capture")));
    marker("READY");
    let mut input = io::stdin().lock();
    for (phase, range) in [("cold", 0..1), ("warm", 1..31)] {
        check_input(&mut input, phase);
        let times: Vec<u128> = range.map(|n| task(&agent, &rx, n)).collect();
        marker(&format!(
            "{} {}",
            phase.to_uppercase(),
            serde_json::to_string(&times).unwrap()
        ));
    }
    check_input(&mut input, "quit");
    assert_eq!(input.read(&mut [0; 1]).unwrap(), 0);
    assert!(rx.try_recv().is_err());
    agent.restart();
    marker("CLOSED");
}
