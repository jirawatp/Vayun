//! A task another agent asks for waits here until the bar's page takes it up.
//! It must come back as that agent sent it.
use super::Core;
use crate::remote::{self, RemoteAction};
use serde_json::Value;

/// Only one start can wait for the overlay. Retain the original request until
/// its one-time ID is claimed. Nothing supplied by the page can upgrade Dry.
#[derive(Debug)]
pub(super) struct Pending<R> {
    pub reply: R,
    pub generation: u64,
    pub scope_revision: Option<u64>,
    pub request: RemoteAction,
}

fn matches_start(request: &RemoteAction, command: &Value) -> bool {
    let (kind, text, mode) = match request {
        RemoteAction::RunTask { text, mode } => ("start", text, mode),
        RemoteAction::Begin { text, mode } => ("drive", text, mode),
        _ => return false,
    };
    command["dir"] == "command"
        && command["type"] == kind
        && command["task"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && s.len() <= 256)
        && command["mode"].as_str() == Some(mode.as_str())
        && command["text"].as_str() == Some(text.as_str())
        && !has_overrides(command)
}

pub(super) fn has_overrides(command: &Value) -> bool {
    ["background", "early", "steer"]
        .iter()
        .any(|key| command.get(key).is_some_and(|v| v != false))
}

pub(super) fn claim<R>(
    line: &str,
    asked: Option<&str>,
    waiting: &remote::Waiting<Pending<R>>,
    now: std::time::Instant,
    reject: impl FnOnce(R),
) -> remote::Asker<Pending<R>> {
    let result = remote::asker(line, asked, waiting, now);
    let remote::Asker::Agent(pending) = result else {
        return result;
    };
    let command = serde_json::from_str::<Value>(line).unwrap_or_default();
    if matches_start(&pending.request, &command) {
        remote::Asker::Agent(pending)
    } else {
        reject(pending.reply);
        remote::Asker::Lapsed(stopped(&command))
    }
}

pub(super) fn stopped(command: &Value) -> String {
    serde_json::json!({"dir":"event","type":"stopped","task":command["task"]}).to_string()
}

pub(super) fn current(core: &Core, generation: u64) -> bool {
    let server = core.remote.lock().unwrap();
    server.is_some() && core.bar_inbox.lock().unwrap().generation() == generation
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn local_handoff_cannot_change_the_request_during_overlay_delivery() {
        use crate::remote::{Asker, Waiting};
        use std::time::Instant;
        for drive in [false, true] {
            let text = "sample".to_owned();
            let mode = "dry".to_owned();
            let action = if drive {
                RemoteAction::Begin { text, mode }
            } else {
                RemoteAction::RunTask { text, mode }
            };
            let kind = if drive { "drive" } else { "start" };
            for (key, value) in [
                ("type", json!(if drive { "start" } else { "drive" })),
                ("mode", json!("act")),
                ("text", json!("substitution")),
                ("background", json!(true)),
                ("early", json!(true)),
                ("steer", json!(true)),
                ("mode", json!("dry")),
            ] {
                let held = Waiting::default();
                let now = Instant::now();
                let id = held
                    .hold(
                        Pending {
                            request: action.clone(),
                            reply: (),
                            generation: 7,
                            scope_revision: None,
                        },
                        now,
                    )
                    .unwrap();
                let mut message = json!({"dir":"command", "type":kind, "mode":"dry", "task":"sample", "text":"sample"});
                message[key] = value;
                let line = message.to_string();
                let mut declined = false;
                let result = claim(&line, Some(&id), &held, now, |()| declined = true);
                assert_eq!(declined, matches!(result, Asker::Lapsed(_)));
                assert_eq!(
                    matches!(result, Asker::Agent(_)),
                    message["mode"] == "dry" && key == "mode",
                    "{key}"
                );
                assert!(!held.current(&id, now));
            }
        }
    }
}
