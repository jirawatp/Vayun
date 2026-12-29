use super::*;
use std::sync::Mutex;

pub(super) fn local_mock<T: Send + 'static>(
    call: impl FnOnce(String) -> T + Send + 'static,
    response: &str,
) -> (Value, T) {
    local_mock_for("chat/completions", "fixture", call, response)
}

pub(super) fn local_mock_for<T: Send + 'static>(
    path: &str,
    model: &str,
    call: impl FnOnce(String) -> T + Send + 'static,
    response: &str,
) -> (Value, T) {
    local_mock_then(path, model, call, || {}, response)
}

/// `arrived` runs when the whole request is there and nothing has been answered yet.
pub(super) fn local_mock_then<T: Send + 'static>(
    path: &str,
    model: &str,
    call: impl FnOnce(String) -> T + Send + 'static,
    arrived: impl FnOnce(),
    response: &str,
) -> (Value, T) {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    // Reproduce the app's blocking keyring worker + asynchronous transport on a private fixture.
    // A listener on an ephemeral loopback port stands in for the entire model service.
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = format!("http://{}/v1", listener.local_addr().unwrap());
    let worker = tauri::async_runtime::spawn_blocking(move || call(address));
    listener.set_nonblocking(true).unwrap();
    let until = Instant::now() + Duration::from_secs(4);
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(5));
            }
            _ => panic!("no request received by the fixture"),
        }
    };
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut reader = BufReader::new(&stream);
    let mut header = String::new();
    reader.read_line(&mut header).unwrap();
    assert!(header.starts_with(&format!("POST /v1/{path} ")));
    let mut length = 0;
    loop {
        header.clear();
        assert_ne!(reader.read_line(&mut header).unwrap(), 0);
        if header == "\r\n" {
            break;
        }
        let lower = header.to_ascii_lowercase();
        assert!(!lower.starts_with("authorization:"));
        if let Some(bytes) = lower.strip_prefix("content-length:") {
            length = bytes.trim().parse::<usize>().unwrap();
        }
    }
    assert!((1..4096).contains(&length));
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let received: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(received["model"], model);
    arrived();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
        response.len()
    )
    .unwrap();
    (received, tauri::async_runtime::block_on(worker).unwrap())
}

#[test]
fn a_local_mock_gets_one_status_request_off_the_control_thread() {
    let (received, result) = local_mock(
        |address| {
            tauri::async_runtime::block_on(check(
                "custom",
                &address,
                "fixture",
                &["กำลังส่ง".into()],
                &Vault::default(),
                || true,
            ))
        },
        r#"{"choices":[{"message":{"content":"loading"}}]}"#,
    );
    assert_eq!(received["messages"][1]["content"], r#"["กำลังส่ง"]"#);
    assert_eq!(result, "loading");
}

#[derive(Default)]
pub(super) struct Vault(Mutex<Option<String>>);

// This vault remembers the account name only. There is no real or example API key.
impl KeyVault for Vault {
    fn get(&self, name: &str) -> Option<String> {
        assert!(name.starts_with("VAYUN_DM_"));
        self.0
            .lock()
            .unwrap()
            .as_deref()
            .filter(|saved| saved.eq_ignore_ascii_case(name))
            .map(|_| mock())
    }
    fn set(&self, name: &str, _value: &str) -> Result<(), String> {
        assert!(name.starts_with("VAYUN_DM_"));
        *self.0.lock().unwrap() = Some(name.to_string());
        Ok(())
    }
}

fn mock() -> String {
    "x".repeat(12)
}

#[test]
fn only_the_decisions_preset_uses_the_typed_endpoint_and_keeps_the_openai_key() {
    let vault = Vault::default();
    let labels = vec!["Loading".to_string()];
    assert!(validate(DECISIONS, "", decisions::MODEL).is_ok());
    assert!(validate(DECISIONS, "https://example.test/v1", decisions::MODEL).is_err());
    assert!(validate(DECISIONS, "", "invalid model").is_err());
    assert!(validate(DECISIONS, "", "other-model").is_ok());
    assert!(prepare(DECISIONS, "", decisions::MODEL, &labels, &vault, || true).is_none());
    store_key("openai", "", &mock(), &vault).unwrap();
    assert!(key_status(DECISIONS, "", &vault).unwrap());
    let custom = prepare(DECISIONS, "", "other-model", &labels, &vault, || true).unwrap();
    let custom_body: Value = serde_json::from_slice(custom.body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(custom_body["model"], "other-model");
    assert_eq!(custom.url().as_str(), "https://api.openai.com/v1/decisions");
    assert!(prepare(DECISIONS, "", decisions::MODEL, &[], &vault, || true).is_none());
    assert!(prepare(DECISIONS, "", decisions::MODEL, &labels, &vault, || false).is_none());
    let request = prepare(DECISIONS, "", decisions::MODEL, &labels, &vault, || true).unwrap();
    assert_eq!(request.url().as_str(), "https://api.openai.com/v1/decisions");
    assert_eq!(request.method(), reqwest::Method::POST);
    assert!(request.headers()[reqwest::header::AUTHORIZATION].is_sensitive());
    let body: Value = serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(body["questions"][0]["name"], "status");
    assert_eq!(body["input"][0]["content"][0]["data"]["labels"], json!(labels));
    for chat_field in ["store", "messages", "max_completion_tokens", "stream"] {
        assert!(body.get(chat_field).is_none());
    }
    // Selecting a model ID alone never moves a saved Chat Completions configuration.
    let chat = prepare("openai", "", decisions::MODEL, &labels, &vault, || true).unwrap();
    assert_eq!(chat.url().as_str(), "https://api.openai.com/v1/chat/completions");
}

#[test]
fn only_the_selected_provider_may_supply_an_address() {
    assert!(validate("builtin", "", "").is_ok());
    for provider in ["ollama", "lmstudio", "openai", "google", "deepseek", "openrouter"] {
        assert!(validate(provider, "", "org/my.model:1_q4").is_ok());
        assert!(validate(provider, "https://example.test", "example").is_err());
        assert!(validate(provider, "", "").is_err());
    }
    for invalid in ["builtin", "unknown", "custom", "anthropic", ""] {
        assert!(validate(invalid, "", "example").is_err());
    }
    for model in [
        " extra",
        "invalid\n",
        "model id",
        "/id",
        "http://example.test",
        &"a".repeat(129),
    ] {
        assert!(validate("ollama", "", model).is_err());
    }
}

#[test]
fn reject_ambiguous_or_unsafe_urls() {
    for raw in [
        "http://127.0.0.2",
        "http://127.1",
        "http://[::ffff:127.0.0.1]/",
        "http://2130706433",
        "http://0x7f000001",
        "http://localhost.",
        "http://localhost.other.test",
        "http://localhost@other.test",
        "http://localhost:0",
        "https://@other.test",
        "https://user@other.test",
        "https://user:pw@other.test",
        "https://example.test:65536",
        "https://example.test:/",
        "https://example.test/abc?x",
        "https://example.test/#",
        "https://example.test/../v1",
        "https://example.test/%2e%2e",
        "https://example.test/\t",
        "https:///v1",
        "https://example.test\\else",
        "file:///v1",
        "https://example.test/with spaces",
        &format!("https://{}/v1", "z".repeat(246)),
    ] {
        assert!(validate("custom", raw, "example").is_err(), "{raw}");
    }
}

#[test]
fn only_a_task_server_may_be_plain_http_on_another_computer() {
    for (raw, reach) in [
        ("https://models.example.test/v1", Reach::Secure),
        ("https://localhost:8443/v1", Reach::Secure),
        ("http://localhost:8000/v1", Reach::ThisPc),
        ("http://127.0.0.1:8000/v1", Reach::ThisPc),
        ("http://[::1]:8000/v1", Reach::ThisPc),
    ] {
        assert_eq!(task_server(raw), Some(reach), "{raw}");
        assert!(validate("custom", raw, "example").is_ok(), "{raw}");
    }
    for raw in [
        "http://models.example.test:8000/v1",
        "http://192.168.1.20:8000/v1",
        "http://studio.local/v1",
        "http://localhost.other.test/v1",
        "http://127.0.0.2/v1",
    ] {
        assert_eq!(task_server(raw), Some(Reach::Open), "{raw}");
        assert!(validate("custom", raw, "example").is_err(), "a Decision Model: {raw}");
    }
    // The spelling is held to the same rules on every road.
    for raw in [
        "http://127.1/v1",
        "http://2130706433/v1",
        "http://localhost./v1",
        "http://user@models.example.test/v1",
        "http://user:pw@models.example.test/v1",
        "http://models.example.test/v1?key=a",
        "http://models.example.test/v1#a",
        "http://models.example.test/%2e%2e/v1",
        "http://models.example.test:0/v1",
        "HTTP://models.example.test/v1",
        "ftp://models.example.test/v1",
        "models.example.test/v1",
        "",
    ] {
        assert_eq!(task_server(raw), None, "{raw}");
    }
}

#[test]
fn only_literal_plain_loopback_is_keyless() {
    let vault = Vault::default();
    for raw in [
        "http://localhost:1234/v1",
        "http://127.0.0.1:9000",
        "http://[::1]:8080/api/",
    ] {
        assert!(key_status("custom", raw, &vault).unwrap());
        assert!(store_key("custom", raw, &mock(), &vault).is_err());
        assert!(endpoint("custom", raw).unwrap().account.is_none());
    }
    assert!(!key_status("custom", "https://localhost/v1", &vault).unwrap());
    for local in ["builtin", "ollama", "lmstudio"] {
        assert!(key_status(local, "", &vault).unwrap());
        assert!(store_key(local, "", &mock(), &vault).is_err());
    }
    assert!(vault.0.lock().unwrap().is_none());
}

#[test]
fn credentials_are_bound_to_the_provider_and_complete_endpoint() {
    let vault = Vault::default();
    for bad in [" ", "a\nb", "x\ty", &"x".repeat(1281)] {
        assert!(store_key("openai", "", bad, &vault).is_err());
    }
    for provider in ["openai", "google", "deepseek", "openrouter"] {
        store_key(provider, "", &mock(), &vault).unwrap();
        assert!(key_status(provider, "", &vault).unwrap());
        let same_address = providers::find(provider).unwrap().address.as_deref().unwrap();
        assert!(!key_status("custom", same_address, &vault).unwrap());
    }
    store_key("custom", "https://Example.test/Team", &mock(), &vault).unwrap();
    assert!(key_status("custom", "https://example.test/Team/", &vault).unwrap());
    for other in [
        "https://example.test/team",
        "https://example.test:444/Team",
        "https://other.test/Team",
    ] {
        assert!(!key_status("custom", other, &vault).unwrap());
    }
    let longest = format!("https://a/{}", "a".repeat(246));
    assert_eq!(endpoint("custom", &longest).unwrap().account.unwrap().len(), 512);
}

#[test]
fn vault_errors_never_cross_into_settings() {
    struct Locked;
    impl KeyVault for Locked {
        fn get(&self, _: &str) -> Option<String> {
            None
        }
        fn set(&self, _: &str, _: &str) -> Result<(), String> {
            Err("private diagnostic".into())
        }
    }
    assert!(!key_status("openai", "", &Locked).unwrap());
    assert_eq!(
        store_key("openai", "", &mock(), &Locked).unwrap_err(),
        "Could not save the decision key in the system keychain."
    );
}

#[test]
fn the_localhost_override_never_uses_an_external_address_or_changes_the_selected_port() {
    assert!(LOOPBACK.iter().all(|a| a.ip().is_loopback() && a.port() == 0));
    assert!(LOOPBACK.iter().any(SocketAddr::is_ipv4));
    assert!(LOOPBACK.iter().any(SocketAddr::is_ipv6));
    for (provider, port) in [("ollama", 11434), ("lmstudio", 1234)] {
        let local = endpoint(provider, "").unwrap();
        assert_eq!(local.url.host_str(), Some("localhost"));
        assert_eq!(local.url.port(), Some(port));
        assert!(local.account.is_none());
    }
}

#[test]
fn the_api_receives_only_bounded_status_labels() {
    let labels = vec!["กำลังโหลด".to_string(), "Sync pending".to_string()];
    let body = payload("openai", "example", &labels).unwrap();
    assert_eq!(body["messages"].as_array().unwrap().len(), 2);
    assert_eq!(body["messages"][1]["content"], serde_json::to_string(&labels).unwrap());
    assert_eq!(body["max_completion_tokens"], 16);
    assert_eq!(body["stream"], false);
    assert!(body["tools"].is_null());
    for invalid in [
        vec![],
        vec!["a".repeat(81)],
        vec!["line\nbreak".into()],
        vec!["row".into(); 5],
    ] {
        assert!(payload("custom", "example", &invalid).is_none());
    }
}

#[test]
fn prepare_never_sends_and_rechecks_permission_after_credential_lookup() {
    let vault = Vault::default();
    let labels = vec!["Please wait".to_string()];
    let request = |provider: &str, current: bool| prepare(provider, "", "example", &labels, &vault, || current);
    let local = request("ollama", true).unwrap();
    assert_eq!(local.url().as_str(), "http://localhost:11434/v1/chat/completions");
    assert!(!local.headers().contains_key(reqwest::header::AUTHORIZATION));
    assert!(request("google", true).is_none());
    store_key("google", "", &mock(), &vault).unwrap();
    assert!(request("google", false).is_none());
    let remote = request("google", true).unwrap();
    assert_eq!(remote.method(), reqwest::Method::POST);
    assert_eq!(
        remote.url().as_str(),
        "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions"
    );
    assert!(remote.headers()[reqwest::header::AUTHORIZATION].is_sensitive());
    assert!(remote.timeout().is_some_and(|timeout| *timeout <= TIMEOUT));
    let body = remote.body().unwrap().as_bytes().unwrap();
    assert!(!String::from_utf8_lossy(body).contains(&mock()));
}

#[test]
fn decisions_status_budget_is_bounded_and_separate_from_chat() {
    let vault = Vault::default();
    store_key(DECISIONS, "", &mock(), &vault).unwrap();
    for provider in [DECISIONS, "openai"] {
        let labels = ["Saved".to_owned()];
        let request = prepare(provider, "", "example", &labels, &vault, || true).unwrap();
        let limit = *request.timeout().unwrap();
        if provider == DECISIONS {
            assert!(limit > Duration::from_secs(3) && limit <= Duration::from_secs(5));
        } else {
            assert!(limit <= TIMEOUT);
        }
    }
}

#[test]
fn only_four_exact_status_words_can_cross_back() {
    let answer = |value: &str| json!({"choices": [{"message": {"content": value}}]});
    for expected in ["blocked", "loading", "ready", "unknown"] {
        let data = answer(&format!(" {expected}\n"));
        assert_eq!(status(data.to_string().as_bytes()), Some(expected));
    }
    for invalid in [
        "",
        "READY",
        "ready\nclick",
        "continue",
        "blocked or loading",
        "approved",
    ] {
        assert!(status(answer(invalid).to_string().as_bytes()).is_none());
    }
    let mut data = answer("ready");
    data["choices"][0]["message"]["tool_calls"] = json!([{"type": "function"}]);
    assert!(status(data.to_string().as_bytes()).is_none());
    let mut truncated = answer("ready");
    truncated["choices"][0]["finish_reason"] = json!("length");
    assert!(status(truncated.to_string().as_bytes()).is_none());
    let mut ambiguous = answer("ready");
    ambiguous["choices"]
        .as_array_mut()
        .unwrap()
        .push(json!({"message": {"content": "blocked"}}));
    assert!(status(ambiguous.to_string().as_bytes()).is_none());
    assert!(status(b"invalid response").is_none());
    assert!(status(b"{}").is_none());
}

#[cfg(windows)]
#[test]
fn a_hosted_decision_goes_through_the_proxy_unread_and_a_local_one_never() {
    use crate::proxy::tests::{pretend, Fake};
    let ask = |url: &str| {
        // On this thread, since only this thread has the made-up proxy.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let request = client()
            .unwrap()
            .post(url)
            .bearer_auth("synthetic-key")
            .body("made up words");
        runtime.block_on(async { send(request.build().unwrap(), || true).await })
    };
    let fake = Fake::start(false);
    let _here = pretend(&[("HTTPS_PROXY", &fake.address())], Default::default());
    assert!(ask("https://api.service.test/v1").is_none());
    // Nothing listens at this port.
    assert!(ask("https://localhost:9/v1").is_none());
    let seen = fake.finish();
    assert_eq!(seen.len(), 1);
    seen[0].holds_only_tls_for("api.service.test", &["synthetic-key", "made up words"]);
}
