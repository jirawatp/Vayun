//! One fixed trace for qa/bench_background_drive.py. No SDK, screen, approvals or model.
use super::{background_drive, input_monitor, parse_json, session, Message};
use serde_json::json;
use std::io::{BufRead, Read, Write};
use std::sync::{atomic::AtomicBool, Arc};

#[test]
#[ignore = "offline Windows background Drive global click refusals"]
fn background_drive_benchmark() {
    assert!(std::env::var_os("VAYUN_BENCH_BACKGROUND_DRIVE").is_some_and(|v| v == "1"));
    for key in ["PATH", "VAYUN_TASK_POLICY", "VAYUN_BACKGROUND_INPUT"] {
        assert!(std::env::var_os(key).is_none());
    }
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
    let absent = cwd.join("absent");
    assert!(!absent.exists());
    let launch = background_drive::launch(&absent);
    let mut monitor = input_monitor::Monitor::new(&launch);
    let mut engine = session::Engine::new(launch, |line| {
        let mut output = std::io::stdout().lock();
        writeln!(output, "VAYUN_BACKGROUND_EVENT {line}").unwrap();
        output.flush().unwrap();
    });
    engine.key_available = |_| panic!("unexpected credential lookup");
    engine.captures = Some(Arc::new(|_, _| panic!("unexpected capture")));
    let mut reader = std::io::stdin().lock();
    println!("\nVAYUN_BACKGROUND_READY");
    std::io::stdout().flush().unwrap();
    let token = Arc::new(AtomicBool::new(false));
    for i in 0..33 {
        let mut line = String::new();
        reader.by_ref().take(1024).read_line(&mut line).unwrap();
        let command = parse_json(line.as_bytes()).unwrap();
        let expected = match i {
            0 => json!({"dir":"command","type":"drive","task":"d1","text":"Check Notes","mode":"act"}),
            32 => json!({"dir":"command","type":"finish","task":"d1","summary":"Finished checks"}),
            _ => json!({"dir":"command","type":"step","task":"d1","id":format!("s{}", i-1),
                "title":"Click","code":"computer.click(at=(10,20))"}),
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
    println!("VAYUN_BACKGROUND_CLOSED");
}
