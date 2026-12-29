//! Ignored Windows-only endpoint for qa/bench_ui_demo.py.
//! Every variant uses Agent::send in this test host, without an app or saved
//! settings.
use super::{Agent, Worker};
use crate::settings::Settings;
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};
use std::sync::{atomic::Ordering, Arc};

// The runner reads the 0 as the version of this record.
fn marker(state: &str) {
    let mut out = io::stdout().lock();
    writeln!(out, "\nVAYUN_DEMO_{state} 0").unwrap();
    out.flush().unwrap();
}

#[test]
#[ignore = "run through qa/bench_ui_demo.py with a fresh process under the Windows limiter"]
fn direct_ui_demo() {
    exercise(false);
}

#[test]
#[ignore = "run through qa/bench_ui_demo.py --drive under the Windows limiter"]
fn simulated_drive() {
    exercise(true);
}

fn drive_request(task: &str, index: usize, id: &Value, selective: bool) -> Value {
    let declined = if selective { "Delete" } else { "Check" };
    let mut event = match index {
        0 => json!({"type":"drive", "text":"Check Demo", "mode":"act"}),
        1 | 6 => json!({"type":"step", "id":format!("{task}-{index}"), "title":"Looking at Demo",
                       "code":r#"computer.app("Demo").read()"#}),
        2 => json!({"type":"step", "id":format!("{task}-skip"), "title":declined,
                   "code":r#"computer.app("Demo").element(2).click()"#}),
        3 => {
            assert!(id.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 128));
            json!({"type":"answer", "id":id, "allow":false})
        }
        4 => json!({"type":"pause"}),
        5 => json!({"type":"resume"}),
        7 if selective => json!({"type":"step", "id":format!("{task}-ordinary"), "title":"Check",
                                "code":r#"computer.app("Demo").element(1).click()"#}),
        7 | 8 => json!({"type":"finish", "summary":"Checked Demo"}),
        _ => unreachable!(),
    };
    event["dir"] = json!("command");
    event["task"] = json!(task);
    event
}

fn exercise(drive: bool) {
    let portable = std::env::var_os("VAYUN_BENCH_PORTABLE").is_some_and(|v| v == "1");
    assert_eq!(std::env::var("VAYUN_BENCH_UI_DEMO").as_deref(), Ok("rust"));
    assert!(std::env::var_os("PATH").is_none() && std::env::var_os("VAYUN_TASK_POLICY").is_none());
    let home = std::env::current_dir().unwrap();
    for key in [
        "TEMP",
        "TMP",
        "USERPROFILE",
        "HOME",
        "LOCALAPPDATA",
        "APPDATA",
        "VAYUN_HOME",
    ] {
        assert!(std::env::var_os(key).as_deref() == Some(home.as_os_str()));
    }
    let dictation = std::env::var_os("VAYUN_BENCH_DICTATION").is_some_and(|v| v == "1");
    let selective = std::env::var_os("VAYUN_BENCH_SELECTIVE").is_some_and(|v| v == "1");
    assert!(!selective || (drive && !portable));
    assert!(!dictation || !portable);
    let saved = std::env::var_os("VAYUN_BENCH_SAVED_DEMO").is_some_and(|v| v == "1");
    assert!(!saved || (!drive && !portable && !dictation));
    let mut settings = Settings {
        mic_on: dictation,
        voice_source: dictation.then_some(crate::settings::VoiceSource::Dictation),
        mcp_enabled: drive || saved,
        ..Settings::default()
    };
    assert!(settings.model.is_demo() && settings.confirm_all);
    if selective {
        assert!(settings.confirm_risky);
        settings.confirm_all = false;
    }
    assert!(!portable || !drive);
    let sink = Arc::new(|line| {
        // Start a new line even if libtest has just printed a test name.
        let mut out = io::stdout().lock();
        writeln!(out, "\nVAYUN_DEMO_EVENT {line}").unwrap();
        out.flush().unwrap();
    });
    let agent = if portable {
        let launch = crate::portable::invocation();
        assert!(crate::native_agent::selected(&launch));
        assert!(launch.env.is_empty() && launch.cwd.as_os_str().is_empty());
        crate::portable::agent(sink)
    } else if saved {
        Agent::new(sink).with_handoff(move |command| {
            let launch = crate::app::timed_handoff(&settings, false, command).expect("no timed Demo Handoff");
            assert!(
                crate::native_agent::selected(&launch) && launch.env.is_empty() && launch.cwd.as_os_str().is_empty()
            );
            assert_eq!(launch.args, ["--native-agent", "--fake", "--ui-demo", "--confirm-all"]);
            Some(launch)
        })
    } else if drive {
        Agent::new(sink).with_drive(move |_| {
            let select = if selective {
                crate::app::demo_drive_profile
            } else {
                crate::app::scripted_drive
            };
            let profile = crate::app::foreground_profile(settings.clone(), || false);
            let launch = select(&profile, false, false, None).expect("no native Demo Drive");
            assert!(crate::native_agent::selected(&launch));
            assert!(launch.env.is_empty() && launch.cwd.as_os_str().is_empty());
            if selective {
                assert_eq!(
                    launch.args,
                    ["--native-agent", "--fake", "--demo-drive", "--demo-policy=risky"]
                );
            } else {
                assert_eq!(launch.args, ["--native-agent", "--fake", "--demo-drive"]);
            }
            Some(launch)
        })
    } else {
        Agent::new(sink).with_overlay(move |command, mode| {
            let profile = crate::app::foreground_profile(settings.clone(), || false);
            let launch = crate::app::ui_demo(&profile, false, command, mode).expect("demo was not admitted");
            assert!(crate::native_agent::selected(&launch) && launch.env.is_empty());
            for marker in ["--fake", "--ui-demo", "--confirm-all"] {
                assert!(launch.args.iter().any(|arg| arg == marker));
            }
            Some(launch)
        })
    };

    // Only accept one cold and two warm copies of the fixed, synthetic task.
    // No caller-supplied settings, model, input, target or code.
    let mut input = io::stdin().lock();
    let mut worker = None;
    // At this point the host exists but no worker has started.
    assert!(agent.running.lock().unwrap().is_none());
    marker("READY");
    for n in 0..3 {
        let task = format!("a{n}");
        let commands = if drive { 8 + usize::from(selective) } else { 3 };
        for index in 0..commands {
            let mut line = String::new();
            input.by_ref().take(2048).read_line(&mut line).unwrap();
            assert!(line.ends_with('\n'));
            let request: Value = serde_json::from_str(&line).expect("invalid benchmark command");
            let expected = if drive {
                drive_request(&task, index, &request["id"], selective)
            } else if index == 0 {
                json!({"dir":"command", "type":"start", "task":task, "mode":"act",
                       "text":"Export this report as a PDF"})
            } else {
                let id = request["id"].as_str().expect("missing approval id");
                assert!(!id.is_empty() && id.len() <= 128);
                json!({"dir":"command", "type":"answer", "task":task, "id":id, "allow":true})
            };
            assert!(request == expected, "unexpected benchmark command");
            if portable {
                assert!(crate::portable::allowed(&expected.to_string()));
            }
            if (drive || saved) && index == 0 {
                agent.send_remote(&expected.to_string());
            } else {
                agent.send(&expected.to_string());
            }
            let generation = agent.generation.load(Ordering::SeqCst);
            assert_eq!(
                *worker.get_or_insert(generation),
                generation,
                "demo worker was replaced"
            );
            let running = agent.running.lock().unwrap();
            let active = running.as_ref().expect("missing worker");
            assert!(active.is_up());
            assert!(matches!(
                (drive, saved, &active.worker),
                (true, false, Worker::Drive(_)) | (false, true, Worker::Handoff(_)) | (false, false, Worker::UiDemo(_))
            ));
        }
    }
    let mut extra = [0; 1];
    assert_eq!(input.read(&mut extra).unwrap(), 0);
    assert!(!agent.is_busy());
    assert!(agent.running.lock().unwrap().as_ref().is_some_and(|r| r.is_up()));
    // Use production teardown. It waits for the worker before it returns.
    agent.restart();
    assert!(agent.running.lock().unwrap().is_none());
    marker("CLOSED");
}
