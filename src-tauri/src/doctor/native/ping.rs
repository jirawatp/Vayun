//! One small request to the selected task provider. No redirects, retries,
//! shell credentials, Decision keys or server-supplied text in diagnostics.
use super::{providers, ModelRef, Ping, BAD_ADDRESS, INVALID_MODEL, NO_ADDRESS};
use crate::task_policy::TaskPolicy;
use reqwest::{header::HeaderValue, Client, Url};
use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

const UNAVAILABLE: &str = "Could not reach the model server. Check its address and connection.";
const INVALID_REPLY: &str = "The server did not return a chat answer.";
const BAD_KEY: &str = "The model key was refused. Paste a new one from the tray icon: Setup and keys…";
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_REPLY: usize = 128 * 1024;

pub(super) struct Target<'a> {
    provider: &'a str,
    model: &'a str,
    endpoint: Url,
    key: Option<&'a str>,
}

pub(super) fn target<'a>(
    model: &'a ModelRef,
    address: Option<&str>,
    key: Option<&'a str>,
    restriction: Option<&str>,
) -> Result<Option<Target<'a>>, &'static str> {
    let provider = providers::find(&model.provider).ok_or(INVALID_MODEL)?;
    let base = match provider.address.as_deref() {
        Some(fixed) => fixed,
        None if provider.id == "custom" => {
            let base = address
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or(NO_ADDRESS)?;
            super::task_model_id(&model.model).ok_or(INVALID_MODEL)?;
            // The same rule as for a task: userinfo, fragments, numeric
            // aliases and encoded paths are refused before normalization.
            crate::decision::task_server(base).ok_or(BAD_ADDRESS)?;
            base
        }
        None => return Err(BAD_ADDRESS),
    };
    if provider.key_variable.is_none() && key.is_some() {
        return Err(BAD_KEY);
    }
    if provider.key_variable.is_some() && provider.id != "custom" && key.is_none() {
        return Ok(None);
    }
    if let Some(raw) = restriction {
        // Restrict the selected destination before constructing a client.
        TaskPolicy::parse(raw)?.check_model(base, key.is_some())?;
    }
    if key.is_some_and(|s| !(1..=1280).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_graphic())) {
        return Err(BAD_KEY);
    }
    let route = if provider.id == "anthropic" {
        "v1/messages"
    } else {
        "chat/completions"
    };
    let endpoint = Url::parse(&format!("{}/{route}", base.trim_end_matches('/'))).map_err(|_| BAD_ADDRESS)?;
    // Plain http leaves this computer only for a server of the person's own.
    if provider.address.is_some()
        && endpoint.scheme() != "https"
        && !matches!(endpoint.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
    {
        return Err(BAD_ADDRESS);
    }
    Ok(Some(Target {
        provider: &model.provider,
        model: &model.model,
        endpoint,
        key,
    }))
}

fn payload(provider: &str, model: &str) -> Value {
    let mut body = json!({"model":model, "messages":[{"role":"user","content":"Reply with OK."}]});
    if provider == "openai" {
        body["max_completion_tokens"] = json!(16);
        body["store"] = json!(false);
    } else {
        body["max_tokens"] = json!(16);
    }
    body
}

fn rejected(status: u16) -> &'static str {
    match status {
        401 => BAD_KEY,
        402 => "Your model account is out of credits.",
        403 => "The provider denied access to this model.",
        404 => "The provider doesn't offer that model, or its address is wrong (404). Check both in Settings → Models.",
        429 => "The model is busy right now. Try again in a moment.",
        300..=399 => "The model server requested a redirect. Check its address.",
        _ => "The provider did not accept the model request.",
    }
}

fn answer(provider: &str, bytes: &[u8]) -> Result<(), &'static str> {
    let value = crate::mcp_native::parse_json(bytes).ok_or(INVALID_REPLY)?;
    let valid = if provider == "anthropic" {
        value["type"] == "message" && value["content"].is_array()
    } else {
        value["choices"].as_array().is_some_and(|choices| !choices.is_empty())
    };
    if !valid || !value["error"].is_null() {
        return Err(INVALID_REPLY);
    }
    Ok(())
}

async fn request(target: &Target<'_>) -> Result<(), &'static str> {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    rustls::crypto::CryptoProvider::get_default().ok_or(UNAVAILABLE)?;
    let addresses = [
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 0),
    ];
    let client = crate::proxy::honour(Client::builder())
        .resolve_to_addrs("localhost", &addresses)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(TIMEOUT)
        .build()
        .map_err(|_| UNAVAILABLE)?;
    let mut request = client
        .post(target.endpoint.clone())
        .json(&payload(target.provider, target.model));
    if let Some(key) = target.key {
        let (header, value) = if target.provider == "anthropic" {
            request = request.header("anthropic-version", "2023-06-01");
            ("x-api-key", HeaderValue::from_str(key))
        } else {
            ("authorization", HeaderValue::from_str(&format!("Bearer {key}")))
        };
        let mut value = value.map_err(|_| BAD_KEY)?;
        value.set_sensitive(true);
        request = request.header(header, value);
    }
    let mut response = request.send().await.map_err(|error| {
        let proxy = crate::proxy::trouble(&target.endpoint).filter(|_| error.is_connect());
        proxy.unwrap_or(UNAVAILABLE)
    })?;
    if !response.status().is_success() {
        return Err(rejected(response.status().as_u16()));
    }
    if response.content_length().is_some_and(|n| n > MAX_REPLY as u64) {
        return Err(INVALID_REPLY);
    }
    let mut body = Vec::new();
    while let Some(bytes) = response.chunk().await.map_err(|_| UNAVAILABLE)? {
        if bytes.len() > MAX_REPLY - body.len() {
            return Err(INVALID_REPLY);
        }
        body.extend_from_slice(&bytes);
    }
    answer(target.provider, &body)
}

pub(super) fn send(target: &Target<'_>) -> Ping {
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| UNAVAILABLE)
        .and_then(|rt| rt.block_on(request(target)));
    Ping {
        ok: result.is_ok(),
        reason: result.err().unwrap_or_default().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_payloads_use_their_chat_limits_and_only_the_fixed_prompt() {
        for provider in providers::PROVIDERS.iter() {
            let body = payload(&provider.id, "offline-check");
            assert_eq!(body["messages"], json!([{"role":"user","content":"Reply with OK."}]));
            if provider.id == "openai" {
                assert_eq!(body["max_completion_tokens"], 16);
                assert_eq!(body["store"], false);
                assert!(body.get("max_tokens").is_none());
            } else {
                assert_eq!(body["max_tokens"], 16);
            }
        }
    }

    #[test]
    fn custom_pings_check_the_address_before_normalization() {
        let model = ModelRef::parse("custom/offline").unwrap();
        for base in [
            "http://guest@example.invalid/v1",
            "http://127.1/v1",
            "https://guest@example.invalid/v1",
            "https://example.invalid/../v1",
            "https://example.invalid/v1?override",
        ] {
            assert!(matches!(target(&model, Some(base), None, None), Err(BAD_ADDRESS)));
        }
        let alias = ModelRef::parse("custom/~anthropic/claude-opus-5-5[1m]").unwrap();
        let alias_target = target(&alias, Some("http://localhost:8100/v1"), None, None)
            .unwrap()
            .unwrap();
        assert_eq!(alias_target.model, alias.model);
        let local = target(&model, Some("http://127.0.0.1:8100/v1/"), None, None)
            .unwrap()
            .unwrap();
        assert_eq!(local.endpoint.as_str(), "http://127.0.0.1:8100/v1/chat/completions");
        // A task may use such a server, so the check asks it too. `open_line` says what that exposes.
        let open = target(&model, Some("http://example.invalid:8000/v1"), Some("synthetic"), None)
            .unwrap()
            .unwrap();
        assert_eq!(
            open.endpoint.as_str(),
            "http://example.invalid:8000/v1/chat/completions"
        );
        assert_eq!(open.key, Some("synthetic"));
    }

    #[test]
    fn a_ping_goes_through_the_proxy_unread_and_names_it_when_it_fails() {
        use crate::proxy::{
            tests::{pretend, Fake},
            NOT_THROUGH,
        };
        let model = ModelRef::parse("anthropic/chosen-model").unwrap();
        let target = target(&model, None, Some("synthetic-key"), None).unwrap().unwrap();
        let fake = Fake::start(false);
        let _here = pretend(&[("HTTPS_PROXY", &fake.address())], Default::default());
        let answer = send(&target);
        assert_eq!((answer.ok, answer.reason.as_str()), (false, NOT_THROUGH));
        let seen = fake.finish();
        assert_eq!(seen.len(), 1, "sent once");
        seen[0].holds_only_tls_for(
            "api.anthropic.com",
            &["synthetic-key", "chosen-model", "Reply with OK."],
        );
    }

    #[test]
    fn a_policy_can_only_narrow_a_keyless_loopback_destination() {
        use crate::task_policy::{BLOCKED, INVALID as INVALID_POLICY};

        let policy = |raw: &str, base: &str, keyed: bool| TaskPolicy::parse(raw)?.check_model(base, keyed);
        let base = "http://localhost:1234/v1";
        let policy_text = r#"{"app":"Test","actions":["tree"],"model_origin":"http://localhost:1234"}"#;
        let custom = ModelRef::parse("custom/offline").unwrap();
        assert!(matches!(
            target(&custom, Some(base), None, Some(policy_text)),
            Ok(Some(_))
        ));
        assert!(matches!(
            target(&custom, Some(base), None, Some("")),
            Err(INVALID_POLICY)
        ));
        assert!(matches!(
            target(&custom, Some("http://localhost:4321/v1"), None, Some(policy_text)),
            Err(BLOCKED)
        ));
        assert_eq!(policy(policy_text, base, false), Ok(()));
        assert_eq!(policy(policy_text, base, true), Err(BLOCKED));
        assert_eq!(policy(policy_text, "http://localhost:4321/v1", false), Err(BLOCKED));
        for value in [
            r#"{"app":"Test","app":"Test","actions":["tree"],"model_origin":"http://localhost:1234"}"#,
            r#"{"app":"Test","actions":["input"],"model_origin":"http://localhost:1234"}"#,
            r#"{"app":"Test","actions":["image"],"model_origin":"http://localhost:1234/extra"}"#,
        ] {
            assert_eq!(policy(value, base, false), Err(INVALID_POLICY));
        }
    }

    #[test]
    fn a_ping_never_prints_the_reply_or_rejects_a_valid_anthropic_shape() {
        assert_eq!(answer("anthropic", br#"{"type":"message","content":[]}"#), Ok(()));
        assert_eq!(answer("ollama", br#"{"choices":[{}]}"#), Ok(()));
        for bytes in [
            br#"{"choices":[]}"#.as_slice(),
            br#"{"error":"untrusted"}"#,
            b"untrusted",
        ] {
            assert_eq!(answer("openai", bytes), Err(INVALID_REPLY));
        }
        assert_eq!(rejected(401), BAD_KEY);
        assert!(rejected(429).contains("busy"));
    }
}
