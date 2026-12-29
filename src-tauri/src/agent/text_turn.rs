//! Who may continue a text-only Act or Guide turn. Its recap can hold a goal
//! and window captions approved for one local model, so only the local bar
//! worker that ran the turn can receive it. An MCP turn has no follow-up.
use super::{Admission, Worker};
pub(super) use crate::native_agent::text_handoff_requested as requested;
use serde_json::Value;

/// The last admitted turn. Set by the selected worker, never by a command.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum TextTurn {
    /// Another worker, which keeps its own follow-up rules.
    #[default]
    Other,
    /// A request typed in the local bar, for this mode only.
    Bar(&'static str),
    /// An authenticated MCP request, or a refused worker with its marker.
    Handoff,
    /// A local turn whose settings changed, even if they were changed back.
    Revoked,
}

impl TextTurn {
    pub(super) fn of(worker: Option<&Worker>, mode: &str) -> Self {
        let Some(worker) = worker else {
            return Self::Other;
        };
        let config = match worker {
            #[cfg(not(windows))]
            Worker::Process => return Self::Other,
            Worker::Drive(config) | Worker::Handoff(config) | Worker::UiDemo(config) | Worker::UiLocal(config) => {
                config
            }
        };
        if requested(config) {
            return Self::Handoff;
        }
        if !cfg!(windows) || !matches!(worker, Worker::UiLocal(_)) {
            return Self::Other;
        }
        match super::profile(config).args.get(1).map(String::as_str) {
            Some("--local-act") => Self::Bar("act"),
            // An explicit Dry preview shares this worker and keeps its rules.
            Some("--local-preview") if mode != "dry" => Self::Bar("guide"),
            _ => Self::Other,
        }
    }
}

/// Check the original line. `deferred_mode` drops unknown fields and accepts
/// Background, and an ordinary parse keeps the last of two modes.
pub(super) fn foreground_mode(line: &str) -> Option<&'static str> {
    let command = crate::mcp_native::parse_json(line.as_bytes())?;
    let background = command.get("background");
    if command["dir"] != "command"
        || command["type"] != "set_mode"
        || background.is_some_and(|value| value != false)
        || command.as_object()?.len() != 3 + usize::from(background.is_some())
    {
        return None;
    }
    ["act", "guide", "dry"]
        .into_iter()
        .find(|mode| command["mode"].as_str() == Some(*mode))
}

// The selector and the worker check the other fields, including the saved
// language and app notes. Spoken or partial words never continue a turn.
fn typed(line: &str) -> bool {
    crate::mcp_native::parse_json(line.as_bytes()).is_some_and(|command| {
        command["dir"] == "command"
            && command["type"] == "follow_up"
            && ["early", "background", "steer"]
                .iter()
                .all(|key| command.get(*key).is_none())
    })
}

impl Admission {
    /// A follow-up has no mode of its own, only the one selected before it.
    pub(super) fn bind_text(&mut self, worker: Option<&Worker>, command: &Value, pending: Option<&str>) {
        let selected = pending.and_then(|line| serde_json::from_str::<Value>(line).ok());
        let mode = selected.as_ref().unwrap_or(command)["mode"].as_str().unwrap_or("");
        self.text_turn = TextTurn::of(worker, mode);
        self.text_seen |= self.text_turn != TextTurn::Other;
    }

    fn names_task(&self, command: &Value) -> bool {
        command["task"]
            .as_str()
            .is_some_and(|task| Some(task) == self.task.as_deref())
    }

    /// Whether this policy decides a follow-up. Once text has been requested,
    /// an id other than the admitted task's may recall that text, so it can
    /// not reach the worker that happens to run now.
    pub(super) fn text_follow_up(&self, command: &Value) -> bool {
        self.text_turn != TextTurn::Other || (self.text_seen && !self.names_task(command))
    }

    /// `worker` is the current selection, and no longer the local bar's unless
    /// the same configuration still runs. The mode must be fresh and equal.
    pub(super) fn continues_text(&self, command: &Value, line: &str, worker: Option<&Worker>) -> bool {
        let Some(mode) = self.pending_mode.as_deref().and_then(foreground_mode) else {
            return false;
        };
        self.text_turn == TextTurn::Bar(mode)
            && TextTurn::of(worker, mode) == self.text_turn
            && self.local_overlay
            && !self.stop_sent
            && self.names_task(command)
            && typed(line)
    }
}
