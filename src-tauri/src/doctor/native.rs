//! Windows diagnostics keep model checks and the single optional ping in this
//! process. Only releases that ship an interpreter need import evidence.
mod package;
mod ping;

#[cfg(test)]
pub(super) use package::tests::put_driver;
#[cfg(any(test, not(feature = "native-runtime")))]
pub(super) use package::{driver, DriverCheck};
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) use package::speech_installed;

use super::{
    key_line, line, local_model_line, model_line, ping_line, runtime_line, KeySource, Line, ModelRef, Ping, Probe,
    Status,
};
use crate::providers;
#[cfg(any(test, not(feature = "native-runtime")))]
use std::ffi::OsStr;
use std::path::Path;

const VERIFY: &str = "Run --doctor without VAYUN_NATIVE_DOCTOR to check runtime imports.";
const INVALID_MODEL: &str = "Choose a valid provider and model in Settings → Models.";
const NO_ADDRESS: &str = "Enter the server's address in Settings → Models, or set VAYUN_API_BASE.";
const BAD_ADDRESS: &str = "Check the custom model server address. Use HTTPS outside this computer.";

#[cfg(any(test, not(feature = "native-runtime")))]
pub(super) fn selected(dir: &Path, value: Option<&OsStr>) -> bool {
    value == Some(OsStr::new("1")) && !dir.join(".venv").is_dir()
}

// Credentials are borrowed for a single explicit ping. Never derive Debug
// or Serialize for this type or include a URL from Settings in a report.
pub(super) struct Inputs<'a> {
    pub model: &'a ModelRef,
    pub address: Option<&'a str>,
    pub key: Option<(&'a str, KeySource)>,
    pub policy: Option<&'a str>,
    pub ping: bool,
}

#[cfg(not(all(windows, feature = "native-runtime")))]
pub(super) fn checks(dir: &Path, input: Inputs<'_>) -> Vec<Line> {
    let files = package::inspect(dir).map(|()| super::packaged::inspect(dir, |name| std::env::var_os(name)));
    evaluate(input, Evidence::Files(files), ping::send)
}

#[cfg(not(all(windows, feature = "native-runtime")))]
pub(super) fn full_checks(dir: &Path, background: bool, input: Inputs<'_>) -> Vec<Line> {
    let report =
        package::bridge(dir).and_then(|()| super::runtime::inspect(dir, background, super::runtime::Scope::Imports));
    evaluate(input, Evidence::Imports(report), ping::send)
}

pub(super) fn verify_driver(dir: &Path) -> bool {
    #[cfg(all(windows, feature = "native-runtime"))]
    let result = package::standalone(dir, package::DriverCheck::Contents);
    #[cfg(not(all(windows, feature = "native-runtime")))]
    let result = driver(dir, DriverCheck::Contents);
    result.is_some()
}

#[cfg(all(windows, feature = "native-runtime"))]
pub(super) fn windows_checks(dir: &Path, input: Inputs<'_>) -> Vec<Line> {
    evaluate(input, Evidence::Native(package::native_files(dir)), ping::send)
}

pub(super) fn local_capability() -> Line {
    line(
        "local_model",
        Status::Warn,
        "Fast local model: this build does not offer locate or watch_and_click.".into(),
        None,
    )
}

enum Evidence {
    #[cfg(any(test, not(feature = "native-runtime")))]
    Files(Result<Option<super::LocalModel>, &'static str>),
    #[cfg(any(test, not(feature = "native-runtime")))]
    Imports(Result<Option<super::LocalModel>, &'static str>),
    #[cfg(all(windows, feature = "native-runtime"))]
    Native(Result<(), &'static str>),
}

// A misplaced credential can pass model syntax even with no configured
// key. Reject its prefix at any component boundary before printing or
// sending the model. This check does not load other providers' secrets.
fn credential_like(model: &str) -> bool {
    static PREFIX: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)(?:^|[^a-z0-9])(?:sk-|(?:api)?(?:key|token|secret):)").expect("credential prefix")
    });
    PREFIX.is_match(model)
}

// A task model may carry the OpenRouter alias marker and a context
// suffix. Validate the core ID separately, preserving the actual model
// for the request and leaving the Decision Model contract unchanged.
fn task_model_id(model: &str) -> Option<&str> {
    if model.len() > 128 {
        return None;
    }
    let id = model.strip_prefix('~').unwrap_or(model);
    let core = if let Some((base, suffix)) = id.split_once('[') {
        let capacity = suffix.strip_suffix(']')?.strip_suffix(['m', 'k', 'M', 'K'])?;
        if capacity.is_empty() || !capacity.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        base
    } else {
        id
    };
    crate::decision::valid_model(core).then_some(core)
}

fn evaluate(input: Inputs<'_>, evidence: Evidence, send: impl FnOnce(&ping::Target<'_>) -> Ping) -> Vec<Line> {
    #[cfg(all(windows, feature = "native-runtime"))]
    let native = matches!(evidence, Evidence::Native(_));
    #[cfg(not(all(windows, feature = "native-runtime")))]
    let native = false;
    let (imports, files) = match evidence {
        #[cfg(any(test, not(feature = "native-runtime")))]
        Evidence::Files(result) => (false, result),
        #[cfg(any(test, not(feature = "native-runtime")))]
        Evidence::Imports(result) => (true, result),
        #[cfg(all(windows, feature = "native-runtime"))]
        Evidence::Native(result) => (false, result.map(|()| None)),
    };
    let key = input.key.and_then(|(secret, source)| {
        let trimmed = secret.trim();
        (!trimmed.is_empty()).then_some((trimmed, source))
    });
    let secret = key.map(|(k, _)| k);
    let mut model = input.model.clone();
    let valid = (model.is_demo() || providers::find(&model.provider).is_some())
        && task_model_id(&model.model).is_some()
        && !credential_like(&model.model)
        && !secret.is_some_and(|value| model.model.contains(value));
    if !valid {
        // The CLI is commonly pasted into issue reports. Never print an
        // unvalidated provider, model, supplied address or provider error.
        model.provider = "unknown".into();
        model.model = "unknown".into();
    }
    let variable = super::key_variable(&model.provider);
    let source = variable.map(|name| (name, key.map(|(_, from)| from)));
    let mut probe = Probe {
        runtime: files.as_ref().err().map(|why| (*why).to_owned()),
        local_model: files.ok().flatten(),
        model: None,
        ping: None,
    };
    if !valid {
        probe.model = Some(INVALID_MODEL.into());
    } else if !model.is_demo() {
        match ping::target(&model, input.address, secret, input.policy) {
            Ok(Some(target)) if input.ping && probe.runtime.is_none() => probe.ping = Some(send(&target)),
            Err(why) => probe.model = Some(why.into()),
            _ => {}
        }
    }
    let missing = probe.runtime.is_some();
    let local_unknown = !missing && probe.local_model.is_none();
    let result = Ok(probe);
    let runtime = if missing || imports {
        runtime_line(&result, false)
    } else if native {
        line(
            "agent_runtime",
            Status::Ok,
            "Native runtime: package files and Windows driver hashes checked. No desktop input was tested.".into(),
            None,
        )
    } else {
        // A static file inventory cannot prove Python modules load. Never
        // report the doctor import check as passed, even for a stock package.
        line(
            "agent_runtime",
            Status::Warn,
            "Agent runtime: package files and driver manifest checked. Python imports were not tested.".into(),
            Some(VERIFY.into()),
        )
    };
    let local = if native {
        local_capability()
    } else if local_unknown && imports {
        unknown_local()
    } else if local_unknown {
        line(
            "local_model",
            Status::Warn,
            "Fast local model: this configuration needs the full runtime check.".into(),
            Some(VERIFY.into()),
        )
    } else {
        local_model_line(&result, false)
    };
    let mut checks = vec![
        model_line(&model, &result),
        key_line(&model.provider, source),
        runtime,
        local,
    ];
    #[cfg(all(windows, feature = "native-runtime"))]
    if native {
        checks.push(line(
            "cloud_voice",
            Status::Warn,
            crate::voice_setup::CLOUD_UNAVAILABLE.into(),
            None,
        ));
    }
    if input.ping {
        checks.push(if missing && !model.is_demo() {
            line(
                "model_reply",
                Status::Warn,
                "Model reply: not tried until the package is repaired".into(),
                None,
            )
        } else {
            ping_line(&model, &result)
        });
    }
    checks
}

pub(super) fn unknown_local() -> Line {
    line(
        "local_model",
        Status::Warn,
        "Fast local model: availability could not be verified.".into(),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(windows, target_arch = "x86_64", not(feature = "native-runtime")))]
    #[test]
    #[ignore = "offline staged Windows package, under the job guard"]
    fn measure_package_doctor() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/release/bridge");
        let model = ModelRef::parse("ollama/offline-check").unwrap();
        let inspect = || {
            checks(
                &dir,
                Inputs {
                    model: &model,
                    address: None,
                    key: None,
                    policy: None,
                    ping: false,
                },
            )
        };
        let mut samples = Vec::new();
        for _ in 0..12 {
            let start = std::time::Instant::now();
            let result = inspect();
            samples.push(start.elapsed().as_micros());
            assert_eq!(result.len(), 4);
            assert_eq!(result[2].name, "agent_runtime");
            assert_eq!(
                result[2].status,
                Status::Warn,
                "stock package must match both driver manifests"
            );
            assert!(result[2].text.contains("imports were not tested"));
        }
        let cold = samples.remove(0);
        samples.sort_unstable();
        println!(
            "package metadata and hashes first_us={cold} warm_median_us={} worst_us={}",
            samples[5], samples[10]
        );
    }

    #[cfg(all(windows, not(feature = "native-runtime")))]
    #[test]
    #[ignore = "run once with an isolated Windows bridge and VAYUN_LOCATE=off under the job guard"]
    fn offline_packaged_imports() {
        let dir = std::path::PathBuf::from(std::env::var_os("VAYUN_TEST_BRIDGE").expect("staged bridge"));
        assert!(dir.is_absolute() && dir.join("runtime/python.exe").is_file());
        assert!(!dir.join(".venv").exists());
        assert!(!dir.join("openskydive_bridge/doctor.py").exists());
        assert_eq!(std::env::var("VAYUN_LOCATE").as_deref(), Ok("off"));
        let model = ModelRef::parse("ollama/offline-check").unwrap();
        let start = std::time::Instant::now();
        let rows = full_checks(
            &dir,
            false,
            Inputs {
                model: &model,
                address: None,
                key: None,
                policy: None,
                ping: false,
            },
        );
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].status, Status::Ok);
        assert_eq!(rows[1].status, Status::Ok);
        assert_eq!(rows[2].name, "agent_runtime");
        assert_eq!(rows[2].status, Status::Ok);
        assert_eq!(rows[3].name, "local_model");
        assert_eq!(rows[3].status, Status::Warn);
        assert!(rows[3].text.contains("turned off with VAYUN_LOCATE"));
        assert!(super::super::json_report(&rows).1);
        println!("full import check elapsed_ms={}", start.elapsed().as_millis());
    }

    fn run(model: &str, installed: bool, asked: bool) -> (Vec<Line>, usize) {
        let model = ModelRef::parse(model).unwrap();
        let input = Inputs {
            model: &model,
            address: None,
            key: None,
            policy: None,
            ping: asked,
        };
        let files = if installed { Ok(None) } else { Err("Package missing") };
        let mut calls = 0;
        let lines = evaluate(input, Evidence::Files(files), |_| {
            calls += 1;
            Ping {
                ok: true,
                reason: String::new(),
            }
        });
        (lines, calls)
    }

    #[test]
    fn full_check_needs_successful_imports_and_explicit_ping_before_model_io() {
        let model = ModelRef::parse("ollama/offline-check").unwrap();
        for (ping, verified, expected) in [(false, true, 0), (true, false, 0), (true, true, 1)] {
            let evidence = Evidence::Imports(if verified { Ok(None) } else { Err("Missing dependency") });
            let mut calls = 0;
            let rows = evaluate(
                Inputs {
                    model: &model,
                    key: None,
                    address: None,
                    policy: None,
                    ping,
                },
                evidence,
                |_| {
                    calls += 1;
                    Ping {
                        ok: true,
                        reason: String::new(),
                    }
                },
            );
            assert_eq!(calls, expected);
            assert_eq!(rows.len(), if ping { 5 } else { 4 });
            assert_eq!(rows[2].status, if verified { Status::Ok } else { Status::Missing });
            assert!(!rows[2].text.contains("not tested"));
            assert_eq!(rows[3].status, Status::Warn);
            if verified {
                assert!(!rows[3].text.contains("full runtime check"));
            }
            assert_eq!(super::super::json_report(&rows).1, verified);
        }
    }

    #[test]
    fn packaged_native_check_requires_opt_in_and_excludes_checkouts() {
        let tmp = tempfile::tempdir().unwrap();
        for value in [None, Some("0"), Some("yes"), Some("")] {
            assert!(!selected(tmp.path(), value.map(OsStr::new)));
        }
        assert!(selected(tmp.path(), Some(OsStr::new("1"))));
        std::fs::create_dir(tmp.path().join(".venv")).unwrap();
        assert!(!selected(tmp.path(), Some(OsStr::new("1"))));
    }

    #[test]
    fn native_report_preserves_names_and_distinguishes_files_from_imports() {
        let (lines, calls) = run("ollama/offline-check", true, false);
        assert_eq!(calls, 0);
        let names: Vec<_> = lines.iter().map(|item| item.name).collect();
        assert_eq!(names, ["model", "model_key", "agent_runtime", "local_model"]);
        assert_eq!(lines[2].status, Status::Warn);
        assert!(lines[2].text.contains("imports were not tested"));
        assert!(super::super::json_report(&lines).1);
        assert!(super::super::report(&lines, false).1);
    }

    #[test]
    fn supported_task_aliases_and_context_suffixes_keep_their_original_spelling() {
        for name in [
            "openrouter/~anthropic/claude-sonnet-latest",
            "anthropic/claude-opus-5-5[1m]",
        ] {
            let (lines, _) = run(name, true, false);
            assert_eq!(lines[0].status, Status::Ok);
            assert!(lines[0].text.contains(name));
        }
        for id in [
            "~",
            "~~a",
            "~https://example.invalid",
            "a[]",
            "a[1m]more",
            "a[bad]",
            "a[1m][1m]",
        ] {
            assert!(task_model_id(id).is_none());
        }
        for id in ["~sk-", "a/sk-[1m]"] {
            let (lines, sent) = run(&format!("ollama/{id}"), true, true);
            assert_eq!(sent, 0);
            assert_eq!(lines[0].status, Status::Missing);
        }
    }

    #[test]
    fn credential_prefixes_never_reach_reports_or_ping_even_without_a_configured_key() {
        // Prefixes only. Ollama would normally be reachable without a key.
        for label in ["sk-", "org/sk-", "local:SK-", "api_key:", "token:", "secret:"] {
            assert!(crate::decision::valid_model(label));
            let (lines, sent) = run(&format!("ollama/{label}"), true, true);
            assert_eq!(sent, 0);
            assert_eq!(lines[0].status, Status::Missing);
            assert!(lines[0].text.contains("unknown/unknown"));
            for (report, healthy) in [super::super::report(&lines, true), super::super::json_report(&lines)] {
                assert!(!healthy);
                assert!(!report.contains(label));
            }
        }
        let (lines, sent) = run("ollama/task-model:latest", true, true);
        assert_eq!(sent, 1);
        assert_eq!(lines[0].status, Status::Ok);
    }

    #[test]
    fn a_ping_needs_an_explicit_request_a_working_package_and_a_configured_model() {
        for (model, installed, healthy, calls) in [
            ("demo/scripted", true, true, 0),
            ("ollama/local", true, true, 1),
            ("lmstudio/local", false, false, 0),
            ("openai/offline-check", true, false, 0),
            ("custom/local", true, false, 0),
        ] {
            let (lines, sent) = run(model, installed, true);
            assert_eq!(calls, sent);
            assert_eq!(lines.last().unwrap().name, "model_reply");
            assert_eq!(super::super::report(&lines, true).1, healthy);
            assert_eq!(super::super::json_report(&lines).1, healthy);
        }
    }
}
