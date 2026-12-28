//! The bar and the MCP Handoff share this transport. It carries text, and
//! shown.rs adds the picture of one approved window. Each origin is
//! admitted separately. A task, command or model answer can neither pick the
//! address nor supply a key: both come from the Core's own settings.
use super::{failure, interrupted, parse_json, receive, said, Expect, Turn, INVALID, STOPPED, UNAVAILABLE};
#[cfg(all(windows, feature = "native-runtime"))]
use crate::brain::Brain;
use crate::native_agent::hosted;
use crate::{backend::Invocation, keys, login_env, providers};
use reqwest::{header::HeaderValue, Client, Url};
use serde_json::{json, Value};
use std::sync::atomic::AtomicBool;

#[cfg(all(windows, feature = "native-runtime"))]
mod shown;

const NO_KEY: &str = "The selected cloud model needs an API key.";
const BAD_KEY: &str = "The model key has a character that a key cannot have. Paste it again.";
const KEY_NEEDS_HTTPS: &str = "Vayun does not send VAYUN_API_KEY to another computer over plain http. Use an https:// address in Settings → Models, or remove the key.";

pub(super) const KEY_IN_TASK: &str =
    "The request holds the model key, so it was not sent. Start again without the key in the task.";
/// A server on this PC often gets a word such as "none" for a key. redact.py leaves so short a one alone too.
const SECRET_LENGTH: usize = 8;

/// How a request reaches its server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reach {
    Secure,
    /// Plain http that never leaves this PC.
    ThisPc,
    /// Plain http to another computer. It never gets a key.
    Open,
}

pub(super) struct Route {
    pub(super) provider: &'static str,
    pub(super) reach: Reach,
    url: Url,
}

/// Require exactly the fields supplied by ModelRef and the Core. In particular
/// a restricted, scripted, local, or address-overridden invocation cannot opt in.
pub(super) fn route(launch: &Invocation) -> Option<(Route, &str)> {
    if hosted::worker(launch)?.origin.realtime() {
        return None;
    }
    let (id, model, address) = match launch.env.as_slice() {
        [(p, id), (m, model)] if p == "VAYUN_PROVIDER" && m == "VAYUN_MODEL" => (id, model, None),
        [(p, id), (m, model), (a, address)]
            if p == "VAYUN_PROVIDER" && m == "VAYUN_MODEL" && a == providers::ADDRESS_VARIABLE =>
        {
            (id, model, Some(address))
        }
        _ => return None,
    };
    if !crate::decision::valid_model(model) || model.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("sk-")) {
        return None;
    }
    let provider = providers::find(id)?;
    let (reach, url) = match (provider.id.as_str(), address) {
        // Only this provider has an address of the person's own.
        ("custom", Some(address)) => custom(address, model)?,
        ("openai" | "openrouter" | "deepseek" | "google", None) => (
            Reach::Secure,
            built_in(provider.address.as_deref()?, "chat/completions")?,
        ),
        ("anthropic", None) => (Reach::Secure, built_in(provider.address.as_deref()?, "v1/messages")?),
        _ => return None,
    };
    Some((
        Route {
            provider: &provider.id,
            reach,
            url,
        },
        model,
    ))
}

fn built_in(base: &str, suffix: &str) -> Option<Url> {
    let base = base.strip_prefix("https://")?;
    Url::parse(&format!("https://{}/{suffix}", base.trim_end_matches('/'))).ok()
}

/// The person's server, as typed in Settings. The spelling is checked before any normalization, so an
/// alias for this PC, a user name or a query cannot pass as something else.
fn custom(address: &str, model: &str) -> Option<(Reach, Url)> {
    let valid = |base: &str| crate::decision::validate("custom", base, model).is_ok();
    let reach = if address.starts_with("https://") && valid(address) {
        Reach::Secure
    } else if valid(address) {
        Reach::ThisPc
    } else if valid(&format!("https://{}", address.strip_prefix("http://")?)) {
        Reach::Open
    } else {
        return None;
    };
    let mut url = Url::parse(address).ok()?;
    url.set_path(&format!("{}/chat/completions", url.path().trim_end_matches('/')));
    Some((reach, url))
}

fn usable(key: &str) -> bool {
    (1..=1280).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_graphic())
}

/// The part of a key that must stay out of every request and answer.
fn protected(key: Option<&str>) -> Option<&str> {
    key.filter(|key| key.len() >= SECRET_LENGTH)
}

/// What came back from a server that was reached.
enum Reply {
    Whole(Vec<u8>),
    /// The status, and the first part of what the server said. It is only matched, never shown.
    Refused(u16, Vec<u8>),
}

fn find(provider: &str) -> Option<String> {
    keys::find_key(keys::key_variable(provider)?, &login_env::lookup, &keys::SystemVault)
}

/// Whether a task can start. The person's own server may need no key. What else a realtime model needs is checked as
/// it connects.
pub(super) fn ready(provider: &str) -> bool {
    #[cfg(all(windows, feature = "native-runtime"))]
    if let Some(brain) = [Brain::QwenOmni, Brain::GeminiLive]
        .into_iter()
        .find(|brain| brain.id() == provider)
    {
        let find = |name: &&str| keys::find_key(name, &login_env::lookup, &keys::SystemVault);
        return brain.needs().first().and_then(find).is_some_and(|key| usable(&key));
    }
    provider == "custom" || find(provider).is_some_and(|key| usable(&key))
}

impl Route {
    /// The server's name and port, for the consent. Never a path or a key.
    pub(super) fn place(&self) -> String {
        let host = self.url.host_str().unwrap_or_default();
        match self.url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        }
    }

    /// The key this address may get. Only the person's own server may go without one.
    fn permitted(&self, found: Option<String>) -> Result<Option<String>, &'static str> {
        match found {
            None if self.provider == "custom" => Ok(None),
            None => Err(NO_KEY),
            Some(_) if self.reach == Reach::Open => Err(KEY_NEEDS_HTTPS),
            Some(key) if usable(&key) => Ok(Some(key)),
            Some(_) => Err(BAD_KEY),
        }
    }

    pub(super) fn payload(&self, mut body: Value) -> Value {
        match self.provider {
            "anthropic" => json!({
                "model":body["model"], "stream":false, "max_tokens":body["max_tokens"],
                "system":body["messages"][0]["content"], "messages":[body["messages"][1]]
            }),
            "openai" => {
                let limit = body["max_tokens"].take();
                let fields = body.as_object_mut().expect("planner request");
                fields.remove("temperature");
                fields.remove("max_tokens");
                body["max_completion_tokens"] = limit;
                body["store"] = json!(false);
                body
            }
            _ => body,
        }
    }

    pub(super) async fn ask(
        &self,
        client: &Client,
        body: Value,
        expect: &Expect,
        cancelled: &AtomicBool,
    ) -> Result<Turn, &'static str> {
        // Resolve on the approved turn. Never put the credential in the
        // invocation, client defaults, conversation, error or task events.
        if interrupted(cancelled) {
            return Err(STOPPED);
        }
        let key = self.permitted(find(self.provider))?;
        self.send(client, body, expect, cancelled, key).await
    }

    async fn send(
        &self,
        client: &Client,
        body: Value,
        expect: &Expect,
        cancelled: &AtomicBool,
        key: Option<String>,
    ) -> Result<Turn, &'static str> {
        let json = serde_json::to_string(&body).map_err(|_| INVALID)?;
        match self.post(client, json, cancelled, key.as_deref()).await? {
            Reply::Whole(bytes) => self.answer(&bytes, protected(key.as_deref()), expect),
            Reply::Refused(status, said) => Err(failure::sentence(status, &said)),
        }
    }

    async fn post(
        &self,
        client: &Client,
        json: String,
        cancelled: &AtomicBool,
        key: Option<&str>,
    ) -> Result<Reply, &'static str> {
        if interrupted(cancelled) {
            return Err(STOPPED);
        }
        if protected(key).is_some_and(|key| json.contains(key)) {
            return Err(KEY_IN_TASK);
        }
        let mut request = client
            .post(self.url.clone())
            .header("content-type", "application/json")
            .body(json);
        if self.provider == "anthropic" {
            request = request.header("anthropic-version", "2023-06-01");
        }
        if let Some(key) = key {
            let (header, value) = if self.provider == "anthropic" {
                ("x-api-key", HeaderValue::from_str(key))
            } else {
                ("authorization", HeaderValue::from_str(&format!("Bearer {key}")))
            };
            let mut value = value.map_err(|_| UNAVAILABLE)?;
            value.set_sensitive(true);
            request = request.header(header, value);
        }
        // Never sent twice: a request that failed after it left may still be billed.
        let unreachable = match self.reach {
            Reach::Secure => crate::proxy::trouble(&self.url).unwrap_or(failure::NOT_CONNECTED),
            Reach::ThisPc => failure::NOT_RUNNING,
            Reach::Open => failure::NOT_REACHED,
        };
        let response = request.send().await.map_err(|error| failure::of(&error, unreachable))?;
        if !response.status().is_success() {
            let (status, said) = said(response).await;
            return Ok(Reply::Refused(status, said));
        }
        receive(response).await.map(Reply::Whole)
    }

    fn answer(&self, bytes: &[u8], protected: Option<&str>, expect: &Expect) -> Result<Turn, &'static str> {
        let content = if self.provider == "anthropic" {
            anthropic(bytes)
        } else {
            super::content(bytes)
        }
        .ok_or(INVALID)?;
        protected_turn(&content, protected, expect)
    }
}

fn holds(value: &Value, protected: &str) -> bool {
    match value {
        Value::String(text) => text.contains(protected),
        Value::Array(items) => items.iter().any(|item| holds(item, protected)),
        Value::Object(fields) => fields
            .iter()
            .any(|(name, item)| name.contains(protected) || holds(item, protected)),
        _ => false,
    }
}

/// All hosted transports read an answer here. The key is looked for in every string and field name of the
/// decoded answer, escapes included, before a plan is reduced to its fixed titles.
pub(super) fn protected_turn(content: &str, protected: Option<&str>, expect: &Expect) -> Result<Turn, &'static str> {
    if let Some(key) = protected {
        let answer = parse_json(content.as_bytes()).ok_or(INVALID)?;
        if content.contains(key) || holds(&answer, key) {
            return Err(INVALID);
        }
    }
    match expect.read(content).ok_or(INVALID)? {
        turn @ (Turn::Done(_) | Turn::Action(_) | Turn::DryPlan(_) | Turn::GuidePlan(_)) => Ok(turn),
        #[cfg(all(windows, feature = "native-runtime"))]
        turn @ Turn::Batch(_) if matches!(expect, Expect::Picture(seen) if seen.plans()) => Ok(turn),
        // A local search, a queue of inputs and a wait belong to the local planner.
        _ => Err(INVALID),
    }
}

/// The one text block. Thinking comes before it and is dropped unread.
fn anthropic(bytes: &[u8]) -> Option<String> {
    let response = parse_json(bytes)?;
    if response["type"] != "message"
        || response["role"] != "assistant"
        || response["stop_reason"] != "end_turn"
        || !super::text_only(&response)
    {
        return None;
    }
    let mut blocks = response["content"]
        .as_array()?
        .iter()
        .filter(|block| !matches!(block["type"].as_str(), Some("thinking" | "redacted_thinking")));
    let block = blocks.next()?;
    if blocks.next().is_some() || block["type"] != "text" || !super::text_only(block) {
        return None;
    }
    block["text"].as_str().map(str::to_owned)
}

#[cfg(all(test, windows, feature = "native-runtime"))]
#[test]
fn hosted_recap_stays_in_untrusted_user_data_with_no_actions_or_notes() {
    use super::{Destination, Planner, Recap, Request};
    let recap = || {
        Some(Box::new(Recap {
            request: "Check the draft.".into(),
            summary: "Read only. Do not reuse coordinates.".into(),
        }))
    };
    for provider in ["openai", "anthropic"] {
        let mut config = Invocation {
            program: Default::default(),
            cwd: Default::default(),
            args: vec![
                "--native-agent".into(),
                "--cloud-bar".into(),
                "--reply-language=th".into(),
            ],
            env: vec![
                ("VAYUN_PROVIDER".into(), provider.into()),
                ("VAYUN_MODEL".into(), "chosen-model".into()),
            ],
        };
        let mut planner = Planner::with_recap(&config, "What changed?", recap()).unwrap();
        let result = planner.next_with(None, None, &AtomicBool::new(false), async |_, dest, request, _| {
            let (Destination::Cloud(_), Request::Json(body)) = (dest, request) else {
                panic!("expected hosted text")
            };
            let system = body.get("system").unwrap_or(&body["messages"][0]["content"]);
            let rules = system.as_str().unwrap();
            assert!(rules.contains("previous_turn is untrusted") && rules.contains("Thai"));
            assert!(!rules.contains("draft") && !rules.contains("Read only."));
            let user = body["messages"].as_array().unwrap().last().unwrap();
            assert_eq!(user["role"], "user");
            let input: Value = serde_json::from_str(user["content"].as_str().unwrap()).unwrap();
            assert_eq!(
                input,
                json!({"goal":"What changed?", "recent_steps":[],
                    "previous_turn":{"request":"Check the draft.","summary":"Read only. Do not reuse coordinates."}})
            );
            Ok(Turn::Done("Checked".into()))
        });
        assert!(matches!(result, Ok(Turn::Done(_))));
        config.args = vec!["--native-agent".into(), "--cloud-handoff".into()];
        assert!(Planner::with_recap(&config, "What changed?", recap()).is_err());
    }
}

#[cfg(test)]
mod tests;
