//! Manual Settings checks. Only Decisions runs a model, using a single fixed question.
//! Never attach a screenshot or task data, save a draft or try a different model.
use super::{
    bounded_body, client, decisions, endpoint, endpoint_for, read_bounded, usable, valid_model, KeyVault, DECISIONS,
    MAX_RESPONSE,
};
use reqwest::{Request, StatusCode};
use serde::Deserialize;
use std::time::Duration;

const MAX_LIST_BYTES: usize = 2 * 1024 * 1024;
const UNAVAILABLE: &str = "key_unavailable";

fn prepare(
    provider: &str,
    address: &str,
    draft: &str,
    model: &str,
    vault: &dyn KeyVault,
) -> Result<Request, &'static str> {
    let target = if provider == DECISIONS {
        if !valid_model(model) {
            return Err("key_model");
        }
        endpoint(provider, address)
    } else {
        // OpenRouter's public model catalogue doesn't require a credential.
        let route = if provider == "openrouter" { "key" } else { "models" };
        endpoint_for(provider, address, route)
    }
    .map_err(|_| "key_address")?;
    let account = target.account.ok_or("key_address")?;
    let saved;
    let key = if draft.is_empty() {
        saved = vault.get(&account).ok_or("key_missing")?;
        saved.as_str()
    } else {
        // A malformed draft must never silently cause a different, saved key to be tested.
        draft.trim()
    };
    if !usable(key) {
        return Err("key_invalid");
    }
    let http = client().ok_or(UNAVAILABLE)?;
    crate::mcp_native::scrub::remember(key);
    let request = if provider == DECISIONS {
        http.post(target.url).json(&decisions::probe_payload(model))
    } else {
        http.get(target.url)
    };
    request
        .bearer_auth(key)
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|_| UNAVAILABLE)
}

#[derive(Deserialize)]
struct Envelope<T> {
    data: T,
    error: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct Model {
    id: String,
}

#[derive(Deserialize)]
struct KeyInfo {
    usage: f64,
}

fn accepts(provider: &str, bytes: &[u8]) -> bool {
    if provider == "openrouter" {
        return serde_json::from_slice::<Envelope<KeyInfo>>(bytes)
            .is_ok_and(|r| r.error.is_none() && r.data.usage >= 0.0);
    }
    serde_json::from_slice::<Envelope<Vec<Model>>>(bytes)
        .is_ok_and(|r| r.error.is_none() && r.data.iter().all(|model| !model.id.trim().is_empty()))
}

// Read only bounded error metadata. Never surface a message that could echo the credential.
fn failure(status: StatusCode, bytes: &[u8]) -> &'static str {
    let data = serde_json::from_slice::<serde_json::Value>(bytes).unwrap_or_default();
    let error = &data["error"];
    let code = error["code"].as_str().unwrap_or_default();
    match status {
        StatusCode::UNAUTHORIZED => "key_invalid",
        StatusCode::FORBIDDEN => "key_denied",
        StatusCode::PAYMENT_REQUIRED => "key_quota",
        StatusCode::TOO_MANY_REQUESTS if code == "insufficient_quota" || error["type"] == "insufficient_quota" => {
            "key_quota"
        }
        StatusCode::TOO_MANY_REQUESTS => "key_limited",
        StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND | StatusCode::UNPROCESSABLE_ENTITY => {
            if matches!(code, "model_not_found" | "unsupported_model" | "invalid_model") || error["param"] == "model" {
                "key_model"
            } else {
                "key_request"
            }
        }
        _ => UNAVAILABLE,
    }
}

async fn check(provider: &str, model: &str, request: Request) -> Result<(), &'static str> {
    let response = client().ok_or(UNAVAILABLE)?.execute(request).await.map_err(|e| {
        if e.is_timeout() {
            "key_timeout"
        } else {
            UNAVAILABLE
        }
    })?;
    let status = response.status();
    if status != StatusCode::OK {
        let detail = if provider == DECISIONS && status.is_client_error() {
            read_bounded(response, MAX_RESPONSE).await.unwrap_or_default()
        } else {
            Vec::new()
        };
        return Err(failure(status, &detail));
    }
    if provider == DECISIONS {
        let bytes = bounded_body(response, MAX_RESPONSE).await.ok_or("key_response")?;
        return decisions::probe_passed(model, &bytes)
            .then_some(())
            .ok_or("key_response");
    }
    let bytes = bounded_body(response, MAX_LIST_BYTES).await.ok_or(UNAVAILABLE)?;
    accepts(provider, &bytes).then_some(()).ok_or(UNAVAILABLE)
}

/// Return only fixed codes. The service may echo the credential in headers, bodies or errors.
pub async fn test_key(
    provider: &str,
    address: &str,
    draft: &str,
    model: &str,
    vault: &dyn KeyVault,
) -> Result<(), &'static str> {
    let request = prepare(provider, address, draft, model, vault)?;
    check(provider, model, request).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decision::{decisions::MODEL, store_key, tests::Vault};
    use reqwest::header::AUTHORIZATION;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    fn prepared(provider: &str, address: &str, key: &str, vault: &Vault) -> Request {
        prepare(provider, address, key, MODEL, vault).unwrap()
    }

    #[test]
    fn decisions_sends_one_fixed_probe_to_the_selected_model_and_requires_its_answer() {
        use super::super::tests::local_mock_for;
        use serde_json::json;

        let vault = Vault::default();
        for invalid in ["", "bad name", "https://example.test", &"m".repeat(129)] {
            assert_eq!(prepare(DECISIONS, "", "", invalid, &vault).err(), Some("key_model"));
        }
        for (model, returned, choice, expected) in [
            (MODEL, MODEL, "blue", Ok(())),
            ("custom-model", "custom-model-2026-12-10", "blue", Ok(())),
            ("custom-model", MODEL, "blue", Err("key_response")),
            (MODEL, "gpt-6-luna-other", "blue", Err("key_response")),
            (MODEL, MODEL, "red", Err("key_response")),
        ] {
            let answer = json!({"model":returned,"answers":[{"type":"choice","name":"key_test","choice":choice,
                "confidence":0.98,"probabilities":[{"value":"blue","probability":0.99},
                    {"value":"red","probability":0.01}]}]});
            let (body, result) = local_mock_for(
                "decisions",
                model,
                move |address| {
                    let mut request = prepare(DECISIONS, "", &"x".repeat(17), model, &Vault::default()).unwrap();
                    assert_eq!(request.method(), reqwest::Method::POST);
                    assert_eq!(request.url().as_str(), "https://api.openai.com/v1/decisions");
                    assert!(request.headers()[AUTHORIZATION].is_sensitive());
                    request.headers_mut().remove(AUTHORIZATION);
                    *request.url_mut() = format!("{address}/decisions").parse().unwrap();
                    tauri::async_runtime::block_on(check(DECISIONS, model, request))
                },
                &answer.to_string(),
            );
            assert_eq!(result, expected);
            assert_eq!(
                body,
                json!({
                    "model":model,"prompt_cache_options":{"mode":"explicit"},
                    "input":[{"role":"user","content":[{"type":"input_json","data":{"color":"blue"}}]}],
                    "questions":[{"type":"choice","name":"key_test","instructions":"Which color is specified in the input?",
                        "choices":[{"value":"blue"},{"value":"red"}]}]
                })
            );
        }
    }

    #[test]
    fn decisions_rejects_listing_refusal_and_missing_model_and_reports_only_safe_errors() {
        for body in [
            r#"{"data":[{"id":"gpt-6-luna"}]}"#,
            r#"{"model":"gpt-6-luna","answers":[{"name":"key_test","type":"refusal"}]}"#,
            r#"{"answers":[{"name":"key_test","type":"choice","choice":"blue","probabilities":[],"confidence":1}]}"#,
            r#"{"model":"gpt-6-luna","answers":[{"name":"action","type":"choice","choice":"blue","probabilities":[],"confidence":1}]}"#,
        ] {
            assert!(!decisions::probe_passed(MODEL, body.as_bytes()));
        }
        let model_error = br#"{"error":{"code":"model_not_found","message":"service diagnostics"}}"#;
        assert_eq!(failure(StatusCode::NOT_FOUND, model_error), "key_model");
        assert_eq!(
            failure(StatusCode::BAD_REQUEST, br#"{"error":{"param":"model"}}"#),
            "key_model"
        );
        assert_eq!(failure(StatusCode::BAD_REQUEST, b"unexpected"), "key_request");
        assert_eq!(failure(StatusCode::UNAUTHORIZED, model_error), "key_invalid");
        assert_eq!(failure(StatusCode::FORBIDDEN, model_error), "key_denied");
        assert_eq!(
            failure(
                StatusCode::TOO_MANY_REQUESTS,
                br#"{"error":{"code":"insufficient_quota"}}"#
            ),
            "key_quota"
        );
        assert_eq!(failure(StatusCode::TOO_MANY_REQUESTS, b""), "key_limited");
    }

    #[test]
    fn a_draft_never_writes_to_or_falls_back_to_the_vault() {
        let vault = Vault::default();
        let draft = "x".repeat(15);
        for id in ["openai", DECISIONS] {
            let request = prepared(id, "", &draft, &vault);
            if id == DECISIONS {
                assert_eq!(request.method(), reqwest::Method::POST);
                assert_eq!(request.url().as_str(), "https://api.openai.com/v1/decisions");
                assert!(request.body().is_some());
            } else {
                assert_eq!(request.method(), reqwest::Method::GET);
                assert_eq!(request.url().as_str(), "https://api.openai.com/v1/models");
                assert!(request.body().is_none());
            }
            assert!(request.headers()[AUTHORIZATION].is_sensitive());
            assert_eq!(request.timeout(), Some(&Duration::from_secs(8)));
            assert_eq!(prepare(id, "", "", MODEL, &vault).err(), Some("key_missing"));
        }
        store_key("openai", "", &"y".repeat(17), &vault).unwrap();
        let saved = prepared(DECISIONS, "", "", &vault);
        let fresh = prepared(DECISIONS, "", &draft, &vault);
        assert!(saved.headers()[AUTHORIZATION] != fresh.headers()[AUTHORIZATION]);
        let again = prepared("openai", "", "", &vault);
        assert!(saved.headers()[AUTHORIZATION] == again.headers()[AUTHORIZATION]);
        for bad in [" ", "bad value", "line\nbreak", &"x".repeat(1281)] {
            assert_eq!(prepare(DECISIONS, "", bad, MODEL, &vault).err(), Some("key_invalid"));
        }
        assert_eq!(
            prepare("custom", "https://api.openai.com/v1", "", MODEL, &vault).err(),
            Some("key_missing")
        );
    }

    #[test]
    fn only_the_selected_https_destination_can_receive_a_key() {
        let vault = Vault::default();
        let draft = "y".repeat(16);
        for (provider, address) in [
            ("ollama", ""),
            ("lmstudio", ""),
            ("builtin", ""),
            ("other", ""),
            (DECISIONS, "https://example.test"),
            ("openai", "https://example.test"),
            ("custom", "http://127.0.0.1:5000/v1"),
            ("custom", "https://example.test/a/../b"),
            ("custom", "https://example.test/?query"),
        ] {
            assert_eq!(
                prepare(provider, address, &draft, MODEL, &vault).err(),
                Some("key_address")
            );
        }
        let url = |id: &str, base: &str| prepared(id, base, &draft, &vault).url().to_string();
        assert_eq!(url("openrouter", ""), "https://openrouter.ai/api/v1/key");
        assert_eq!(
            url("google", ""),
            "https://generativelanguage.googleapis.com/v1beta/openai/models"
        );
        assert_eq!(
            url("custom", "https://example.test/Team/"),
            "https://example.test/Team/models"
        );
        assert!(url("deepseek", "").ends_with("/models"));
    }

    #[test]
    fn html_and_error_bodies_do_not_count_as_success() {
        for body in [
            "not json",
            "{}",
            r#"{"data":[{}]}"#,
            r#"{"data":[],"error":{"type":"bad"}}"#,
        ] {
            assert!(!accepts("openai", body.as_bytes()));
        }
        assert!(accepts("openrouter", br#"{"data":{"usage":0.2}}"#));
        assert!(!accepts("openrouter", br#"{"data":[]}"#));
        assert!(accepts("openai", br#"{"data":[{"id":"model"}],"object":"list"}"#));
    }

    #[test]
    fn mock_responses_return_only_fixed_codes_without_retries_or_redirects() {
        // Exercise the transport separately from credentials. This loopback request carries no key.
        for (code, expected) in [
            (200, Ok(())),
            (301, Err(UNAVAILABLE)),
            (401, Err("key_invalid")),
            (403, Err("key_denied")),
            (429, Err("key_limited")),
            (500, Err(UNAVAILABLE)),
            (0, Err("key_timeout")), // Request timeout with no response.
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/v1/models", listener.local_addr().unwrap());
            let timeout = if code == 0 {
                Duration::from_millis(300)
            } else {
                Duration::from_secs(2)
            };
            let request = client().unwrap().get(&url).timeout(timeout).build().unwrap();
            let worker = tauri::async_runtime::spawn_blocking(move || {
                tauri::async_runtime::block_on(check("openai", MODEL, request))
            });
            listener.set_nonblocking(true).unwrap();
            let until = std::time::Instant::now() + Duration::from_secs(3);
            let mut stream = loop {
                if let Ok((stream, _)) = listener.accept() {
                    break stream;
                }
                assert!(std::time::Instant::now() < until);
                std::thread::sleep(Duration::from_millis(5));
            };
            stream.set_nonblocking(false).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            for line in BufReader::new(&stream).lines() {
                let header = line.unwrap();
                if header.is_empty() {
                    break;
                }
                assert!(!header.to_lowercase().starts_with("authorization:"));
            }
            if code == 0 {
                assert_eq!(tauri::async_runtime::block_on(worker).unwrap(), expected);
                assert!(listener.accept().is_err());
                continue;
            }
            let body = if code == 200 {
                r#"{"data":[{"id":"sample"}]}"#
            } else {
                "service diagnostics"
            };
            write!(
                stream,
                "HTTP/1.1 {code} Test\r\nContent-Length: {}\r\nLocation: {url}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            drop(stream);
            assert_eq!(tauri::async_runtime::block_on(worker).unwrap(), expected);
            assert!(listener.accept().is_err());
        }
    }
}
