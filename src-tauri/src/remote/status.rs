//! A decision check is bound to the most recent plan tree. The socket cannot supply a
//! destination, a prompt or arbitrary text. Checks never reach the overlay or the driver.
use super::{RemoteAction, RemoteHub, Reply};
use crate::settings::Settings;
use serde_json::{json, Value};
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::time::{Duration, Instant};

const FRESH: Duration = Duration::from_secs(3);

#[derive(Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionCheck {
    pub(crate) task: String,
    id: String,
    step: String,
    pub(crate) labels: Vec<String>,
}

// Never put observation text in diagnostics, including malformed requests.
impl std::fmt::Debug for DecisionCheck {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt.debug_struct("DecisionCheck")
            .field("count", &self.labels.len())
            .finish()
    }
}

pub(super) fn identifier(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn label_allowed(label: &str) -> bool {
    if label.trim() != label || !(2..=80).contains(&label.chars().count()) {
        return false;
    }
    let words = if let Some(percent) = label.strip_suffix('%') {
        let Some((words, number)) = percent.rsplit_once(' ') else {
            return false;
        };
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) || (number.len() > 2 && number != "100") {
            return false;
        }
        words
    } else {
        label
    };
    let lower = words.to_ascii_lowercase();
    let sensitive = lower.split_whitespace().any(|w| {
        (w.is_ascii() && w.len() >= 20)
            || matches!(
                w,
                "password"
                    | "passcode"
                    | "secret"
                    | "bearer"
                    | "token"
                    | "credential"
                    | "key"
                    | "pin"
                    | "otp"
                    | "code"
                    | "login"
                    | "email"
                    | "address"
                    | "account"
                    | "card"
                    | "phone"
                    | "user"
                    | "username"
                    | "name"
                    | "balance"
                    | "payment"
                    | "recipient"
                    | "welcome"
                    | "history"
                    | "log"
            )
    }) || [
        "รหัส",
        "คีย์",
        "ความลับ",
        "บัญชี",
        "ชื่อ",
        "ที่อยู่",
        "โทรศัพท์",
        "อีเมล",
        "บัตร",
        "ยอดเงิน",
        "ประวัติ",
    ]
    .iter()
    .any(|term| words.contains(term));
    !sensitive
        && !words.trim().is_empty()
        && words
            .chars()
            .all(|c| c.is_ascii_alphabetic() || matches!(c, ' ' | '\u{e01}'..='\u{e3a}' | '\u{e40}'..='\u{e4e}'))
}

impl DecisionCheck {
    pub(super) fn parse(mut value: Value) -> Option<Self> {
        value.as_object_mut()?.remove("type");
        let check: Self = serde_json::from_value(value).ok()?;
        (identifier(&check.id)
            && identifier(&check.step)
            && !check.task.is_empty()
            && check.task.len() <= 256
            && (1..=4).contains(&check.labels.len())
            && check.labels.iter().all(|text| label_allowed(text)))
        .then_some(check)
    }

    pub(crate) fn result(&self, state: &str) -> String {
        json!({"type":"decision_result", "id":self.id, "task":self.task, "state":state}).to_string()
    }
}

/// Keep only short-lived fingerprints of the explicitly marked status rows, never an entire tree.
struct Observation {
    task: String,
    step: String,
    hash: RandomState,
    labels: Vec<u64>,
    since: Instant,
}

fn numbered(row: &str) -> Option<&str> {
    let (field, text) = row.split_once(char::is_whitespace)?;
    let number = field
        .strip_prefix('[')
        .and_then(|n| n.strip_suffix(']'))
        .unwrap_or(field);
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(text.trim())
}

fn status_label<'a>(row: &'a str, excluded: &mut Option<usize>) -> Option<&'a str> {
    let row = row.trim_start_matches(['+', '~']);
    let text = row.trim_start();
    let depth = row.len() - text.len();
    if excluded.is_some_and(|n| depth > n) || text.is_empty() {
        return None;
    }
    *excluded = None;
    let field = numbered(text);
    let role = field
        .unwrap_or(text)
        .chars()
        .take(32)
        .collect::<String>()
        .to_ascii_lowercase();
    if [
        "text field",
        "textfield",
        "text box",
        "textbox",
        "text area",
        "textarea",
        "edit",
        "password",
        "input",
        "combobox",
        "searchbox",
        "search box",
        "log",
    ]
    .iter()
    .any(|s| role.starts_with(s))
        || role.contains("history")
        || role.contains("ประวัติ")
        || role.contains(" log")
    {
        *excluded = Some(depth);
        return None;
    }
    if text.chars().count() > 160 {
        return None;
    }
    let text = field?;
    for role in [
        "status bar",
        "statusbar",
        "status",
        "progress bar",
        "progressbar",
        "progress indicator",
        "progressindicator",
        "alert",
        "notification",
    ] {
        if text
            .get(..role.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(role))
            && text[role.len()..].starts_with(char::is_whitespace)
        {
            let label = text[role.len()..].trim();
            return label_allowed(label).then_some(label);
        }
    }
    None
}

impl Observation {
    fn observe(&mut self, line: &str, now: Instant) -> Option<()> {
        if line.len() > 768 * 1024 {
            return None;
        }
        let answer: Value = serde_json::from_str(line).ok()?;
        if answer["dir"] != "reply"
            || answer["type"] != "step_result"
            || answer["id"] != self.step
            || answer["outcome"] != "ran"
            || answer["is_error"] != false
            || answer["note"] != ""
        {
            return None;
        }
        let mut seen = false;
        let mut excluded = None;
        for block in answer["content"].as_array()? {
            if block["type"] != "text" {
                continue;
            }
            for line in block["text"].as_str()?.lines() {
                if line.trim_start().starts_with("Tree:") {
                    if seen || !line.starts_with("Tree: full") {
                        return None;
                    }
                    seen = true;
                } else if seen {
                    if let Some(text) = status_label(line, &mut excluded) {
                        if self.labels.len() >= 1024 {
                            return None;
                        }
                        self.labels.push(self.hash.hash_one(text));
                    }
                }
            }
        }
        self.since = now;
        (!self.labels.is_empty()).then_some(())
    }
}

#[derive(Default)]
pub(crate) struct StatusChecks {
    enabled: bool,
    pub(super) generation: u64,
    pending: Option<Observation>,
    pub(super) vision: super::vision::Windows,
}

impl StatusChecks {
    pub(crate) fn configure(&mut self, settings: &Settings) {
        self.clear();
        self.enabled = enabled(settings);
        self.vision.configure(settings);
    }

    pub(crate) fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = None;
        self.vision.clear();
    }

    pub(crate) fn step(&mut self, action: &RemoteAction) {
        self.clear();
        if !self.enabled {
            return;
        }
        self.vision.step(action);
        if let RemoteAction::Step {
            task,
            id,
            code,
            risky: Some(_),
            ..
        } = action
        {
            let app = code
                .strip_prefix("computer.app(")
                .and_then(|s| s.strip_suffix(").read(view=\"tree\", full=True)"));
            if identifier(id) && app.is_some_and(|s| serde_json::from_str::<String>(s).is_ok()) {
                self.pending = Some(Observation {
                    task: task.clone(),
                    step: id.clone(),
                    hash: RandomState::new(),
                    labels: vec![],
                    since: Instant::now(),
                });
            }
        }
    }

    pub(crate) fn answered(&mut self, id: &str, line: &str) {
        self.vision.answered(id, line);
        if let Some(read) = &mut self.pending {
            if read.step == id && read.observe(line, Instant::now()).is_none() {
                self.clear();
            }
        }
    }

    fn take(&mut self, check: &DecisionCheck, now: Instant) -> Option<u64> {
        let read = self.pending.as_ref()?;
        if read.task != check.task
            || read.step != check.step
            || now.saturating_duration_since(read.since) >= FRESH
            || !check
                .labels
                .iter()
                .all(|label| read.labels.contains(&read.hash.hash_one(label)))
        {
            return None;
        }
        self.pending = None;
        Some(self.generation)
    }
}

pub(crate) fn enabled(s: &Settings) -> bool {
    s.local_decision_model
        && s.mcp_enabled
        && !s.private_mode
        && !matches!(s.decision_provider.as_str(), "" | "builtin")
}

impl RemoteHub {
    pub(crate) fn take_check(&self, check: &DecisionCheck, reply: &Reply) -> Option<u64> {
        if !self.owns_task(&check.task, reply) {
            return None;
        }
        self.checks.lock().unwrap().take(check, Instant::now())
    }

    pub(crate) fn checking(&self, check: &DecisionCheck, reply: &Reply, ticket: u64) -> bool {
        self.current_check(&check.task, reply, ticket)
    }

    pub(super) fn current_check(&self, task: &str, reply: &Reply, ticket: u64) -> bool {
        reply.0.upgrade().is_some()
            && self.owns_task(task, reply)
            && self.checks.lock().unwrap().generation == ticket
    }
}

#[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
mod tests {
    use super::*;
    use crate::remote::parse_action;

    const FIXTURE: &str = include_str!("../../../protocol/mcp-decision.jsonl");

    fn check() -> DecisionCheck {
        let action = parse_action(FIXTURE.lines().next().unwrap()).unwrap();
        assert!(action.worker_line().is_none() && action.overlay_request().is_none());
        let RemoteAction::Decision(check) = action else {
            panic!()
        };
        check
    }

    fn settings() -> Settings {
        Settings {
            mcp_enabled: true,
            local_decision_model: true,
            decision_provider: "ollama".into(),
            decision_model: "example".into(),
            ..Settings::default()
        }
    }

    fn read() -> RemoteAction {
        RemoteAction::Step {
            task: "t6".into(),
            id: check().step,
            title: "Check".into(),
            code: r#"computer.app("Display").read(view="tree", full=True)"#.into(),
            risky: Some(false),
        }
    }

    fn observation(label: &str) -> String {
        json!({"dir":"reply","type":"step_result","outcome":"ran","is_error":false,"note":"","id":check().step,
            "content":[{"type":"text","text":format!("Window 0\nTree: full\n{label}")}]})
        .to_string()
    }

    #[test]
    fn status_reply_is_private_and_contains_no_text_from_the_screen() {
        let request = check();
        let reply = request.result("loading");
        assert_eq!(
            serde_json::from_str::<Value>(&reply).unwrap(),
            serde_json::from_str::<Value>(FIXTURE.lines().nth(1).unwrap()).unwrap()
        );
        assert!(parse_action(&reply).is_none());
        let value: Value = serde_json::from_str(FIXTURE.lines().next().unwrap()).unwrap();
        for (name, invalid) in [
            ("labels", json!([])),
            ("labels", json!(vec!["text"; 5])),
            ("labels", json!(["alert\ntext"])),
            ("labels", json!(["Token received"])),
            ("labels", json!(["รหัสผ่าน"])),
            ("labels", json!(["amount 300"])),
            ("id", json!("alias")),
            ("provider", json!("custom")),
            ("address", json!("https://example.test")),
            ("model", json!("override")),
            ("decision", json!("allow")),
        ] {
            let mut bad = value.clone();
            bad[name] = invalid;
            assert!(parse_action(&bad.to_string()).is_none());
        }
    }

    #[test]
    fn only_an_enabled_external_adviser_may_check_an_observed_label_once() {
        let mut checks = StatusChecks::default();
        let mut request = check();
        for settings in [
            Settings::default(),
            Settings {
                private_mode: true,
                ..settings()
            },
            Settings {
                mcp_enabled: false,
                ..settings()
            },
            Settings {
                local_decision_model: false,
                ..settings()
            },
            Settings {
                decision_provider: "builtin".into(),
                ..settings()
            },
            settings(),
        ] {
            checks.configure(&settings);
            checks.step(&read());
            let line = observation(" [8] status Export in progress");
            checks.answered(&request.step, &line);
            let now = Instant::now();
            assert!(checks.take(&request, now + FRESH).is_none());
            request.task.push('x');
            assert!(checks.take(&request, now).is_none());
            request.task.pop();
            request.labels.push("Other label".into());
            assert!(checks.take(&request, now).is_none());
            request.labels.pop();
            assert_eq!(checks.take(&request, now).is_some(), enabled(&settings));
            assert!(checks.take(&request, now).is_none());
        }
    }

    #[test]
    fn ordinary_steps_partial_trees_and_editable_or_unmarked_text_cannot_be_forwarded() {
        let mut checks = StatusChecks::default();
        let request = check();
        checks.configure(&settings());
        for row in [
            "2 text Export in progress",
            "1 edit\n  2 alert Export in progress",
            "1 log\n  8 status Export in progress",
            "2 status Export in progress suffix",
            "Tree: diff\n2 status Export in progress",
        ] {
            checks.step(&read());
            checks.answered(&request.step, &observation(row));
            assert!(checks.take(&request, Instant::now()).is_none());
        }
        let mut action = read();
        if let RemoteAction::Step { risky, .. } = &mut action {
            *risky = None;
        }
        checks.step(&action);
        checks.answered(&request.step, &observation("2 status Export in progress"));
        assert!(checks.take(&request, Instant::now()).is_none());
        assert_eq!(
            status_label("[1] progress bar กำลังโหลด 50%", &mut None),
            Some("กำลังโหลด 50%")
        );
    }
}
