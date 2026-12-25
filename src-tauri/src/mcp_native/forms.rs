//! One waiting handoff on one authenticated socket. Only the app can ask a question.
//! The private challenge and the MCP elicitation ID must never be interchangeable.

use super::scrub::Scrubber;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(45); // Before the app's 50-second backstop.
const IDENTITY: [&str; 4] = ["form_call", "task", "id", "challenge"];

pub(super) fn supports(capabilities: &Value) -> bool {
    // Before URL elicitation, an empty object meant form support.
    capabilities["elicitation"]
        .as_object()
        .is_some_and(|modes| modes.is_empty() || modes.get("form").is_some_and(Value::is_object))
}

pub(super) enum Output {
    Client(Value),
    App(Value),
}

struct Offer {
    owner: Value,
    call: String,
    awaiting_acceptance: bool,
    last_challenge: Option<String>,
}

struct Question {
    identity: Value,
    text: String,
    request: Option<String>,
    deadline: Instant,
}

#[derive(Default)]
pub(super) struct Forms {
    offer: Option<Offer>,
    pending: Option<Question>,
}

pub(super) fn nonce() -> Option<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(format!("{:032x}", u128::from_be_bytes(bytes)))
}

fn answer(mut identity: Value, decision: &str) -> Output {
    identity["type"] = json!("form_result");
    identity["decision"] = json!(decision);
    Output::App(identity)
}

fn prompt(id: &str, question: &str) -> Output {
    let (heading, title) = if question.chars().any(|c| ('\u{0e00}'..='\u{0e7f}').contains(&c)) {
        ("Vayun ขออนุญาตทำขั้นตอนนี้", "อนุญาตเฉพาะขั้นตอนนี้")
    } else {
        ("Vayun needs your permission for this step.", "Allow this step")
    };
    Output::Client(json!({
        "jsonrpc":"2.0", "id":id, "method":"elicitation/create",
        "params":{
            "mode":"form", "message":format!("{heading}\n\n{question}"),
            "requestedSchema":{
                "type":"object", "properties":{"allow":{"type":"boolean","title":title}}, "required":["allow"]
            }
        }
    }))
}

impl Forms {
    /// Offer only while the parent tools/call is waiting. No form capability for detached tasks.
    pub(super) fn offer(&mut self, owner: &Value) -> Option<String> {
        if self.offer.is_some() || !(owner.is_string() || owner.is_i64() || owner.is_u64()) {
            return None;
        }
        let call = nonce()?;
        self.offer = Some(Offer {
            owner: owner.clone(),
            call: call.clone(),
            awaiting_acceptance: true,
            last_challenge: None,
        });
        Some(call)
    }

    pub(super) fn app(&mut self, message: &Value, task: Option<&str>, scrub: &Scrubber) -> Vec<Output> {
        if message.get("dir").is_some() {
            return vec![];
        }
        if message["type"] == "cancel_form" {
            if self
                .pending
                .as_ref()
                .is_some_and(|q| q.identity["challenge"] == message["challenge"])
            {
                return self.withdraw(false);
            }
            return vec![];
        }
        if message["type"] != "ask_form" {
            return vec![];
        }
        let mut identity = json!({});
        for key in IDENTITY {
            if message[key]
                .as_str()
                .is_none_or(|s| s.trim().is_empty() || s.len() > 256)
            {
                return vec![];
            }
            identity[key] = message[key].clone();
        }
        let question = message["question"].as_str().unwrap_or_default();
        let Some(offer) = &mut self.offer else {
            return vec![answer(identity, "local")];
        };
        if message["form_call"] != offer.call
            || message.as_object().is_none_or(|m| m.len() != IDENTITY.len() + 2)
            || question.trim().is_empty()
            || question.len() > 4096
            || task.is_some_and(|id| message["task"] != id)
            || (task.is_none() && !offer.awaiting_acceptance)
        {
            if self.pending.as_ref().is_some_and(|q| q.identity == identity) {
                return self.revoke();
            }
            return vec![answer(identity, "local")];
        }
        if offer.last_challenge.as_deref() == message["challenge"].as_str() {
            return vec![];
        }
        offer.last_challenge = message["challenge"].as_str().map(str::to_owned);
        let mut output = self.withdraw(false);
        self.pending = Some(Question {
            identity,
            text: scrub.text(question),
            request: None,
            deadline: Instant::now() + WAIT,
        });
        if task.is_some() {
            output.extend(self.accepted(task));
        }
        output
    }

    /// An ask_form can race ahead of accepted. Wait for the owning task ID without resetting the clock.
    pub(super) fn accepted(&mut self, task: Option<&str>) -> Vec<Output> {
        let Some(offer) = &mut self.offer else { return vec![] };
        offer.awaiting_acceptance = false;
        let Some(q) = &mut self.pending else { return vec![] };
        if q.identity["task"].as_str() != task || Instant::now() >= q.deadline {
            return self.revoke();
        }
        if q.request.is_some() {
            return vec![];
        }
        let Some(request) = nonce().filter(|id| offer.owner != *id) else {
            return self.revoke();
        };
        let message = prompt(&request, &q.text);
        q.request = Some(request);
        vec![message]
    }

    pub(super) fn reply(&mut self, rpc: &Value) -> Vec<Output> {
        let Some(q) = &self.pending else { return vec![] };
        if q.request.is_none() || rpc["id"].as_str() != q.request.as_deref() || rpc.get("method").is_some() {
            return vec![];
        }
        let q = self.pending.take().expect("matched question");
        let result = &rpc["result"];
        let decision = if Instant::now() >= q.deadline || rpc["jsonrpc"] != "2.0" || rpc.get("error").is_some() {
            "local"
        } else {
            match result["action"].as_str() {
                Some("accept") if result["content"] == json!({"allow":true}) => "allow",
                Some("accept" | "cancel" | "decline") => "skip",
                _ => "local",
            }
        };
        vec![answer(q.identity, decision)]
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(|q| q.deadline)
    }

    pub(super) fn expire(&mut self) -> Vec<Output> {
        if self.deadline().is_some_and(|at| Instant::now() >= at) {
            self.revoke()
        } else {
            vec![]
        }
    }

    fn withdraw(&mut self, local: bool) -> Vec<Output> {
        let Some(q) = self.pending.take() else { return vec![] };
        let mut output = Vec::new();
        if local {
            output.push(answer(q.identity, "local"));
        }
        if let Some(id) = q.request {
            output.push(Output::Client(json!({
                "jsonrpc":"2.0", "method":"notifications/cancelled", "params":{"requestId":id}
            })));
        }
        output
    }

    pub(super) fn revoke(&mut self) -> Vec<Output> {
        self.withdraw(true)
    }

    pub(super) fn clear(&mut self) -> Vec<Output> {
        self.offer = None;
        self.revoke()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire(kind: &str) -> Value {
        include_str!("../../../protocol/mcp-forms.jsonl")
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|v| v["type"] == kind)
            .unwrap()
    }

    fn offered() -> (Forms, Value) {
        let mut forms = Forms::default();
        let mut ask = wire("ask_form");
        let call = forms.offer(&json!(22)).unwrap();
        assert!(call.len() == 32 && call.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(forms.offer(&json!(23)).is_none());
        ask["form_call"] = json!(call);
        (forms, ask)
    }

    fn accepted(requests: &[Output]) -> Value {
        let [Output::Client(request)] = requests else {
            panic!("expected one prompt")
        };
        assert_eq!(request["method"], "elicitation/create");
        json!({"jsonrpc":"2.0","id":request["id"],"result":{"action":"accept","content":{"allow":true}}})
    }

    fn decision(outputs: &[Output], ask: &Value, decision: &str) {
        let mut expected = wire("form_result");
        expected["form_call"] = ask["form_call"].clone();
        expected["decision"] = json!(decision);
        assert!(matches!(outputs.first(), Some(Output::App(value)) if value == &expected));
    }

    #[test]
    fn only_legacy_or_explicit_form_clients_qualify() {
        assert!(supports(&json!({"elicitation":{}})));
        assert!(supports(&json!({"elicitation":{"form":{},"url":{}}})));
        for value in [json!(null), json!({"url":{}}), json!({"form":true}), json!("form")] {
            assert!(!supports(&json!({"elicitation":value})));
        }
        assert!(!supports(&json!({})));
    }

    #[test]
    fn early_question_waits_for_its_own_accepted_task_and_shares_only_scrubbed_text() {
        let (mut forms, mut ask) = offered();
        let scrub = Scrubber::fixture();
        ask["question"] = json!("บันทึก /home/Example/draft?");
        assert!(forms.app(&ask, None, &scrub).is_empty());
        let deadline = forms.deadline().unwrap();
        let output = forms.accepted(Some("t6"));
        assert_eq!(forms.deadline(), Some(deadline));
        let [Output::Client(request)] = output.as_slice() else {
            panic!("expected a form")
        };
        let params = &request["params"];
        let question = params["message"].as_str().unwrap();
        assert!(question.contains("ขออนุญาต") && !question.contains("Example"));
        assert_eq!(params["requestedSchema"]["required"], json!(["allow"]));
        assert_eq!(
            params["requestedSchema"]["properties"]["allow"],
            json!({
                "type":"boolean","title":"อนุญาตเฉพาะขั้นตอนนี้"
            })
        );
        assert!(!request.to_string().contains(ask["form_call"].as_str().unwrap()));
        assert!(!request.to_string().contains(ask["challenge"].as_str().unwrap()));
        let reply = accepted(&output);
        assert!(forms.app(&ask, Some("t6"), &scrub).is_empty());
        decision(&forms.reply(&reply), &ask, "allow");
        assert!(forms.reply(&reply).is_empty());
        assert!(forms.app(&ask, Some("t6"), &scrub).is_empty());

        let (mut other, ask) = offered();
        assert!(other.app(&ask, None, &scrub).is_empty());
        decision(&other.accepted(Some("other")), &ask, "local");
    }

    #[test]
    fn unsupported_or_foreign_questions_stay_local_and_broadcasts_are_ignored() {
        let (mut forms, mut ask) = offered();
        let scrub = Scrubber::fixture();
        decision(&forms.app(&ask, Some("other"), &scrub), &ask, "local");
        ask["preview"] = json!("");
        decision(&forms.app(&ask, Some("t6"), &scrub), &ask, "local");
        ask["dir"] = json!("event");
        assert!(forms.app(&ask, Some("t6"), &scrub).is_empty());
        assert!(forms.deadline().is_none());
    }

    #[test]
    fn only_an_unambiguous_boolean_yes_can_authorize_the_current_question() {
        let scrub = Scrubber::fixture();
        for (result, expected) in [
            (json!({"action":"accept","content":{"allow":false}}), "skip"),
            (json!({"action":"accept","content":{"allow":"true"}}), "skip"),
            (json!({"action":"accept","content":{"allow":1}}), "skip"),
            (
                json!({"action":"accept","content":{"allow":true,"other":false}}),
                "skip",
            ),
            (json!({"action":"accept","content":{}}), "skip"),
            (json!({"action":"decline"}), "skip"),
            (json!({"action":"cancel"}), "skip"),
            (json!(null), "local"),
        ] {
            let (mut forms, ask) = offered();
            let mut rpc = accepted(&forms.app(&ask, Some("t6"), &scrub));
            rpc["result"] = result;
            decision(&forms.reply(&rpc), &ask, expected);
        }
    }

    #[test]
    fn cancellation_and_replacement_invalidate_the_old_answer() {
        let (mut forms, mut ask) = offered();
        let scrub = Scrubber::fixture();
        let reply = accepted(&forms.app(&ask, Some("t6"), &scrub));
        let cancelled = forms.app(&wire("cancel_form"), Some("t6"), &scrub);
        assert!(matches!(cancelled.as_slice(), [Output::Client(v)]
            if v["method"] == "notifications/cancelled" && v["params"]["requestId"] == reply["id"]));
        ask["challenge"] = json!("next");
        let next = accepted(&forms.app(&ask, Some("t6"), &scrub));
        assert!(forms.reply(&reply).is_empty());
        assert!(forms.app(&wire("cancel_form"), Some("t6"), &scrub).is_empty());
        assert!(!forms.clear().is_empty());
        assert!(forms.offer(&json!(23)).is_some());
        assert!(forms.reply(&next).is_empty());
    }

    #[test]
    fn timeouts_errors_and_pauses_fall_back_even_if_the_answer_races_the_timer() {
        let scrub = Scrubber::fixture();
        for reason in ["timer", "late", "error", "pause"] {
            let (mut forms, ask) = offered();
            let mut rpc = accepted(&forms.app(&ask, Some("t6"), &scrub));
            assert!(forms.expire().is_empty());
            if matches!(reason, "timer" | "late") {
                forms.pending.as_mut().unwrap().deadline = Instant::now();
            }
            if reason == "error" {
                rpc["error"] = json!({"code":-32601,"message":"Unavailable"});
            }
            let result = match reason {
                "timer" => forms.expire(),
                "pause" => forms.revoke(),
                _ => forms.reply(&rpc),
            };
            decision(&result, &ask, "local");
            assert!(forms.reply(&rpc).is_empty());
            assert!(forms.deadline().is_none());
        }
    }
}
