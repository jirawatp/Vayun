//! Offline Agent admission with a dormant speech preference. Use the
//! guarded runner once per build. Only the old route may spawn a child.
use super::{foreground_launch, prepare_bridge, Agent, Settings};
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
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
    let reference = match std::env::var("VAYUN_BENCH_QUIET_DRIVE").as_deref() {
        Ok("reference") => true,
        Ok("rust") => false,
        _ => panic!("missing benchmark marker"),
    };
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
    // Both versions use the same non-Demo settings for selection. Substitute
    // the confined, staged fake backend only when Python would have started.
    let settings = Settings {
        model: crate::model_ref::ModelRef::parse("ollama/unused").unwrap(),
        mcp_enabled: true,
        early_start: true,
        ..Settings::default()
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let (tx, rx) = mpsc::channel();
    let agent = Agent::new(
        move || {
            assert!(reference);
            assert_eq!(count.fetch_add(1, Ordering::SeqCst), 0, "second interpreter");
            crate::agent::demo_bench::reference_bridge(false)
        },
        Arc::new(move |line| tx.send(serde_json::from_str(&line).unwrap()).unwrap()),
    );
    let saved = settings.clone();
    let agent = agent
        .with_drive(move |silent| {
            let launch = foreground_launch(&saved, false, false, silent, || PathBuf::from("absent"));
            assert_eq!(launch.is_none(), reference);
            if let Some(config) = &launch {
                assert!(crate::native_agent::selected(config) && config.env.is_empty());
                assert_eq!(config.args, ["--native-agent"]);
            }
            launch
        })
        .with_capture_source(Arc::new(|_, _| panic!("unexpected capture")));
    prepare_bridge(&agent, &settings, false);
    assert_eq!(calls.load(Ordering::SeqCst), usize::from(reference));
    marker("READY");
    let mut input = io::stdin().lock();
    for (phase, range) in [("cold", 0..1), ("warm", 1..31)] {
        check_input(&mut input, phase);
        let times: Vec<u128> = range.map(|n| task(&agent, &rx, n)).collect();
        assert_eq!(calls.load(Ordering::SeqCst), usize::from(reference));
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
