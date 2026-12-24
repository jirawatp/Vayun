//! The setup report, and the built app binary run with `--doctor` and a stand-in Python in a checkout's `.venv`.

use std::ffi::OsString;

use vayun_lib::doctor::*;
use vayun_lib::keys::KeySource;
use vayun_lib::model_ref::ModelRef;
use vayun_lib::permissions::Permissions;

fn words(words: &[&str]) -> Vec<OsString> {
    words.iter().map(OsString::from).collect()
}

fn model(provider: &str) -> ModelRef {
    ModelRef {
        provider: provider.into(),
        model: "some/model".into(),
    }
}

fn on() -> LocalModel {
    LocalModel {
        agent: true,
        locate: true,
        watch_and_click: true,
        reason: None,
        stream: None,
    }
}

fn clean() -> Probe {
    Probe {
        runtime: None,
        model: None,
        ping: None,
        local_model: Some(on()),
    }
}

fn facts() -> Facts {
    Facts {
        desktop: Desktop::MacOs(Ok(Permissions::ALL)),
        model: model("openrouter"),
        key: Some(("OPENROUTER_API_KEY", Some(KeySource::Keychain))),
        probe: Ok(clean()),
        ping_asked: false,
        checkout: false,
    }
}

fn statuses(facts: &Facts) -> Vec<(Status, String)> {
    lines(facts).into_iter().map(|l| (l.status, l.text)).collect()
}

fn fixes(facts: &Facts) -> Vec<String> {
    lines(facts).into_iter().filter_map(|l| l.fix).collect()
}

#[test]
fn only_the_doctor_flag_starts_the_check_and_ping_is_opt_in() {
    assert_eq!(options(&words(&["--doctor"])), Some(Ok(Options::default())));
    assert_eq!(
        options(&words(&["--doctor", "--ping"])),
        Some(Ok(Options { ping: true, json: false }))
    );
    assert_eq!(options(&words(&["--mcp"])), None);
    assert_eq!(options(&[]), None);
}

#[test]
fn json_is_opt_in_and_combines_with_ping_in_either_order() {
    assert_eq!(
        options(&words(&["--doctor", "--json"])),
        Some(Ok(Options { ping: false, json: true }))
    );
    let both = Some(Ok(Options { ping: true, json: true }));
    assert_eq!(options(&words(&["--doctor", "--ping", "--json"])), both);
    assert_eq!(options(&words(&["--doctor", "--json", "--ping"])), both);
}

#[test]
fn anything_else_after_the_flag_is_refused_with_the_usage() {
    for arguments in [
        vec!["--doctor", "--pong"],
        vec!["--doctor", "--json", "--json"],
        vec!["--doctor", "--ping", "--ping"],
        vec!["--doctor", "--json", "--pong"],
    ] {
        let Some(Err(message)) = options(&words(&arguments)) else {
            panic!("expected a refusal for {arguments:?}");
        };
        assert!(message.contains("--doctor --ping --json"), "{message}");
    }
}

#[test]
fn wayland_is_found_by_session_type_or_by_its_display_even_beside_xwayland() {
    assert_eq!(linux_session(Some("wayland"), None, None), LinuxSession::Wayland);
    assert_eq!(linux_session(Some("x11"), Some("wayland-0"), Some(":0")), LinuxSession::Wayland);
    assert_eq!(linux_session(Some("x11"), Some(""), Some(":0")), LinuxSession::X11);
    assert_eq!(linux_session(None, None, Some("")), LinuxSession::NoDisplay);
}

#[test]
fn a_complete_setup_passes_and_names_where_the_key_was_found_without_its_value() {
    let lines = lines(&facts());
    let (text, healthy) = report(&lines, false);
    assert!(healthy);
    assert!(lines.iter().all(|l| l.status == Status::Ok), "{text}");
    assert!(text.contains("ok       Model key: OPENROUTER_API_KEY found in the keychain"), "{text}");
    assert!(text.contains("ok       Model: openrouter/some/model"), "{text}");
    assert!(text.contains("Everything Vayun needs is in place."), "{text}");
    assert!(text.contains("Add --ping"), "{text}");
    assert!(!text.contains("To fix"), "{text}");
}

#[test]
fn deepseek_report_names_the_missing_key() {
    let model = ModelRef::parse("deepseek/deepseek-chat").unwrap();
    let key = vayun_lib::keys::key_variable(&model.provider).map(|name| (name, None));
    let (text, healthy) = report(&lines(&Facts { model, key, ..facts() }), false);
    assert!(!healthy);
    assert!(text.contains("DEEPSEEK_API_KEY"), "{text}");
}

#[test]
fn a_custom_server_without_a_key_is_healthy() {
    let model = ModelRef::parse("custom/my-model").unwrap();
    let key = Some(("VAYUN_API_KEY", None));
    let (text, healthy) = report(&lines(&Facts { model, key, ..facts() }), false);
    assert!(healthy, "{text}");
    assert!(text.contains("ok       Model key: VAYUN_API_KEY not set, and custom works without one"), "{text}");
}

#[test]
fn the_json_report_is_one_object_with_the_same_checks_and_fixes_as_the_text() {
    let facts = Facts {
        desktop: Desktop::Linux(LinuxSession::NoDisplay),
        key: Some(("OPENROUTER_API_KEY", None)),
        ..facts()
    };
    let checks = lines(&facts);
    let (text, healthy) = json_report(&checks);
    assert!(!healthy);
    assert_eq!(report(&checks, false).1, healthy);
    assert_eq!(text.lines().count(), 1, "{text}");
    let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(parsed["healthy"], false);
    let reported = parsed["checks"].as_array().unwrap();
    assert_eq!(reported.len(), checks.len());
    for (reported, check) in reported.iter().zip(&checks) {
        assert_eq!(reported["name"], check.name);
        assert_eq!(reported["text"], check.text);
        assert_eq!(reported["fix"], serde_json::json!(check.fix));
    }
    let names: Vec<&str> = reported.iter().map(|check| check["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["desktop_session", "model", "model_key", "agent_runtime", "local_model"]);
    let statuses: Vec<&str> = reported.iter().map(|check| check["status"].as_str().unwrap()).collect();
    assert_eq!(statuses, ["warn", "ok", "missing", "ok", "ok"]);
    let key = reported.iter().find(|check| check["name"] == "model_key").unwrap();
    assert!(key["text"].as_str().unwrap().contains("OPENROUTER_API_KEY"), "{key}");
    assert!(key["fix"].as_str().unwrap().contains("set the OPENROUTER_API_KEY environment variable"), "{key}");
    assert_eq!(reported[0]["fix"], serde_json::Value::Null);
}

#[test]
fn a_healthy_json_report_says_so() {
    let (text, healthy) = json_report(&lines(&facts()));
    assert!(healthy);
    let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(parsed["healthy"], true);
    let checks = parsed["checks"].as_array().unwrap();
    assert!(checks.iter().all(|check| check["status"] == "ok"), "{text}");
    let names: Vec<&str> = checks.iter().map(|check| check["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "accessibility_permission",
            "screen_recording_permission",
            "model",
            "model_key",
            "agent_runtime",
            "local_model"
        ]
    );
}

#[test]
fn every_json_check_has_a_stable_name_scripts_can_match_on() {
    let with_ping = Facts {
        ping_asked: true,
        ..facts()
    };
    let (text, _) = json_report(&lines(&with_ping));
    let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
    let names: Vec<&str> = parsed["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|check| check["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "accessibility_permission",
            "screen_recording_permission",
            "model",
            "model_key",
            "agent_runtime",
            "local_model",
            "model_reply"
        ]
    );
    let unchecked = Facts {
        desktop: Desktop::MacOs(Err("Couldn't check permissions.".into())),
        ..facts()
    };
    assert_eq!(lines(&unchecked)[0].name, "permissions");
}

#[test]
fn each_missing_macos_permission_names_its_settings_page() {
    let facts = Facts {
        desktop: Desktop::MacOs(Ok(Permissions {
            accessibility: false,
            screen: false,
        })),
        ..facts()
    };
    let fixes = fixes(&facts);
    assert!(fixes[0].contains("Privacy & Security → Accessibility"), "{fixes:?}");
    assert!(fixes[1].contains("Privacy & Security → Screen & System Audio Recording"), "{fixes:?}");
    assert!(
        fixes[0].contains("run `tccutil reset Accessibility com.openjiuwen.cua && tccutil reset PostEvent com.openjiuwen.cua`"),
        "{fixes:?}"
    );
    assert!(fixes[1].contains("run `tccutil reset ScreenCapture com.openjiuwen.cua`"), "{fixes:?}");
    assert!(!report(&lines(&facts), false).1);
}

#[test]
fn a_permission_check_that_cannot_run_warns_without_failing() {
    let facts = Facts {
        desktop: Desktop::MacOs(Err("Couldn't check permissions.".into())),
        ..facts()
    };
    assert_eq!(statuses(&facts)[0], (Status::Warn, "Permissions: Couldn't check permissions.".into()));
    assert!(report(&lines(&facts), false).1);
}

#[test]
fn wayland_fails_and_says_how_to_switch_while_x11_passes() {
    let wayland = Facts {
        desktop: Desktop::Linux(LinuxSession::Wayland),
        ..facts()
    };
    assert!(fixes(&wayland)[0].contains("X11 session"));
    assert!(!report(&lines(&wayland), false).1);
    let x11 = Facts {
        desktop: Desktop::Linux(LinuxSession::X11),
        ..facts()
    };
    assert_eq!(statuses(&x11)[0], (Status::Ok, "Desktop session: X11".into()));
}

#[test]
fn windows_has_no_desktop_line() {
    let facts = Facts {
        desktop: Desktop::Windows,
        ..facts()
    };
    assert!(statuses(&facts)[0].1.starts_with("Model:"));
}

#[test]
fn a_missing_key_names_its_variable_and_both_ways_to_add_it() {
    let facts = Facts {
        key: Some(("OPENROUTER_API_KEY", None)),
        ..facts()
    };
    let (text, healthy) = report(&lines(&facts), false);
    assert!(!healthy);
    assert!(text.contains("missing  Model key: OPENROUTER_API_KEY not found"), "{text}");
    let place = if cfg!(target_os = "macos") { "menu bar's Permissions and key…" } else { "tray menu's Setup and keys…" };
    assert!(text.contains(&format!("1. Paste a key in the {place}")), "{text}");
    assert!(text.contains("set the OPENROUTER_API_KEY environment variable"), "{text}");
}

#[test]
fn a_key_from_the_environment_says_so_and_a_local_model_needs_none() {
    let from_env = Facts {
        key: Some(("OPENROUTER_API_KEY", Some(KeySource::Environment))),
        ..facts()
    };
    assert!(statuses(&from_env)[3].1.ends_with("found in the environment"));
    let local = Facts {
        model: model("ollama"),
        key: None,
        ..facts()
    };
    assert_eq!(statuses(&local)[3], (Status::Ok, "Model key: ollama needs none".into()));
}

#[test]
fn a_model_problem_from_the_bridge_is_shown_with_where_to_pick_another() {
    let facts = Facts {
        probe: Ok(Probe {
            model: Some("Set VAYUN_API_BASE to use the custom provider.".into()),
            ..clean()
        }),
        ..facts()
    };
    assert_eq!(statuses(&facts)[2].0, Status::Missing);
    assert!(fixes(&facts)[0].contains("Settings → Models"));
}

#[test]
fn a_missing_runtime_points_a_checkout_at_start_sh_and_an_installed_app_at_a_reinstall() {
    let installed = Facts {
        probe: Err("not found at /x/python3".into()),
        ..facts()
    };
    assert_eq!(
        statuses(&installed)[4],
        (Status::Missing, "Agent runtime: not found at /x/python3".into())
    );
    assert!(fixes(&installed)[0].contains("Reinstall"));
    let checkout = Facts {
        probe: Ok(Probe {
            runtime: Some("computer_use_agent does not load".into()),
            ..clean()
        }),
        checkout: true,
        ..facts()
    };
    assert!(fixes(&checkout)[0].contains("scripts/start.sh"));
}

#[test]
fn a_ping_reports_the_answer_or_the_plain_reason_it_failed() {
    let answered = Facts {
        probe: Ok(Probe {
            ping: Some(Ping {
                ok: true,
                reason: String::new(),
            }),
            ..clean()
        }),
        ping_asked: true,
        ..facts()
    };
    let (text, healthy) = report(&lines(&answered), true);
    assert!(healthy && text.contains("ok       Model reply: openrouter/some/model answered"), "{text}");
    assert!(!text.contains("Add --ping"), "{text}");
    let refused = Facts {
        probe: Ok(Probe {
            ping: Some(Ping {
                ok: false,
                reason: "Your model account is out of credits.".into(),
            }),
            ..clean()
        }),
        ping_asked: true,
        ..facts()
    };
    let (text, healthy) = report(&lines(&refused), true);
    assert!(!healthy);
    assert!(text.contains("missing  Model reply: Your model account is out of credits."), "{text}");
    assert!(text.contains("1. Your model account is out of credits."), "{text}");
}

#[test]
fn a_ping_that_could_not_be_tried_warns() {
    let not_set = Facts {
        ping_asked: true,
        ..facts()
    };
    assert_eq!(statuses(&not_set)[6].0, Status::Warn);
    let no_runtime = Facts {
        probe: Err("not found".into()),
        ping_asked: true,
        ..facts()
    };
    assert!(statuses(&no_runtime)[6].1.contains("runtime did not start"));
}

#[test]
fn the_probe_line_is_found_among_other_output() {
    let output = "warning: noise\n{\"runtime\":null,\"model\":null,\"ping\":{\"ok\":true,\"reason\":\"\"}}\n";
    assert_eq!(
        parse_probe(output),
        Some(Probe {
            ping: Some(Ping {
                ok: true,
                reason: String::new()
            }),
            local_model: None,
            ..clean()
        })
    );
    assert_eq!(parse_probe("Traceback (most recent call last):"), None);
}

#[cfg(unix)]
mod common;

#[cfg(unix)]
mod binary {
    use super::common::write_script;
    use std::path::Path;
    use std::process::{Command, Output};

    const APP: &str = env!("CARGO_BIN_EXE_vayun");
    const GRANTED: &str = r#"{"accessibility":true,"input":true,"screenCapture":true}"#;

    /// A bridge whose Python answers the permission check and, for the probe, records what it was given.
    fn bridge(probe: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join(".venv").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let seen = dir.path().join("seen");
        let script = format!(
            "#!/bin/sh\ncase \"$*\" in\n*openskydive_bridge.doctor*)\n  \
             echo \"$* $VAYUN_PROVIDER $VAYUN_MODEL ${{OPENROUTER_API_KEY:+key}}\" > '{}'\n  \
             echo '{probe}';;\n*) echo '{GRANTED}';;\nesac\n",
            seen.display()
        );
        write_script(&bin.join("python"), &script);
        dir
    }

    fn doctor(bridge: &Path, arguments: &[&str]) -> Output {
        let home = bridge.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join("settings.json"),
            r#"{"model":{"provider":"openrouter","model":"a/b"}}"#,
        )
        .unwrap();
        Command::new(APP)
            .args(arguments)
            .env("VAYUN_BRIDGE_DIR", bridge)
            .env("VAYUN_HOME", &home)
            .env("OPENROUTER_API_KEY", "sk-never-printed")
            .output()
            .unwrap()
    }

    #[test]
    fn a_complete_setup_exits_zero_and_hands_the_probe_the_chosen_model_and_key() {
        let bridge = bridge(r#"{"runtime":null,"model":null,"ping":{"ok":true,"reason":""}}"#);
        let output = doctor(bridge.path(), &["--doctor", "--ping"]);
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(0), "{text}");
        assert!(text.contains("ok       Model: openrouter/a/b"), "{text}");
        assert!(text.contains("OPENROUTER_API_KEY found in the environment"), "{text}");
        assert!(text.contains("ok       Model reply: openrouter/a/b answered"), "{text}");
        assert!(!text.contains("sk-never-printed"), "{text}");
        let seen = std::fs::read_to_string(bridge.path().join("seen")).unwrap();
        assert_eq!(seen.trim(), "-m openskydive_bridge.doctor --ping openrouter a/b key");
    }

    #[test]
    fn a_missing_runtime_exits_non_zero_with_a_numbered_fix() {
        let bridge = bridge(r#"{"runtime":"computer_use_agent does not load","model":null,"ping":null}"#);
        let output = doctor(bridge.path(), &["--doctor"]);
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(1), "{text}");
        assert!(text.contains("missing  Agent runtime: computer_use_agent does not load"), "{text}");
        assert!(text.contains("1. Run scripts/start.sh once to set up the agent."), "{text}");
    }

    #[test]
    fn a_bridge_without_python_is_a_missing_runtime() {
        let bridge = tempfile::tempdir().unwrap();
        let output = doctor(bridge.path(), &["--doctor"]);
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(1), "{text}");
        assert!(text.contains("missing  Agent runtime: not found or not working at"), "{text}");
        assert!(text.contains("Reinstall Vayun"), "{text}");
    }

    #[test]
    fn json_prints_one_object_exits_zero_and_never_prints_the_key() {
        let bridge = bridge(r#"{"runtime":null,"model":null,"ping":{"ok":true,"reason":""}}"#);
        let output = doctor(bridge.path(), &["--doctor", "--json", "--ping"]);
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(0), "{text}");
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(!text.contains("sk-never-printed"), "{text}");
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["healthy"], true);
        let checks = parsed["checks"].as_array().unwrap();
        assert!(checks.iter().all(|check| check["status"] != "missing"), "{text}");
        assert!(
            checks.iter().all(|check| check["name"].as_str().is_some_and(|name| !name.is_empty())),
            "{text}"
        );
        let key = checks.iter().find(|check| check["name"] == "model_key").unwrap();
        assert_eq!(key["text"], "Model key: OPENROUTER_API_KEY found in the environment");
        let reply = checks.iter().find(|check| check["name"] == "model_reply").unwrap();
        assert_eq!(reply["text"], "Model reply: openrouter/a/b answered");
        let seen = std::fs::read_to_string(bridge.path().join("seen")).unwrap();
        assert_eq!(seen.trim(), "-m openskydive_bridge.doctor --ping openrouter a/b key");
    }

    #[test]
    fn json_exits_non_zero_with_the_fix_when_something_is_missing() {
        let bridge = bridge(r#"{"runtime":"computer_use_agent does not load","model":null,"ping":null}"#);
        let output = doctor(bridge.path(), &["--doctor", "--json"]);
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(1), "{text}");
        assert!(!text.contains("sk-never-printed"), "{text}");
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["healthy"], false);
        let runtime = parsed["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|check| check["name"] == "agent_runtime")
            .unwrap();
        assert_eq!(runtime["status"], "missing");
        assert_eq!(runtime["text"], "Agent runtime: computer_use_agent does not load");
        assert_eq!(runtime["fix"], "Run scripts/start.sh once to set up the agent.");
    }

    #[test]
    fn an_unknown_argument_exits_with_the_usage() {
        let bridge = bridge("{}");
        let output = doctor(bridge.path(), &["--doctor", "--pong"]);
        assert_eq!(output.status.code(), Some(2));
        assert!(String::from_utf8(output.stderr).unwrap().contains("--doctor --ping"));
    }
}

fn with_local_model(found: Option<LocalModel>, checkout: bool) -> Line {
    let probe = Ok(Probe {
        local_model: found,
        ..clean()
    });
    local_model_line(&probe, checkout)
}

#[test]
fn the_local_model_on_is_ok_says_it_loads_at_first_use_and_what_the_area_mode_does() {
    let line = with_local_model(Some(on()), false);
    assert_eq!((line.name, line.status), ("local_model", Status::Ok));
    assert_eq!(
        line.text,
        "Fast local model: on (locate and watch_and_click; the model loads at its first use)."
    );
    let without_stream = with_local_model(
        Some(LocalModel {
            stream: Some("the area mode (region) does not run: no X11".into()),
            ..on()
        }),
        false,
    );
    assert!(without_stream.text.ends_with("first use); the area mode (region) does not run: no X11."));
}

#[test]
fn the_local_model_off_is_a_warning_with_its_reason_and_the_guide_for_this_install() {
    let off = LocalModel {
        locate: false,
        watch_and_click: false,
        reason: Some("no local model backend: PyTorch is not installed (torch missing)".into()),
        ..on()
    };
    let installed = with_local_model(Some(off.clone()), false);
    assert_eq!(installed.status, Status::Warn);
    assert_eq!(installed.text, "Fast local model: off: no local model backend: PyTorch is not installed (torch missing).");
    assert!(installed.fix.unwrap().ends_with("docs/local-model.md#with-the-installed-app"));
    let checkout = with_local_model(Some(off), true);
    assert!(checkout.fix.unwrap().ends_with("#1-install-a-backend-into-the-bridges-environment-in-a-checkout"));
}

#[test]
fn a_checkout_command_in_the_reason_is_said_to_be_for_a_checkout_in_an_installed_app() {
    let no_ocr = LocalModel {
        watch_and_click: false,
        reason: Some(
            "the driver has no text recognition here, and RapidOCR is not installed (ModuleNotFoundError); install \
             it with uv pip install --python bridge/.venv -e \"bridge[local-ocr]\""
                .into(),
        ),
        ..on()
    };
    let installed = with_local_model(Some(no_ocr.clone()), false);
    assert_eq!(installed.status, Status::Warn);
    assert!(installed.text.starts_with("Fast local model: locate is on; watch_and_click is off: the driver has no text"));
    assert!(installed.fix.unwrap().starts_with("The command above is for a checkout. For the installed app, see "));
    let checkout = with_local_model(Some(no_ocr), true);
    assert!(checkout.fix.unwrap().starts_with("To turn on the fast local model, see "));
}

#[test]
fn the_classic_agent_is_a_warning_first_even_with_both_tools_there() {
    let line = with_local_model(
        Some(LocalModel {
            agent: false,
            reason: Some(
                "the classic agent is chosen (VAYUN_AGENT=classic); only the default agent, jiuwen, uses the \
                 local model"
                    .into(),
            ),
            ..on()
        }),
        false,
    );
    assert_eq!(line.status, Status::Warn);
    assert_eq!(
        line.text,
        "Fast local model: not used: the classic agent is chosen (VAYUN_AGENT=classic); only the default \
         agent, jiuwen, uses the local model."
    );
    assert!(line.fix.is_some());
}

#[test]
fn the_local_model_unknown_is_a_warning_never_missing_so_the_setup_stays_healthy() {
    let line = with_local_model(None, false);
    assert_eq!(line.status, Status::Warn);
    assert_eq!(line.text, "Fast local model: not checked, the agent runtime did not start");
    let facts = Facts {
        probe: Ok(Probe {
            local_model: None,
            ..clean()
        }),
        ..facts()
    };
    assert!(report(&lines(&facts), false).1);
}

#[test]
fn an_older_bridge_without_the_local_model_still_parses() {
    let probe = parse_probe(r#"{"runtime": null, "model": null, "ping": null}"#).unwrap();
    assert_eq!(probe.local_model, None);
}
