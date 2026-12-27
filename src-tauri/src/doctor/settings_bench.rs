//! One manually paced, offline Settings measurement against a staged runtime.
use super::*;
use ring::digest::{digest, SHA256};
use std::time::Instant;

#[test]
#[ignore = "run with the reviewed staged Windows runtime and the Windows job guard"]
fn measure_packaged_settings() {
    let dir = std::path::PathBuf::from(std::env::var_os("VAYUN_TEST_BRIDGE").unwrap());
    assert!(dir.is_absolute() && dir.join("runtime/python.exe").is_file());
    assert!(!dir.join(".venv").exists());
    let model = ModelRef::parse("ollama/offline-check").unwrap();
    // Supply the same known selection to both isolated checks. No additional
    // interpreter is started to collect the warm native samples.
    let selection: &[(&str, &str)] = match std::env::var("VAYUN_TEST_LOCATE_CASE").as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("auto") => &[],
        Ok("classic") => &[("VAYUN_AGENT", "classic")],
        Ok("torch") => &[("VAYUN_LOCATE_BACKEND", "torch"), ("VAYUN_LOCATE", "1")],
        Ok("mlx") => &[("VAYUN_LOCATE_BACKEND", "mlx")],
        _ => panic!("choose auto, classic, torch or mlx"),
    };
    let legacy = || {
        let spec = probe_invocation(&dir, &model, false, true, false);
        let mut cmd = spec.command();
        cmd.env_clear();
        for name in [
            "SYSTEMROOT",
            "WINDIR",
            "SYSTEMDRIVE",
            "COMSPEC",
            "TEMP",
            "TMP",
            "LOCALAPPDATA",
            "APPDATA",
            "USERPROFILE",
            "PATH",
            "PROCESSOR_ARCHITECTURE",
            "PROCESSOR_ARCHITEW6432",
            "PROGRAMDATA",
            "PROGRAMFILES",
            "PROGRAMFILES(X86)",
            "NUMBER_OF_PROCESSORS",
            "PATHEXT",
        ] {
            if let Some(value) = std::env::var_os(name) {
                cmd.env(name, value);
            }
        }
        cmd.envs(spec.env)
            .envs(selection.iter().copied())
            .env("HF_HUB_OFFLINE", "1")
            .env("OTEL_SDK_DISABLED", "true")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("PYTHONUTF8", "1");
        let output = login_env::output_within(cmd, PROBE_TIMEOUT).expect("no output");
        let report = parse_probe(&output).expect("probe failed");
        assert!(
            report.runtime.is_none() && report.local_model.is_some(),
            "invalid baseline"
        );
        local_model_line(&Ok(report), false)
    };
    let native = || {
        // Exercise the fast path directly. Never start a fallback interpreter in the timed loop.
        let local = packaged::inspect(&dir, |key| match key {
            "VAYUN_AGENT" | "VAYUN_LOCATE" | "VAYUN_LOCATE_BACKEND" => selection
                .iter()
                .find_map(|(k, value)| (*k == key).then(|| (*value).into())),
            _ => std::env::var_os(key),
        })
        .expect("unrecognized package");
        render_local_model(&local, false)
    };
    let start = Instant::now();
    let (route, answer) = match std::env::var("VAYUN_TEST_STATUS").unwrap().as_str() {
        "before" => ("before", legacy()),
        "after" => ("after", native()),
        _ => panic!("choose before or after"),
    };
    let time_us = start.elapsed().as_micros();
    if route == "after" {
        let mut times = Vec::with_capacity(31);
        for _ in 0..31 {
            let begin = Instant::now();
            let result = native();
            times.push(begin.elapsed().as_micros());
            assert_eq!(result, answer);
        }
        times.sort_unstable();
        println!("settings warm median_us={} p95_us={}", times[15], times[29]);
    }
    let hash = digest(&SHA256, format!("{answer:?}").as_bytes());
    println!("settings {route} first_us={time_us} digest={:x?}", hash.as_ref());
}
