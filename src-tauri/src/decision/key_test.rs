//! Manual credential checks only. No model call, no task data and no write to the vault.
use super::{bounded_body, client, endpoint_for, usable, KeyVault};
use reqwest::{Request, StatusCode};
use serde::Deserialize;
use std::time::Duration;

const MAX_LIST_BYTES: usize = 2 * 1024 * 1024;
const UNAVAILABLE: &str = "key_unavailable";

fn prepare(provider: &str, address: &str, draft: &str, vault: &dyn KeyVault) -> Result<Request, &'static str> {
    // OpenRouter exposes a public model catalogue. Its key endpoint requires authentication.
    let route = if provider == "openrouter" { "key" } else { "models" };
    let target = endpoint_for(provider, address, route).map_err(|_| "key_address")?;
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
    client()
        .ok_or(UNAVAILABLE)?
        .get(target.url)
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

async fn check(provider: &str, request: Request) -> Result<(), &'static str> {
    let response = client()
        .ok_or(UNAVAILABLE)?
        .execute(request)
        .await
        .map_err(|_| UNAVAILABLE)?;
    match response.status() {
        StatusCode::UNAUTHORIZED => return Err("key_invalid"),
        StatusCode::FORBIDDEN => return Err("key_denied"),
        StatusCode::TOO_MANY_REQUESTS => return Err("key_limited"),
        StatusCode::OK => {}
        _ => return Err(UNAVAILABLE),
    }
    let bytes = bounded_body(response, MAX_LIST_BYTES).await.ok_or(UNAVAILABLE)?;
    accepts(provider, &bytes).then_some(()).ok_or(UNAVAILABLE)
}

/// Return only fixed codes. The service may echo the credential in headers, bodies or errors.
pub async fn test_key(provider: &str, address: &str, draft: &str, vault: &dyn KeyVault) -> Result<(), &'static str> {
    check(provider, prepare(provider, address, draft, vault)?).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decision::{store_key, tests::Vault, DECISIONS};
    use reqwest::header::AUTHORIZATION;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    fn prepared(provider: &str, address: &str, key: &str, vault: &Vault) -> Request {
        prepare(provider, address, key, vault).unwrap()
    }

    #[test]
    fn a_draft_never_writes_to_or_falls_back_to_the_vault() {
        let vault = Vault::default();
        let draft = "x".repeat(15);
        for id in ["openai", DECISIONS] {
            let request = prepared(id, "", &draft, &vault);
            assert_eq!(request.method(), reqwest::Method::GET);
            assert_eq!(request.url().as_str(), "https://api.openai.com/v1/models");
            assert!(request.headers()[AUTHORIZATION].is_sensitive());
            assert!(request.body().is_none());
            assert_eq!(request.timeout(), Some(&Duration::from_secs(8)));
            assert_eq!(prepare(id, "", "", &vault).err(), Some("key_missing"));
        }
        store_key("openai", "", &"y".repeat(17), &vault).unwrap();
        let saved = prepared(DECISIONS, "", "", &vault);
        let fresh = prepared(DECISIONS, "", &draft, &vault);
        assert!(saved.headers()[AUTHORIZATION] != fresh.headers()[AUTHORIZATION]);
        let again = prepared("openai", "", "", &vault);
        assert!(saved.headers()[AUTHORIZATION] == again.headers()[AUTHORIZATION]);
        for bad in [" ", "bad value", "line\nbreak", &"x".repeat(1281)] {
            assert_eq!(prepare(DECISIONS, "", bad, &vault).err(), Some("key_invalid"));
        }
        assert_eq!(
            prepare("custom", "https://api.openai.com/v1", "", &vault).err(),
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
            assert_eq!(prepare(provider, address, &draft, &vault).err(), Some("key_address"));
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
            (0, Err(UNAVAILABLE)), // Request timeout with no response.
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/v1/models", listener.local_addr().unwrap());
            let timeout = if code == 0 {
                Duration::from_millis(300)
            } else {
                Duration::from_secs(2)
            };
            let request = client().unwrap().get(&url).timeout(timeout).build().unwrap();
            let worker =
                tauri::async_runtime::spawn_blocking(move || tauri::async_runtime::block_on(check(DECISIONS, request)));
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
