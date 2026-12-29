//! `Vayun --doctor [--ping] [--json]` says what the agent needs, what is missing and how to fix it.
//! The Windows app looks at its own package. On macOS and Linux the bridge's probe answers.

#[cfg(not(windows))]
mod bridge;
#[cfg(any(test, windows))]
mod native;

#[cfg(not(windows))]
pub use bridge::*;
#[cfg(windows)]
pub(crate) use native::{settings_local_model, speech_installed};

use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::Path;

use serde::Deserialize;

use crate::keys::{self, key_variable, KeySource, SystemVault};
use crate::login_env;
use crate::mcp_mode::after_flag;
use crate::model_ref::ModelRef;
use crate::permissions::SETUP_ITEM;
use crate::providers::required_variable;

const FLAG: &str = "--doctor";
const PING: &str = "--ping";
const JSON: &str = "--json";

/// What `--doctor` was asked to do: ping the model, and print JSON instead of the text report.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    pub ping: bool,
    pub json: bool,
}

/// The options asked for, when the command line starts with `--doctor`.
pub fn options(command_line: &[OsString]) -> Option<Result<Options, String>> {
    let arguments = after_flag(FLAG, command_line)?;
    Some(match arguments {
        Ok(arguments) => {
            let mut asked = Options::default();
            for argument in &arguments {
                let slot = match argument.as_str() {
                    PING => &mut asked.ping,
                    JSON => &mut asked.json,
                    _ => return Some(Err(usage(&arguments))),
                };
                if *slot {
                    return Some(Err(usage(&arguments)));
                }
                *slot = true;
            }
            Ok(asked)
        }
        Err(bad) => Err(format!("this argument is not valid Unicode: {bad:?}")),
    })
}

fn usage(arguments: &[String]) -> String {
    format!("unknown arguments {arguments:?}. Use {FLAG}, {FLAG} {PING}, {FLAG} {JSON}, or {FLAG} {PING} {JSON}.")
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Ping {
    pub ok: bool,
    pub reason: String,
}

/// Each field describes a setup problem in plain words, or none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Probe {
    pub runtime: Option<String>,
    pub model: Option<String>,
    pub ping: Option<Ping>,
    /// None from a bridge that does not report it, or when its code did not load.
    #[cfg(not(windows))]
    #[serde(default)]
    pub local_model: Option<LocalModel>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Missing,
    Warn,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Missing => "missing",
            Status::Warn => "warn",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// A stable name scripts can match on, whatever the wording of `text` becomes.
    pub name: &'static str,
    pub status: Status,
    pub text: String,
    pub fix: Option<String>,
}

fn line(name: &'static str, status: Status, text: String, fix: Option<String>) -> Line {
    Line {
        name,
        status,
        text,
        fix,
    }
}

fn model_line(model: &ModelRef, probe: &Result<Probe, String>) -> Line {
    match probe.as_ref().ok().and_then(|p| p.model.as_ref()) {
        Some(problem) => line(
            "model",
            Status::Missing,
            format!("Model: {model}: {problem}"),
            Some("Pick a model in Settings → Models.".into()),
        ),
        None => line("model", Status::Ok, format!("Model: {model}"), None),
    }
}

fn key_line(provider: &str, key: Option<(&str, Option<KeySource>)>) -> Line {
    match key {
        None => line(
            "model_key",
            Status::Ok,
            format!("Model key: {provider} needs none"),
            None,
        ),
        Some((variable, Some(KeySource::Environment))) => line(
            "model_key",
            Status::Ok,
            format!("Model key: {variable} found in the environment"),
            None,
        ),
        Some((variable, Some(KeySource::Keychain))) => line(
            "model_key",
            Status::Ok,
            format!("Model key: {variable} found in the keychain"),
            None,
        ),
        Some((variable, None)) if required_variable(provider) != Some(variable) => line(
            "model_key",
            Status::Ok,
            format!("Model key: {variable} not set, and {provider} works without one"),
            None,
        ),
        Some((variable, None)) => line(
            "model_key",
            Status::Missing,
            format!("Model key: {variable} not found in the keychain or the environment"),
            Some(format!(
                "Paste a key in the {} {SETUP_ITEM}, or set the {variable} environment variable.",
                if cfg!(target_os = "macos") {
                    "menu bar's"
                } else {
                    "tray menu's"
                }
            )),
        ),
    }
}

fn runtime_line(probe: &Result<Probe, String>, checkout: bool) -> Line {
    let problem = match probe {
        Err(error) => Some(error.clone()),
        Ok(found) => found.runtime.clone(),
    };
    let fix = if checkout {
        "Run scripts/start.sh once to set up the agent."
    } else {
        "Reinstall Vayun from the latest release."
    };
    match problem {
        Some(problem) => line(
            "agent_runtime",
            Status::Missing,
            format!("Agent runtime: {problem}"),
            Some(fix.into()),
        ),
        None => line("agent_runtime", Status::Ok, "Agent runtime: ready".into(), None),
    }
}

fn ping_line(model: &ModelRef, probe: &Result<Probe, String>) -> Line {
    if model.is_demo() {
        return line(
            "model_reply",
            Status::Ok,
            "Model reply: not tried; Demo runs no model".into(),
            None,
        );
    }
    match probe.as_ref().map(|p| p.ping.as_ref()) {
        Err(_) => line(
            "model_reply",
            Status::Warn,
            "Model reply: not tried, the agent runtime did not start".into(),
            None,
        ),
        Ok(None) => line(
            "model_reply",
            Status::Warn,
            "Model reply: not tried until the model and its key are set".into(),
            None,
        ),
        Ok(Some(ping)) if ping.ok => line(
            "model_reply",
            Status::Ok,
            format!("Model reply: {model} answered"),
            None,
        ),
        Ok(Some(ping)) => line(
            "model_reply",
            Status::Missing,
            format!("Model reply: {}", ping.reason),
            Some(ping.reason.clone()),
        ),
    }
}

/// The printed report, and whether everything the agent needs is in place.
pub fn report(lines: &[Line], ping_asked: bool) -> (String, bool) {
    let mut text = String::from("Vayun setup check\n");
    for check in lines {
        let _ = writeln!(text, "{:<8} {}", check.status.name(), check.text);
    }
    let fixes: Vec<&String> = lines.iter().filter_map(|check| check.fix.as_ref()).collect();
    if cfg!(windows) && fixes.is_empty() && lines.iter().any(|item| item.status == Status::Warn) {
        text.push_str("\nReview the warnings above.\n");
    } else if fixes.is_empty() {
        text.push_str("\nEverything Vayun needs is in place.\n");
    } else {
        text.push_str("\nTo fix:\n");
        for (number, fix) in fixes.iter().enumerate() {
            let _ = writeln!(text, "{}. {fix}", number + 1);
        }
    }
    if !ping_asked {
        let _ = writeln!(text, "\nAdd {PING} to send the model one short request.");
    }
    (text, healthy(lines))
}

fn healthy(lines: &[Line]) -> bool {
    lines.iter().all(|check| check.status != Status::Missing)
}

/// The same checks as one JSON object for scripts, and whether everything the agent needs is in place.
/// Built from the same lines as the text report, which never carry a key's value, only its name and source.
pub fn json_report(lines: &[Line]) -> (String, bool) {
    let checks: Vec<serde_json::Value> = lines
        .iter()
        .map(|check| {
            serde_json::json!({
                "name": check.name,
                "status": check.status.name(),
                "text": check.text,
                "fix": check.fix,
            })
        })
        .collect();
    let healthy = healthy(lines);
    let mut text = serde_json::json!({ "healthy": healthy, "checks": checks }).to_string();
    text.push('\n');
    (text, healthy)
}

/// Checks the setup for `model`, prints the report and returns the exit code this process should end with.
pub fn check(bridge_dir: &Path, model: &ModelRef, address: Option<(String, String)>, asked: Options) -> i32 {
    let variable = key_variable(&model.provider);
    let found = variable.and_then(|name| keys::locate_key(name, &login_env::lookup, &SystemVault));
    #[cfg(windows)]
    let checks = {
        // A non-Unicode policy is invalid, never equivalent to an absent policy.
        let policy = std::env::var_os("VAYUN_TASK_POLICY");
        let input = native::Inputs {
            model,
            address: address
                .as_ref()
                .filter(|(name, _)| name == crate::providers::ADDRESS_VARIABLE)
                .map(|(_, value)| value.as_str()),
            key: found.as_ref().map(|(key, source)| (key.as_str(), *source)),
            policy: policy.as_ref().map(|raw| raw.to_str().unwrap_or_default()),
            ping: asked.ping,
        };
        native::windows_checks(bridge_dir, input)
    };
    #[cfg(not(windows))]
    let checks = lines(&Facts {
        desktop: desktop(bridge_dir),
        model: model.clone(),
        key: variable.map(|name| (name, found.as_ref().map(|(_, source)| *source))),
        probe: probe(
            bridge_dir,
            model,
            variable
                .map(String::from)
                .zip(found.map(|(value, _)| value))
                .into_iter()
                .chain(address)
                .collect(),
            asked,
        ),
        ping_asked: asked.ping,
        checkout: bridge_dir.join(".venv").is_dir(),
    });
    print_checks(&checks, asked)
}

fn print_checks(checks: &[Line], asked: Options) -> i32 {
    let (text, healthy) = if asked.json {
        json_report(checks)
    } else {
        report(checks, asked.ping)
    };
    print!("{text}");
    if healthy {
        0
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    #[test]
    fn only_the_doctor_flag_starts_the_check_and_ping_is_opt_in() {
        assert_eq!(options(&words(&["--doctor"])), Some(Ok(Options::default())));
        assert_eq!(
            options(&words(&["--doctor", "--ping"])),
            Some(Ok(Options {
                ping: true,
                json: false
            }))
        );
        assert_eq!(options(&words(&["--mcp"])), None);
        assert_eq!(options(&[]), None);
    }

    #[test]
    fn json_is_opt_in_and_combines_with_ping_in_either_order() {
        assert_eq!(
            options(&words(&["--doctor", "--json"])),
            Some(Ok(Options {
                ping: false,
                json: true
            }))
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
}
