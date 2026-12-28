//! Advisory only. A state can stop or delay a step, never verify it or grant permission.
use super::{status, Next, Observation, Plan, Query, Stage};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[derive(PartialEq, Eq)]
pub(in crate::mcp_native) enum Selection {
    Off,
    Builtin,
    External {
        provider: String,
        model: String,
        address: String,
        vision: bool,
    },
}

impl Selection {
    pub(in crate::mcp_native) fn parse(s: &Value) -> Option<Self> {
        if !s.is_object() {
            return None;
        }
        match s.get("localDecisionModel") {
            None | Some(Value::Bool(false)) => return Some(Self::Off),
            Some(Value::Bool(true)) => {
                if !s["mcpEnabled"].as_bool()? || s["privateMode"].as_bool()? {
                    // Private plans can still use their checked, non-visual actions.
                    return Some(Self::Off);
                }
            }
            _ => return None,
        }
        let provider = s.get("decisionProvider").map_or(Some("builtin"), Value::as_str)?;
        if provider == "builtin" {
            return Some(Self::Builtin);
        }
        let model = s["decisionModel"].as_str()?;
        let address = s.get("decisionAddress").map_or(Some(""), Value::as_str)?;
        Some(Self::External {
            provider: provider.to_owned(),
            model: model.to_owned(),
            address: address.to_owned(),
            vision: s["decisionVision"] == true,
        })
    }
}

#[derive(Default)]
pub(super) struct Hints {
    pub(super) choice: Option<usize>,
    local: Option<&'static str>,
    external: Option<&'static str>,
    labels: Vec<String>,
}

impl Hints {
    pub(super) fn finish(&mut self, record: &mut Value) {
        let hints = std::mem::take(self);
        if let Some(index) = hints.choice {
            record["choice"] = json!(index);
        }
        if let Some(state) = hints.local {
            record["local_status"] = json!(state);
        }
        if let Some(state) = hints.external {
            record["decision_status"] = json!(state);
        }
    }
}

fn progress(s: &str) -> String {
    let stem = s
        .rsplit_once(' ')
        .filter(|(_, pct)| {
            pct.strip_suffix('%')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .map_or(s, |(base, _)| base);
    stem.to_lowercase()
}

impl Plan {
    pub(super) fn poll(&mut self, deadline: Instant) -> Next {
        self.stage = Stage::Poll(deadline);
        Next::Wait(Duration::from_millis(150).min(deadline.saturating_duration_since(Instant::now())))
    }

    fn blocked(&mut self) -> Next {
        self.record("check failed");
        Next::Done(self.report(Some("check_not_met")))
    }

    pub(super) fn advise(&mut self, after: &Observation, deadline: Instant) -> Option<Next> {
        let before = self.before.as_ref()?;
        match &self.selection {
            Selection::Off => return None,
            _ if before.covered || after.covered => return None,
            Selection::External { provider, .. } if self.hints.choice.is_none() => {
                let labels = status::external_labels(&before.raw, &after.raw, &self.typed);
                if self.hints.external.is_none() {
                    if labels.is_empty() {
                        return None;
                    }
                    let now = Instant::now();
                    let budget = crate::decision::decisions_status_timeout(provider);
                    let until = match budget {
                        Some(limit) if now < deadline => now + limit + Duration::from_millis(500),
                        _ => deadline.min(now + Duration::from_millis(1800)),
                    };
                    self.stage = Stage::Advice(deadline, budget.map(|_| now));
                    self.hints.labels = labels;
                    return Some(Next::Ask {
                        query: Query::Status,
                        fields: json!({"labels":self.hints.labels}),
                        until,
                    });
                }
                let loading = self.hints.external == Some("loading");
                if labels == self.hints.labels {
                    return loading.then(|| self.poll(deadline));
                }
                let state = status::classify(&before.raw, &after.raw);
                if state != "blocked"
                    && loading
                    && labels
                        .iter()
                        .any(|s| self.hints.labels.iter().any(|p| progress(p) == progress(s)))
                {
                    return Some(self.poll(deadline));
                }
                self.hints.local = Some(state);
            }
            _ => self.hints.local = Some(status::classify(&before.raw, &after.raw)),
        }
        match self.hints.local {
            Some("blocked") => Some(self.blocked()),
            Some("loading") => Some(self.poll(deadline)),
            _ => None,
        }
    }

    pub(super) fn advised(&mut self, reply: &Value, deadline: Instant) -> Next {
        let state = match reply["state"].as_str() {
            Some("blocked") => "blocked",
            Some("loading") => "loading",
            Some("unknown") => "unknown",
            Some("ready") => "ready",
            _ => "unavailable",
        };
        self.hints.external = Some(state);
        match state {
            "blocked" => self.blocked(),
            "unavailable" => {
                self.record("check failed");
                Next::Done(self.report(Some("decision_unavailable")))
            }
            "loading" => self.poll(deadline),
            // Always verify the postcondition on a new read after a network roundtrip.
            _ => self.read(Stage::Check(deadline)),
        }
    }
}
