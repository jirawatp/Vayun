//! Windows diagnostics keep model checks and the single optional ping in this
//! process. Only releases that ship an interpreter need import evidence.
mod package;
mod ping;

#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) use package::speech_installed;
#[cfg(test)]
pub(super) use package::tests::put_driver;
#[cfg(any(test, not(feature = "native-runtime")))]
pub(super) use package::{driver, DriverCheck};

use super::{
    key_line, line, local_model_line, model_line, ping_line, runtime_line, KeySource, Line, ModelRef, Ping, Probe,
    Status,
};
use crate::providers;
#[cfg(any(test, not(feature = "native-runtime")))]
use std::ffi::OsStr;
use std::path::Path;

const VERIFY: &str = "Run --doctor without VAYUN_NATIVE_DOCTOR to check runtime imports.";
const CLOUD_VOICE: &str = "Cloud voice: keys and speech models were not checked. It needs two models on this computer, the speech detector and the recognizer of spoken commands. Voice setup in Settings downloads both.";
const INVALID_MODEL: &str = "Choose a valid provider and model in Settings → Models.";
const NO_ADDRESS: &str = "Enter the server's address in Settings → Models, or set VAYUN_API_BASE.";
const BAD_ADDRESS: &str =
    "Check the custom model server address. It starts with http:// or https:// and has no user name, password, ? or #.";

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

#[cfg(any(test, all(windows, not(feature = "native-runtime"))))]
pub(super) fn verify_driver(dir: &Path) -> bool {
    #[cfg(all(windows, feature = "native-runtime"))]
    let result = package::standalone(dir, package::DriverCheck::Contents);
    #[cfg(not(all(windows, feature = "native-runtime")))]
    let result = driver(dir, DriverCheck::Contents);
    result.is_some()
}

#[cfg(all(windows, feature = "native-runtime"))]
pub(super) fn windows_checks(dir: &Path, input: Inputs<'_>) -> Vec<Line> {
    let problem = profile_problem(&input, |key| std::env::var_os(key));
    let proxy = proxy_line(&input);
    let open = open_line(&input);
    let evidence = Evidence::Native(package::native_files(dir), problem);
    let mut rows = evaluate(input, evidence, ping::send);
    rows.extend(open);
    rows.extend(proxy);
    if let Some(detail) = crate::native_agent::locator::diagnostic() {
        if let Some(local) = rows.iter_mut().find(|row| row.name == "local_model") {
            local.text.push(' ');
            local.text.push_str(detail);
        }
    }
    rows
}

/// The person's own model server is on another computer and gets everything unencrypted. Its address is not told.
#[cfg(any(test, all(windows, feature = "native-runtime")))]
fn open_line(input: &Inputs<'_>) -> Option<Line> {
    use crate::decision::{task_server, Reach};
    let address = input.address.filter(|_| input.model.provider == "custom")?;
    (task_server(address.trim())? == Reach::Open).then(|| {
        line(
            "model_address",
            Status::Warn,
            "Model server: its address is plain http on another computer. The key, requests and pictures cross the network unencrypted, and others on it can read and change them.".into(),
            Some("Use an https:// address, or a server on this PC.".into()),
        )
    })
}

/// A proxy that hosted traffic passes, if one is set. Only where it is set is told, never its address or login.
#[cfg(any(test, all(windows, feature = "native-runtime")))]
fn proxy_line(input: &Inputs<'_>) -> Option<Line> {
    use crate::proxy::{report, trouble, Report, UNUSABLE};
    let row = |status, text: String, fix: &str| line("proxy", status, text, (!fix.is_empty()).then(|| fix.into()));
    Some(match report()? {
        Report::Through { from, tls: false } => row(
            Status::Ok,
            format!("Proxy: hosted models, cloud voice and speech downloads pass the one in {from}. It sees which server they go to, not what is said."),
            "",
        ),
        Report::Through { from, tls: true } => row(
            Status::Warn,
            format!("Proxy: hosted models and speech downloads pass the one in {from}. Cloud voice and realtime models cannot use its https:// address."),
            "Set HTTPS_PROXY to the http:// address of the proxy if you use them.",
        ),
        Report::Unusable(from) => {
            // A model on this PC works all the same.
            let base = providers::find(&input.model.provider).and_then(|provider| provider.address.as_deref().or(input.address));
            let url = base.and_then(|base| reqwest::Url::parse(base.trim()).ok());
            let needed = url.is_some_and(|url| trouble(&url) == Some(UNUSABLE));
            row(
                if needed { Status::Missing } else { Status::Warn },
                format!("Proxy: Vayun cannot use the one in {from}, so it reaches no hosted service."),
                "Use an address such as http://proxy.example:8080. SOCKS is not supported. Write special characters of a password as percent codes, such as %40 for @.",
            )
        }
        Report::Script => row(
            Status::Warn,
            "Proxy: Windows has a setup script for it, which Vayun does not run. Connections go direct.".into(),
            "If this network needs a proxy, set HTTPS_PROXY to its address before you start Vayun.",
        ),
    })
}

// Check static prerequisites only. Matching a Private window and approving
// each read remain the worker's job. Never print a launcher-supplied value.
#[cfg(any(test, all(windows, feature = "native-runtime")))]
fn profile_problem(input: &Inputs<'_>, var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<Line> {
    if input.model.is_demo() {
        return None;
    }
    if var("VAYUN_NATIVE_AGENT").is_some() {
        return Some(line(
            "agent_choice",
            Status::Missing,
            "VAYUN_NATIVE_AGENT disables normal task routing in this build.".into(),
            Some("Leave VAYUN_NATIVE_AGENT unset when launching this build.".into()),
        ));
    }
    if let Some(agent) = var("VAYUN_AGENT") {
        use crate::native_agent::classic::{choice, Choice};
        let selected = choice(Some(&agent));
        if selected != Choice::Standard {
            let why = if selected == Choice::Classic {
                #[cfg(all(windows, feature = "native-runtime"))]
                if input.policy.is_none() && crate::app::classic_bar::available(input.model, &var) {
                    return Some(line(
                        "agent_choice",
                        Status::Warn,
                        "Classic accepts fresh typed bar tasks only, without voice, Private or background mode.".into(),
                        None,
                    ));
                }
                "Classic requires a supported local model and compatible launcher settings."
            } else {
                "This build does not recognize the VAYUN_AGENT setting."
            };
            return Some(line(
                "agent_choice",
                Status::Missing,
                why.into(),
                Some("Check VAYUN_AGENT before starting a task. The native agent uses the default setting.".into()),
            ));
        }
    }
    let raw = input.policy?;
    let model = &input.model;
    let local = matches!(model.provider.as_str(), "ollama" | "lmstudio" | "custom")
        && crate::decision::valid_model(&model.model)
        && !model.model.to_ascii_lowercase().contains("cloud");
    let why = match crate::task_policy::TaskPolicy::parse(raw) {
        Err(_) => "The launcher supplied an invalid VAYUN_TASK_POLICY.",
        Ok(_) if !local => {
            "VAYUN_TASK_POLICY needs a model on this PC without a key: Ollama, LM Studio or a server of your own."
        }
        // ping::target also checks the selected origin and key, even without --ping.
        Ok(_) => return None,
    };
    Some(line(
        "task_policy",
        Status::Missing,
        why.into(),
        Some("Check the launcher's read scope and model. Use a build that supports the requested policy.".into()),
    ))
}

pub(super) fn local_capability() -> Line {
    #[cfg(all(windows, feature = "native-runtime"))]
    let on = crate::native_agent::locator::switches();
    #[cfg(not(all(windows, feature = "native-runtime")))]
    let on = [false; 3];
    capability(on)
}

/// Says what the launcher switched on: the search, its one click and repeated
/// clicks. It stays a warning, because nothing here looks for the files.
fn capability([search, click, repeat]: [bool; 3]) -> Line {
    let text = if !search {
        "off. VAYUN_NATIVE_LOCATOR or VAYUN_LOCATE turns off /locate and the assistant's locate tool.".into()
    } else {
        let state = |on: bool| if on { "on" } else { "off" };
        format!(
            "locate is on when the model's files are on this PC, /locate-click is {}, watch_and_click is {}. \
             Typed commands also need the microphone and Cloud voice off. \
             Nothing here looks for the files, and every search and click is asked first.",
            state(click),
            state(repeat)
        )
    };
    line("local_model", Status::Warn, format!("Fast local model: {text}"), None)
}

enum Evidence {
    #[cfg(any(test, not(feature = "native-runtime")))]
    Files(Result<Option<super::LocalModel>, &'static str>),
    #[cfg(any(test, not(feature = "native-runtime")))]
    Imports(Result<Option<super::LocalModel>, &'static str>),
    #[cfg(any(test, all(windows, feature = "native-runtime")))]
    Native(Result<(), &'static str>, Option<Line>),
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
    let (native, imports, files, problem): (_, _, _, Option<Line>) = match evidence {
        #[cfg(any(test, not(feature = "native-runtime")))]
        Evidence::Files(result) => (false, false, result, None),
        #[cfg(any(test, not(feature = "native-runtime")))]
        Evidence::Imports(result) => (false, true, result, None),
        #[cfg(any(test, all(windows, feature = "native-runtime")))]
        Evidence::Native(result, problem) => (true, false, result.map(|()| None), problem),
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
    let blocked = problem.as_ref().is_some_and(|row| row.status == Status::Missing);
    if !valid {
        probe.model = Some(INVALID_MODEL.into());
    } else if !model.is_demo() && !blocked {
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
            "Native runtime: package files checked. No desktop input was tested.".into(),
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
    if native {
        let voice = if crate::voice_setup::cloud_available(crate::settings::VoiceSource::OpenAi) {
            CLOUD_VOICE
        } else {
            crate::voice_setup::CLOUD_UNAVAILABLE
        };
        checks.push(line("cloud_voice", Status::Warn, voice.into(), None));
    }
    if let Some(problem) = problem {
        checks.push(problem);
    }
    if input.ping {
        checks.push(if blocked {
            line(
                "model_reply",
                Status::Warn,
                "Model check skipped because the requested task configuration is unavailable.".into(),
                None,
            )
        } else if missing && !model.is_demo() {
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

    #[test]
    fn a_proxy_is_named_by_where_it_is_set_and_an_unusable_one_stops_only_hosted_models() {
        use crate::proxy::{tests::pretend, Manual};
        let row = |model: &str, address: Option<&str>| {
            let model = ModelRef::parse(model).unwrap();
            proxy_line(&Inputs {
                model: &model,
                address,
                key: None,
                policy: None,
                ping: false,
            })
        };
        assert_eq!(row("openai/offline", None), None);
        let here = pretend(
            &[("HTTPS_PROXY", "http://someone:made-up-password@proxy.test:8080")],
            Manual::default(),
        );
        let told = row("openai/offline", None).unwrap();
        assert_eq!((told.name, told.status), ("proxy", Status::Ok));
        assert!(told.text.contains("HTTPS_PROXY"));
        for private in ["someone", "made-up-password", "proxy.test", "8080"] {
            assert!(!format!("{told:?}").contains(private));
        }
        drop(here);
        let here = pretend(
            &[("ALL_PROXY", "socks5://user:made-up-password@proxy.test")],
            Manual::default(),
        );
        for (model, address, status) in [
            ("openai/offline", None, Status::Missing),
            ("custom/offline", Some("https://models.test/v1"), Status::Missing),
            ("custom/offline", Some("http://localhost:8100/v1"), Status::Warn),
            ("ollama/offline", None, Status::Warn),
        ] {
            let told = row(model, address).unwrap();
            assert_eq!(told.status, status, "{model}");
            assert!(told.text.contains("ALL_PROXY") && told.fix.is_some());
            assert!(!format!("{told:?}").contains("made-up"));
        }
        drop(here);
        let script = Manual {
            script: true,
            ..Manual::default()
        };
        let _here = pretend(&[], script);
        let told = row("openai/offline", None).unwrap();
        assert_eq!(told.status, Status::Warn);
        assert!(told.text.contains("setup script") && told.fix.unwrap().contains("HTTPS_PROXY"));
    }

    #[test]
    fn an_unencrypted_model_server_is_named_without_its_address() {
        let row = |model: &str, address| {
            open_line(&Inputs {
                model: &ModelRef::parse(model).unwrap(),
                address,
                key: Some(("synthetic-key", KeySource::Keychain)),
                policy: None,
                ping: false,
            })
        };
        let told = row("custom/offline", Some(" http://models.test:8000/v1 ")).unwrap();
        assert_eq!((told.name, told.status), ("model_address", Status::Warn));
        for part in ["key", "requests", "pictures", "unencrypted"] {
            assert!(told.text.contains(part), "{part}");
        }
        for private in ["models.test", "8000", "synthetic"] {
            assert!(!format!("{told:?}").contains(private));
        }
        for (model, address) in [
            ("custom/offline", Some("https://models.test/v1")),
            ("custom/offline", Some("http://127.0.0.1:8000/v1")),
            ("custom/offline", Some("http://user@models.test/v1")),
            ("custom/offline", None),
            // The address belongs to Custom alone.
            ("openai/offline", Some("http://models.test:8000/v1")),
        ] {
            assert_eq!(row(model, address), None, "{model} {address:?}");
        }
    }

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

    fn standalone(model: &str, agent: Option<&str>, legacy: bool, policy: Option<&str>) -> (Vec<Line>, usize) {
        let model = ModelRef::parse(model).unwrap();
        let input = Inputs {
            model: &model,
            address: Some("http://localhost:11434/v1"),
            key: None,
            policy,
            ping: true,
        };
        let problem = profile_problem(&input, |key| match key {
            "VAYUN_AGENT" => agent.map(Into::into),
            "VAYUN_NATIVE_AGENT" if legacy => Some("1".into()),
            "VAYUN_TASK_POLICY" => policy.map(Into::into),
            _ => None,
        });
        let mut calls = 0;
        let lines = evaluate(input, Evidence::Native(Ok(()), problem), |_| {
            calls += 1;
            Ping {
                ok: true,
                reason: String::new(),
            }
        });
        (lines, calls)
    }

    #[test]
    fn the_local_model_line_names_what_is_switched_on_and_never_claims_that_it_works() {
        for (on, words) in [
            (
                [false; 3],
                &["off.", "VAYUN_NATIVE_LOCATOR or VAYUN_LOCATE turns off"][..],
            ),
            (
                [true, false, false],
                &[
                    "locate is on when the model's files are on this PC",
                    "/locate-click is off",
                    "watch_and_click is off",
                    "Typed commands also need the microphone and Cloud voice off",
                ],
            ),
            ([true, true, false], &["/locate-click is on", "watch_and_click is off"]),
            (
                [true, false, true],
                &["/locate-click is off", "watch_and_click is on", "asked first"],
            ),
        ] {
            let row = capability(on);
            assert!(row.status == Status::Warn && row.name == "local_model" && row.fix.is_none());
            for word in words {
                assert!(row.text.contains(word), "{on:?} {word} {}", row.text);
            }
        }
    }

    #[test]
    fn native_agent_overrides_report_missing_without_echoing_values_or_sending_pings() {
        for (model, agent, legacy) in [
            ("custom/local", Some(" CLASSIC "), false),
            ("ollama/local", Some("unknown-label"), false),
            ("ollama/local", None, true),
        ] {
            let (rows, calls) = standalone(model, agent, legacy, None);
            assert_eq!(calls, 0);
            assert!(rows
                .iter()
                .any(|row| row.name == "agent_choice" && row.status == Status::Missing));
            assert_eq!(rows.last().unwrap().status, Status::Warn);
            for (text, healthy) in [super::super::report(&rows, true), super::super::json_report(&rows)] {
                assert!(!healthy);
                assert!(!text.contains("unknown-label"));
            }
        }
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn classic_warns_only_for_a_local_model_without_policy_or_conflicting_flags() {
        for model in ["ollama/local", "lmstudio/local"] {
            let (rows, calls) = standalone(model, Some(" CLASSIC "), false, None);
            assert_eq!(calls, 1);
            assert!(super::super::json_report(&rows).1);
            assert!(rows
                .iter()
                .any(|row| row.name == "agent_choice" && row.status == Status::Warn));
        }
        let raw = r#"{"app":"Test","actions":["image"],"model_origin":"http://localhost:11434"}"#;
        for (model, legacy, policy) in [
            ("ollama/local", false, Some(raw)),
            ("ollama/local", true, None),
            ("ollama/remote-cloud", false, None),
        ] {
            let (rows, calls) = standalone(model, Some("classic"), legacy, policy);
            assert_eq!(calls, 0);
            assert!(!super::super::json_report(&rows).1);
        }
    }

    #[test]
    fn native_task_policy_requires_a_valid_profile_and_a_model_on_this_pc_before_ping() {
        let policy = |actions: &str| {
            format!(r#"{{"app":"OfflineWindow","actions":[{actions}],"model_origin":"http://localhost:11434"}}"#)
        };
        let image = policy(r#""image""#);
        for (model, raw) in [
            ("ollama/local", policy(r#""both""#)),
            ("ollama/local", String::new()),
            ("openai/local", image.clone()),
            ("ollama/local-Cloud", image.clone()),
        ] {
            let (rows, calls) = standalone(model, None, false, Some(&raw));
            assert_eq!(calls, 0);
            assert!(rows
                .iter()
                .any(|row| row.name == "task_policy" && row.status == Status::Missing));
            let (json, healthy) = super::super::json_report(&rows);
            assert!(!healthy);
            assert!(!json.contains("OfflineWindow"));
        }
        for raw in [&image, &policy(r#""tree""#), &policy(r#""image","tree""#)] {
            let (rows, calls) = standalone("ollama/local", None, false, Some(raw));
            assert_eq!(calls, 1);
            assert!(super::super::json_report(&rows).1);
        }
        let (rows, calls) = standalone("lmstudio/local", None, false, Some(&image));
        assert_eq!(calls, 0, "the launcher chose a different origin");
        assert!(!super::super::json_report(&rows).1);
    }

    #[test]
    fn native_defaults_and_demo_keep_the_same_checks() {
        for name in [None, Some(""), Some(" Default "), Some("JIUWEN")] {
            let (rows, calls) = standalone("ollama/local", name, false, None);
            assert_eq!(calls, 1);
            assert_eq!(rows.len(), 6);
            assert!(super::super::json_report(&rows).1);
        }
        let (demo, calls) = standalone("demo/scripted", Some("classic"), true, None);
        assert_eq!(calls, 0);
        assert_eq!(demo, standalone("demo/scripted", None, false, None).0);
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
