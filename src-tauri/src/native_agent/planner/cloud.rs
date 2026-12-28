//! The bar and the experimental MCP Handoff share a text-only transport.
//! Each origin is admitted separately. Neither can override the built-in
//! address or supply credentials through a task, command or model output.
use super::{decode, interrupted, parse_json, proposal, receive, Turn, INVALID, STOPPED, UNAVAILABLE};
use crate::{backend::Invocation, keys, login_env, providers};
use reqwest::{header::HeaderValue, Client, Url};
use serde_json::{json, Value};
use std::sync::atomic::AtomicBool;

// Only fixed messages can cross the task boundary. Provider errors and
// reqwest diagnostics can contain request details, including credentials.
fn rejection(status: u16) -> &'static str {
    match status {
        400 | 422 => "The cloud provider rejected the request format for this model.",
        401 => "The cloud provider rejected the task key.",
        403 => "The cloud provider denied access (HTTP 403).",
        404 => "The cloud model or endpoint was not found (HTTP 404).",
        408 | 504 => "The cloud request timed out.",
        429 => "The cloud provider reported a rate or quota limit.",
        500..=599 => "The cloud provider reported a server error.",
        _ => UNAVAILABLE,
    }
}

pub(super) struct Route {
    pub(super) provider: &'static str,
    url: Url,
}

/// Require exactly the fields supplied by ModelRef and the Core. In particular
/// a restricted, scripted, local, or address-overridden invocation cannot opt in.
pub(super) fn route(launch: &Invocation) -> Option<(Route, &str)> {
    let [(provider_var, id), (model_var, model)] = launch.env.as_slice() else {
        return None;
    };
    let bar = cfg!(all(windows, feature = "native-runtime"))
        && launch.args.get(1).is_some_and(|arg| arg == "--cloud-bar")
        && crate::native_agent::reply::language(launch).is_some();
    if !launch.program.as_os_str().is_empty()
        || !(bar
            || launch.args == ["--native-agent", "--cloud-handoff"]
            || launch.args == ["--native-agent", "--no-pause-on-input", "--cloud-handoff"])
        || provider_var != "VAYUN_PROVIDER"
        || model_var != "VAYUN_MODEL"
        || !crate::decision::valid_model(model)
        || model.get(..3).is_some_and(|prefix| prefix.eq_ignore_ascii_case("sk-"))
    {
        return None;
    }
    let provider = providers::find(id)?;
    let suffix = match provider.id.as_str() {
        "openai" | "openrouter" | "deepseek" | "google" => "chat/completions",
        "anthropic" => "v1/messages",
        _ => return None,
    };
    let base = provider.address.as_deref()?.strip_prefix("https://")?;
    let url = Url::parse(&format!("https://{}/{suffix}", base.trim_end_matches('/'))).ok()?;
    Some((
        Route {
            provider: &provider.id,
            url,
        },
        model,
    ))
}

pub(super) fn credential(provider: &str) -> Option<String> {
    let variable = keys::key_variable(provider)?;
    keys::find_key(variable, &login_env::lookup, &keys::SystemVault)
        .filter(|s| (1..=1280).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic()))
}

impl Route {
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

    pub(super) async fn ask(&self, client: &Client, body: Value, cancelled: &AtomicBool) -> Result<Turn, &'static str> {
        // Resolve on the approved turn. Never put the credential in the
        // invocation, client defaults, conversation, error or task events.
        if interrupted(cancelled) {
            return Err(STOPPED);
        }
        let key = credential(self.provider).ok_or("The selected cloud model needs an API key.")?;
        if interrupted(cancelled) {
            return Err(STOPPED);
        }
        let json = serde_json::to_string(&body).map_err(|_| INVALID)?;
        if json.contains(&key) {
            return Err(INVALID);
        }
        let mut request = client
            .post(self.url.clone())
            .header("content-type", "application/json")
            .body(json);
        let (header, value) = if self.provider == "anthropic" {
            request = request.header("anthropic-version", "2023-06-01");
            ("x-api-key", HeaderValue::from_str(&key))
        } else {
            ("authorization", HeaderValue::from_str(&format!("Bearer {key}")))
        };
        let mut value = value.map_err(|_| UNAVAILABLE)?;
        value.set_sensitive(true);
        let response = request.header(header, value).send().await.map_err(|error| {
            if error.is_timeout() {
                "The cloud request timed out."
            } else if error.is_connect() {
                "Could not connect securely to the cloud provider."
            } else {
                UNAVAILABLE
            }
        })?;
        if !response.status().is_success() {
            return Err(rejection(response.status().as_u16()));
        }
        let bytes = receive(response).await?;
        self.answer(&bytes, &key)
    }

    fn answer(&self, bytes: &[u8], protected: &str) -> Result<Turn, &'static str> {
        let turn = if self.provider == "anthropic" {
            anthropic(bytes)
        } else {
            decode(bytes)
        }
        .ok_or(INVALID)?;
        protected_turn(turn, protected)
    }
}

// All cloud transports must check the decoded fields, including escapes.
pub(super) fn protected_turn(turn: Turn, protected: &str) -> Result<Turn, &'static str> {
    // Check after decoding both JSON layers, including escaped characters.
    // The action schema allows only scalar fields.
    let echo = match &turn {
        #[cfg(all(windows, feature = "native-runtime"))]
        Turn::Locate(_) | Turn::LocateForPlan(_) => return Err(INVALID),
        Turn::GuidePlan(_) | Turn::DryPlan(_) | Turn::Batch(_) | Turn::Waiting => return Err(INVALID),
        Turn::Done(text) => text.contains(protected),
        Turn::Action(data) => data
            .as_object()
            .ok_or(INVALID)?
            .values()
            .filter_map(Value::as_str)
            .any(|text| text.contains(protected)),
    };
    if echo {
        return Err(INVALID);
    }
    Ok(turn)
}

fn anthropic(bytes: &[u8]) -> Option<Turn> {
    let response = parse_json(bytes)?;
    let [block] = response["content"].as_array()?.as_slice() else {
        return None;
    };
    if response["type"] != "message"
        || response["role"] != "assistant"
        || response["stop_reason"] != "end_turn"
        || !super::text_only(&response)
        || !super::text_only(block)
        || block["type"] != "text"
    {
        return None;
    }
    proposal(block["text"].as_str()?)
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
