//! The realtime wire the task model uses when a live model chooses the actions (`brain_port.BrainWire`,
//! `live_brain.QwenWire`): text and pictures in, one reply of text and calls out, priced against the budget.
//!
//! One conversation: [`BrainWire::text`], [`BrainWire::output`] and [`BrainWire::picture`] add to it; only
//! [`BrainWire::reply`] asks the model, and [`BrainWire::receive`] collects that one reply. The calls are the model's
//! wishes: the caller turns each into a `computer_use` call that goes through the gate, the arbiter, hands-off and
//! the scope like any model's. Nothing here runs or approves one.
//!
//! The OpenAI variant shares the same reply logic with the OpenAI event names. It has not been measured live; its
//! reopen thresholds are Qwen's until it is.

use std::collections::HashSet;
use std::fmt;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Map, Value};

use super::port::{SetupFault, Tool};
use super::wire::{cost_usd, count, Budget, Wire};

pub const QWEN_MODEL: &str = "qwen3.8-omni-flash-realtime";
pub const OPENAI_MODEL: &str = super::voice::MODEL;
/// A whole reply is waited for this long; then the caller gives up on it ([`BrainWire::timed_out`]).
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(120);
/// Input tokens of the last reply past which the next call starts again from a record.
pub const REOPEN_AT: u64 = 24_000;
/// Pictures given since the opening past which it does too: each rides on its own audio turn, and the server
/// queues at most 8.
pub const PICTURES_AT: usize = 6;
/// The server closes the connection on a picture of about 256 KB of base64 or more: the caller makes it smaller.
pub const PICTURE_B64_MAX: usize = 200_000;
/// 0.2 s of 16 kHz 16-bit mono: what a Qwen picture rides on.
const SILENCE_BYTES: usize = 6400;
const MAX_CALLS: usize = 32;
const MAX_TEXT: usize = 64 * 1024;
const MAX_ARGUMENTS: usize = 64 * 1024;

/// A priced Model Studio region (`live_qwen.PRICES`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
    CnBeijing,
    ApSoutheast1,
}

impl Region {
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim() {
            "cn-beijing" => Some(Self::CnBeijing),
            "ap-southeast-1" => Some(Self::ApSoutheast1),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::CnBeijing => "cn-beijing",
            Self::ApSoutheast1 => "ap-southeast-1",
        }
    }

    /// USD per million tokens: input text, input audio, output text, output audio (price list of 2026-12-20).
    fn rates(self) -> [f64; 4] {
        match self {
            Self::CnBeijing => [0.212, 0.848, 0.636, 1.696],
            Self::ApSoutheast1 => [0.23, 0.93, 0.7, 1.87],
        }
    }
}

/// The workspace's realtime address (`live_qwen.endpoint`), or None for a workspace ID that is not one.
pub fn endpoint(region: Region, workspace: &str) -> Option<String> {
    let bytes = workspace.as_bytes();
    let valid = (2..=63).contains(&bytes.len())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
        && bytes.first() != Some(&b'-')
        && bytes.last() != Some(&b'-');
    let region = region.as_str();
    valid.then(|| {
        format!(
            "wss://{workspace}.{region}.maas.aliyuncs.com/api-ws/v1/realtime?model={QWEN_MODEL}"
        )
    })
}

/// One Qwen reply's price (`live_qwen.price`), or None for a usage that does not add up.
pub fn qwen_price(usage: &Value, region: Region) -> Option<f64> {
    let rates = region.rates();
    let mut total = 0.0;
    for (side, text, audio) in [
        ("input", rates[0], rates[1]),
        ("output", rates[2], rates[3]),
    ] {
        let tokens = usage[format!("{side}_tokens")].as_u64()?;
        let details = &usage[format!("{side}_tokens_details")];
        let spoken = match details.get("audio_tokens") {
            None => tokens,
            Some(value) => value.as_u64()?,
        };
        if spoken > tokens {
            return None;
        }
        total += (tokens - spoken) as f64 * text + spoken as f64 * audio;
    }
    Some(total / 1_000_000.0)
}

/// Which realtime service the task model is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Qwen(Region),
    OpenAi,
}

impl Provider {
    pub fn model(self) -> &'static str {
        match self {
            Self::Qwen(_) => QWEN_MODEL,
            Self::OpenAi => OPENAI_MODEL,
        }
    }

    fn says(self, kind: &str) -> bool {
        match self {
            Self::Qwen(_) => matches!(
                kind,
                "response.text.delta" | "response.audio_transcript.delta"
            ),
            Self::OpenAi => matches!(
                kind,
                "response.output_text.delta" | "response.output_audio_transcript.delta"
            ),
        }
    }
}

/// A call the model asked for, as `{"id", "name", "args"}`.
#[derive(Clone, PartialEq)]
pub struct BrainCall {
    pub id: String,
    pub name: String,
    pub args: Map<String, Value>,
}

impl fmt::Debug for BrainCall {
    // Both names and arguments are provider-controlled.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrainCall")
            .field("argument_count", &self.args.len())
            .finish()
    }
}

/// One whole reply (`brain_port.Reply`).
#[derive(Clone, Default, PartialEq)]
pub struct Reply {
    pub text: String,
    pub calls: Vec<BrainCall>,
    pub usd: f64,
    pub input_tokens: u64,
}

impl fmt::Debug for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reply")
            .field("text", &format_args!("{} chars", self.text.len()))
            .field("calls", &self.calls)
            .field("usd", &self.usd)
            .field("input_tokens", &self.input_tokens)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrainFault {
    NotReady,
    /// The wire failed or was closed: open a new one, from a record of the task.
    Closed,
    /// A reply is being collected: wait for it first.
    Busy,
    /// The budget is spent; the task fails with [`Budget::capped_reason`].
    Capped,
    Limit,
    PictureTooLarge,
    NotAPicture,
    /// The model refused or failed (its text is not kept): the wire is closed.
    Refused,
    /// A reply's usage did not add up: the wire is closed.
    InvalidUsage,
    /// No whole reply came in time: nothing of it is used, and the wire is closed.
    TimedOut,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Setup,
    Ready,
    Closed,
}

#[derive(Default)]
struct Collector {
    response: Option<String>,
    text: String,
    calls: Vec<BrainCall>,
    ids: HashSet<String>,
}

impl Collector {
    /// An event of another reply than this one: from a reply cancelled before, never this one's.
    fn stale(&self, id: Option<&str>) -> bool {
        self.response.is_none() || self.response.as_deref() != id
    }
}

/// One conversation with the task model.
pub struct BrainWire {
    provider: Provider,
    phase: Phase,
    pictures: usize,
    reply: Option<Collector>,
    responses: HashSet<String>,
}

fn tools_of(provider: Provider, tools: &[Tool]) -> Vec<Value> {
    tools
        .iter()
        .map(|t| {
            let function =
                json!({"name": t.name, "description": t.description, "parameters": t.parameters});
            match provider {
                Provider::Qwen(_) => json!({"type": "function", "function": function}),
                Provider::OpenAi => {
                    let mut tool = function.as_object().cloned().unwrap_or_default();
                    tool.insert("type".into(), "function".into());
                    Value::Object(tool)
                }
            }
        })
        .collect()
}

/// A picture's media type, from its first bytes.
fn picture_type(b64: &str) -> Option<&'static str> {
    if b64.starts_with("iVBORw0KGgo") {
        Some("image/png")
    } else if b64.starts_with("/9j/") {
        Some("image/jpeg")
    } else {
        None
    }
}

impl BrainWire {
    /// A wire and its `session.update`, to send once the connection is open; then feed events to [`Self::setup`].
    pub fn open(provider: Provider, instructions: &str, tools: &[Tool]) -> (Self, Wire) {
        let tools = tools_of(provider, tools);
        let session = match provider {
            Provider::Qwen(_) => json!({
                "modalities": ["text"], "instructions": instructions, "turn_detection": null, "tools": tools,
            }),
            Provider::OpenAi => json!({
                "type": "realtime", "output_modalities": ["text"], "instructions": instructions,
                "tool_choice": "auto", "tools": tools, "audio": {"input": {"turn_detection": null}},
            }),
        };
        let wire = Self {
            provider,
            phase: Phase::Setup,
            pictures: 0,
            reply: None,
            responses: HashSet::new(),
        };
        (
            wire,
            Wire::new("session.update", json!({"session": session})),
        )
    }

    pub fn model(&self) -> &'static str {
        self.provider.model()
    }

    /// One event before the wire is ready: `Ok(true)` once it is.
    pub fn setup(&mut self, event: &Value) -> Result<bool, SetupFault> {
        if self.phase != Phase::Setup {
            return Err(SetupFault::Failed);
        }
        match event["type"].as_str() {
            Some("session.updated") => {
                self.phase = Phase::Ready;
                Ok(true)
            }
            Some("error") => {
                self.phase = Phase::Closed;
                Err(if event["error"]["type"] == "invalid_request_error" {
                    SetupFault::Refused
                } else {
                    SetupFault::Failed
                })
            }
            _ => Ok(false),
        }
    }

    /// Whether the next call starts again from a record: the context or the pictures grew past what is kept.
    pub fn grown(&self, context_tokens: u64) -> bool {
        context_tokens > REOPEN_AT || self.pictures >= PICTURES_AT
    }

    fn idle(&self) -> Result<(), BrainFault> {
        match self.phase {
            Phase::Setup => Err(BrainFault::NotReady),
            Phase::Closed => Err(BrainFault::Closed),
            Phase::Ready if self.reply.is_some() => Err(BrainFault::Busy),
            Phase::Ready => Ok(()),
        }
    }

    fn fail(&mut self, fault: BrainFault) -> BrainFault {
        self.phase = Phase::Closed;
        self.reply = None;
        fault
    }

    /// A user message: the request, a change to it, or a note of this computer's.
    pub fn text(&mut self, text: &str) -> Result<Wire, BrainFault> {
        self.idle()?;
        let content = json!([{"type": "input_text", "text": text}]);
        Ok(Wire::new(
            "conversation.item.create",
            json!({"item": {"type": "message", "role": "user", "content": content}}),
        ))
    }

    /// The result of the call the model made.
    pub fn output(&mut self, call_id: &str, text: &str) -> Result<Wire, BrainFault> {
        self.idle()?;
        let item = json!({"type": "function_call_output", "call_id": call_id, "output": text});
        Ok(Wire::new("conversation.item.create", json!({"item": item})))
    }

    /// A picture of the window an action read, as base64 PNG or JPEG of at most [`PICTURE_B64_MAX`].
    pub fn picture(&mut self, b64: &str) -> Result<Vec<Wire>, BrainFault> {
        self.idle()?;
        if b64.len() > PICTURE_B64_MAX {
            return Err(BrainFault::PictureTooLarge);
        }
        let kind = picture_type(b64)
            .filter(|_| STANDARD.decode(b64).is_ok())
            .ok_or(BrainFault::NotAPicture)?;
        if self.pictures >= PICTURES_AT {
            return Err(BrainFault::Limit);
        }
        self.pictures += 1;
        Ok(match self.provider {
            // The Qwen realtime API takes a picture only alongside audio.
            Provider::Qwen(_) => vec![
                Wire::new(
                    "input_audio_buffer.append",
                    json!({"audio": STANDARD.encode([0u8; SILENCE_BYTES])}),
                ),
                Wire::new("input_image_buffer.append", json!({"image": b64})),
                Wire::new("input_audio_buffer.commit", json!({})),
            ],
            Provider::OpenAi => {
                let content = json!([{"type": "input_image", "image_url": format!("data:{kind};base64,{b64}")}]);
                let item = json!({"type": "message", "role": "user", "content": content});
                vec![Wire::new("conversation.item.create", json!({"item": item}))]
            }
        })
    }

    /// Asks the model for its next reply, while the budget allows one.
    pub fn reply(&mut self, budget: &Budget) -> Result<Wire, BrainFault> {
        self.idle()?;
        if budget.exhausted() {
            return Err(BrainFault::Capped);
        }
        self.reply = Some(Collector::default());
        Ok(Wire::new("response.create", json!({})))
    }

    /// One server event: the reply once it is whole, billed to the budget. Unknown, stale and repeated events
    /// change nothing.
    pub fn receive(
        &mut self,
        event: &Value,
        budget: &mut Budget,
    ) -> Result<Option<Reply>, BrainFault> {
        match self.phase {
            Phase::Setup => return Err(BrainFault::NotReady),
            Phase::Closed => return Err(BrainFault::Closed),
            Phase::Ready => {}
        }
        let kind = event["type"].as_str().unwrap_or_default();
        if kind == "error" {
            return Err(self.fail(BrainFault::Refused));
        }
        let provider = self.provider;
        let Some(reply) = self.reply.as_mut() else {
            return Ok(None);
        };
        match kind {
            "response.created" => {
                if let Some(id) = event["response"]["id"]
                    .as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 256)
                {
                    if self.responses.len() >= 2048 {
                        return Err(self.fail(BrainFault::Limit));
                    }
                    if reply.response.is_none() && self.responses.insert(id.to_owned()) {
                        reply.response = Some(id.to_owned());
                    }
                }
            }
            _ if provider.says(kind) => {
                if !reply.stale(event["response_id"].as_str()) {
                    let delta = event["delta"].as_str().unwrap_or_default();
                    if delta.len() > MAX_TEXT - reply.text.len() {
                        return Err(self.fail(BrainFault::Limit));
                    }
                    reply.text.push_str(delta);
                }
            }
            "response.function_call_arguments.done" => {
                if reply.stale(event["response_id"].as_str()) || reply.calls.len() >= MAX_CALLS {
                    return Ok(None);
                }
                let Some(id) = event["call_id"]
                    .as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 256)
                else {
                    return Ok(None);
                };
                let Some(name) = event["name"]
                    .as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 128)
                else {
                    return Ok(None);
                };
                let Some(args) = event["arguments"]
                    .as_str()
                    .filter(|s| s.len() <= MAX_ARGUMENTS)
                    .and_then(|raw| crate::parse_json(raw.as_bytes()))
                    .and_then(|value| value.as_object().cloned())
                else {
                    return Ok(None);
                };
                if !reply.ids.insert(id.to_owned()) {
                    return Ok(None);
                }
                let (id, name) = (id.to_owned(), name.to_owned());
                reply.calls.push(BrainCall { id, name, args });
            }
            "response.done" => {
                let response = &event["response"];
                if reply.stale(response["id"].as_str()) {
                    return Ok(None);
                }
                let usage = &response["usage"];
                let (usd, input_tokens) = match provider {
                    Provider::Qwen(region)
                        if usage.get("input_tokens").is_some()
                            && usage.get("output_tokens").is_some() =>
                    {
                        let Some(usd) = qwen_price(usage, region) else {
                            return Err(self.fail(BrainFault::InvalidUsage));
                        };
                        (usd, count(&usage["input_tokens"]))
                    }
                    Provider::OpenAi
                        if usage["input_tokens"].is_u64() && usage["output_tokens"].is_u64() =>
                    {
                        (cost_usd(usage), count(&usage["input_tokens"]))
                    }
                    _ => return Err(self.fail(BrainFault::InvalidUsage)),
                };
                let Some(done) = self.reply.take() else {
                    return Ok(None);
                };
                budget.charge(usd);
                // Some providers omit status on response.done. When present,
                // only an explicit completion can release text or calls.
                if response
                    .get("status")
                    .is_some_and(|status| status != "completed")
                {
                    return Err(self.fail(BrainFault::Refused));
                }
                let text = done.text.trim().to_owned();
                return Ok(Some(Reply {
                    text,
                    calls: done.calls,
                    usd,
                    input_tokens,
                }));
            }
            _ => {}
        }
        Ok(None)
    }

    /// No whole reply came within [`REPLY_TIMEOUT`]: nothing of it is used, and the wire is closed.
    pub fn timed_out(&mut self) -> BrainFault {
        self.fail(BrainFault::TimedOut)
    }

    pub fn close(&mut self) {
        self.phase = Phase::Closed;
        self.reply = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::intent_tool;

    const PNG: &str = "iVBORw0KGgoAAAANSUhEUg==";
    const JPEG: &str = "/9j/4AAQSkZJRg==";

    fn parsed(wire: &Wire) -> Value {
        serde_json::from_str(wire.as_str()).unwrap()
    }

    fn ready(provider: Provider) -> BrainWire {
        let (mut wire, _) = BrainWire::open(provider, "PROMPT", &[intent_tool()]);
        assert_eq!(wire.setup(&json!({"type": "session.updated"})), Ok(true));
        wire
    }

    fn qwen() -> BrainWire {
        ready(Provider::Qwen(Region::CnBeijing))
    }

    fn feed(
        wire: &mut BrainWire,
        budget: &mut Budget,
        events: &[Value],
    ) -> Result<Option<Reply>, BrainFault> {
        let mut last = Ok(None);
        for event in events {
            last = wire.receive(event, budget);
            if !matches!(last, Ok(None)) {
                break;
            }
        }
        last
    }

    #[test]
    fn the_session_is_text_only_with_no_server_turns() {
        let (_, wire) = BrainWire::open(
            Provider::Qwen(Region::CnBeijing),
            "PROMPT",
            &[intent_tool()],
        );
        let session = &parsed(&wire)["session"];
        assert_eq!(session["modalities"], json!(["text"]));
        assert!(session["turn_detection"].is_null());
        assert_eq!(session["tools"][0]["function"]["name"], "intent");
        let (_, wire) = BrainWire::open(Provider::OpenAi, "PROMPT", &[intent_tool()]);
        let session = &parsed(&wire)["session"];
        assert_eq!(
            (&session["type"], &session["output_modalities"]),
            (&json!("realtime"), &json!(["text"]))
        );
        assert_eq!(
            (&session["tools"][0]["type"], &session["tools"][0]["name"]),
            (&json!("function"), &json!("intent"))
        );
        assert!(session["audio"]["input"]["turn_detection"].is_null());
    }

    #[test]
    fn setup_tells_refused_settings_apart_and_nothing_goes_before_it() {
        let (mut wire, _) = BrainWire::open(Provider::OpenAi, "", &[]);
        assert_eq!(wire.text("hi").err(), Some(BrainFault::NotReady));
        let refused = json!({"type": "error", "error": {"type": "invalid_request_error", "message": "secret"}});
        assert_eq!(wire.setup(&refused), Err(SetupFault::Refused));
        assert_eq!(wire.text("hi").err(), Some(BrainFault::Closed));
        let (mut wire, _) = BrainWire::open(Provider::OpenAi, "", &[]);
        assert_eq!(
            wire.setup(&json!({"type": "error", "error": {}})),
            Err(SetupFault::Failed)
        );
    }

    #[test]
    fn a_reply_is_its_text_and_calls_priced_once_whole() {
        let mut wire = qwen();
        let mut budget = Budget::new(3.0);
        assert_eq!(
            parsed(&wire.reply(&budget).unwrap())["type"],
            "response.create"
        );
        assert_eq!(
            wire.text("more").err(),
            Some(BrainFault::Busy),
            "one reply at a time"
        );
        let call = |id: &str, args: &str| {
            json!({"type": "response.function_call_arguments.done", "response_id": "r1", "call_id": id,
                   "name": "click", "arguments": args})
        };
        let reply = feed(
            &mut wire,
            &mut budget,
            &[
                json!({"type": "response.created", "response": {"id": "r1"}}),
                json!({"type": "response.text.delta", "response_id": "r1", "delta": " Clicking "}),
                json!({"type": "response.text.delta", "response_id": "r0", "delta": "stale"}),
                json!({"type": "rate_limits.updated"}),
                call("c1", r#"{"app": 1, "element": 4}"#),
                call("c1", r#"{"app": 1, "element": 9}"#),
                call("c2", "not json"),
                json!({"type": "response.function_call_arguments.done", "response_id": "r1", "name": "finish"}),
                json!({"type": "response.done", "response": {"id": "r0"}}),
                json!({"type": "response.done", "response": {"id": "r1", "usage": {"input_tokens": 1000, "output_tokens": 100}}}),
            ],
        );
        let reply = reply.unwrap().unwrap();
        assert_eq!(reply.text, "Clicking");
        let ids: Vec<_> = reply.calls.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["c1"], "drop malformed and unidentified calls");
        assert_eq!(
            reply.calls[0].args,
            json!({"app": 1, "element": 4})
                .as_object()
                .cloned()
                .unwrap()
        );
        let expected = (1000.0 * 0.848 + 100.0 * 1.696) / 1e6;
        assert!((reply.usd - expected).abs() < 1e-12 && (budget.spent() - expected).abs() < 1e-12);
        assert_eq!(reply.input_tokens, 1000);
        assert!(wire.text("next").is_ok(), "free again after the reply");
    }

    #[test]
    fn the_budget_stops_asking_and_a_bad_usage_closes() {
        let mut wire = qwen();
        assert_eq!(
            wire.reply(&Budget::new(0.0)).err(),
            Some(BrainFault::Capped)
        );
        let mut budget = Budget::new(1.0);
        wire.reply(&budget).unwrap();
        let usage = json!({"input_tokens": 10, "output_tokens": 5, "output_tokens_details": {"audio_tokens": 6}});
        wire.receive(
            &json!({"type":"response.created","response":{"id":"r"}}),
            &mut budget,
        )
        .unwrap();
        let done = json!({"type": "response.done", "response": {"id":"r","usage": usage}});
        assert_eq!(
            wire.receive(&done, &mut budget),
            Err(BrainFault::InvalidUsage)
        );
        assert_eq!(budget.spent(), 0.0);
        assert_eq!(wire.reply(&budget).err(), Some(BrainFault::Closed));
    }

    #[test]
    fn stale_or_missing_ids_cannot_return_another_turns_actions() {
        let mut wire = qwen();
        let mut budget = Budget::new(1.0);
        let open = json!({"type":"response.created","response":{"id":"old"}});
        let done = json!({"type":"response.done","response":{"id":"old","usage":{"input_tokens":1,"output_tokens":2}}});
        wire.reply(&budget).unwrap();
        assert!(feed(&mut wire, &mut budget, &[open.clone(), done.clone()])
            .unwrap()
            .is_some());
        let spent = budget.spent();
        wire.reply(&budget).unwrap();
        for event in [
            open,
            done,
            json!({"type":"response.created","response":{"id":"new"}}),
            json!({"type":"response.function_call_arguments.done","name":"click","call_id":"bad","arguments":"{}"}),
            json!({"type":"response.function_call_arguments.done","response_id":"new","name":"click",
                "call_id":"dup","arguments":r#"{"app":1,"app":2}"#}),
            json!({"type":"response.done","response":{"usage":{"input_tokens":1,"output_tokens":2}}}),
        ] {
            assert!(wire.receive(&event, &mut budget).unwrap().is_none());
        }
        assert_eq!(spent, budget.spent());
        let end = json!({"type":"response.done","response":{"id":"new","usage":{"input_tokens":1,"output_tokens":2}}});
        assert!(wire
            .receive(&end, &mut budget)
            .unwrap()
            .unwrap()
            .calls
            .is_empty());
        wire.reply(&budget).unwrap();
        wire.receive(
            &json!({"type":"response.created","response":{"id":"missing"}}),
            &mut budget,
        )
        .unwrap();
        let no_cost = json!({"type":"response.done","response":{"id":"missing"}});
        assert_eq!(
            wire.receive(&no_cost, &mut budget),
            Err(BrainFault::InvalidUsage)
        );
        assert_eq!(wire.reply(&budget), Err(BrainFault::Closed));
    }

    #[test]
    fn a_refusal_or_a_timeout_closes_without_the_provider_text() {
        let mut wire = qwen();
        let mut budget = Budget::new(1.0);
        wire.reply(&budget).unwrap();
        let error = json!({"type": "error", "error": {"message": "private detail"}});
        let fault = wire.receive(&error, &mut budget).unwrap_err();
        assert_eq!(fault, BrainFault::Refused);
        assert!(!format!("{fault:?}").contains("private detail"));
        assert_eq!(
            wire.receive(&json!({"type": "response.done"}), &mut budget),
            Err(BrainFault::Closed)
        );
        let mut wire = qwen();
        wire.reply(&budget).unwrap();
        assert_eq!(wire.timed_out(), BrainFault::TimedOut);
        assert_eq!(wire.text("x").err(), Some(BrainFault::Closed));
    }

    #[test]
    fn a_qwen_picture_rides_on_silence_and_counts_toward_a_reopen() {
        let mut wire = qwen();
        let sent: Vec<Value> = wire.picture(JPEG).unwrap().iter().map(parsed).collect();
        let kinds: Vec<_> = sent.iter().map(|v| v["type"].as_str().unwrap()).collect();
        assert_eq!(
            kinds,
            [
                "input_audio_buffer.append",
                "input_image_buffer.append",
                "input_audio_buffer.commit"
            ]
        );
        assert_eq!(
            STANDARD.decode(sent[0]["audio"].as_str().unwrap()).unwrap(),
            vec![0; SILENCE_BYTES]
        );
        assert_eq!(sent[1]["image"], JPEG);
        assert_eq!(
            wire.picture(&"A".repeat(PICTURE_B64_MAX + 1)).err(),
            Some(BrainFault::PictureTooLarge)
        );
        assert_eq!(
            wire.picture("aGVsbG8=").err(),
            Some(BrainFault::NotAPicture)
        );
        assert_eq!(wire.picture("/9j/!!!").err(), Some(BrainFault::NotAPicture));
        assert!(!wire.grown(REOPEN_AT));
        assert!(wire.grown(REOPEN_AT + 1));
        for _ in 1..PICTURES_AT {
            wire.picture(PNG).unwrap();
        }
        assert!(wire.grown(0));
    }

    #[test]
    fn the_openai_wire_shares_the_reply_with_its_own_event_names() {
        let mut wire = ready(Provider::OpenAi);
        assert_eq!(wire.model(), OPENAI_MODEL);
        let picture = parsed(&wire.picture(PNG).unwrap()[0]);
        assert_eq!(
            picture["item"]["content"][0]["image_url"],
            format!("data:image/png;base64,{PNG}")
        );
        let mut budget = Budget::new(1.0);
        wire.reply(&budget).unwrap();
        let usage = json!({"input_tokens": 1000, "output_tokens": 10});
        let reply = feed(
            &mut wire,
            &mut budget,
            &[
                json!({"type":"response.created","response":{"id":"r"}}),
                json!({"type": "response.text.delta", "response_id":"r","delta": "qwen name"}),
                json!({"type": "response.output_text.delta", "response_id":"r","delta": "Done."}),
                json!({"type": "response.done", "response": {"id":"r","usage": usage}}),
            ],
        );
        let reply = reply.unwrap().unwrap();
        assert_eq!(reply.text, "Done.");
        assert!((reply.usd - (1000.0 * 4.0 + 10.0 * 24.0) / 1e6).abs() < 1e-12);
    }

    #[test]
    fn prices_and_addresses_take_only_what_they_know() {
        assert_eq!(
            Region::parse(" ap-southeast-1 "),
            Some(Region::ApSoutheast1)
        );
        assert_eq!(Region::parse("us-east-1"), None);
        let spoken = json!({"input_tokens": 100, "input_tokens_details": {"audio_tokens": 40}, "output_tokens": 0,
                            "output_tokens_details": {"audio_tokens": 0}});
        let expected = (60.0 * 0.23 + 40.0 * 0.93) / 1e6;
        assert!((qwen_price(&spoken, Region::ApSoutheast1).unwrap() - expected).abs() < 1e-12);
        assert_eq!(
            qwen_price(&json!({"input_tokens": 1}), Region::CnBeijing),
            None
        );
        let url = endpoint(Region::CnBeijing, "ws-1a").unwrap();
        assert_eq!(
            url,
            format!(
                "wss://ws-1a.cn-beijing.maas.aliyuncs.com/api-ws/v1/realtime?model={QWEN_MODEL}"
            )
        );
        let long = "a".repeat(64);
        for bad in ["", "a", "-ab", "ab-", "Ab", "a.b", "a/b", long.as_str()] {
            assert_eq!(endpoint(Region::CnBeijing, bad), None, "{bad}");
        }
    }

    #[test]
    fn calls_and_replies_keep_their_words_out_of_debug_output() {
        let call = BrainCall {
            id: "c1".into(),
            name: "type".into(),
            args: json!({"text": "my password"}).as_object().cloned().unwrap(),
        };
        let reply = Reply {
            text: "my password".into(),
            calls: vec![call],
            usd: 0.0,
            input_tokens: 0,
        };
        assert!(!format!("{reply:?}").contains("password"), "{reply:?}");
    }
}
