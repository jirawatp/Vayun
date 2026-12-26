use super::*;

fn configured(provider: &str, base: Option<&str>) -> Invocation {
    let mut env = vec![
        ("VAYUN_PROVIDER".into(), provider.into()),
        ("VAYUN_MODEL".into(), "local/qwen:7b".into()),
    ];
    if let Some(address) = base {
        env.push((providers::ADDRESS_VARIABLE.into(), address.to_owned()));
    }
    Invocation {
        program: Default::default(),
        cwd: Default::default(),
        args: Vec::new(),
        env,
    }
}

#[test]
fn selected_provider_pins_the_endpoint_and_model() {
    for (provider, address, expected) in [
        ("ollama", None, "http://localhost:11434/v1/chat/completions"),
        ("lmstudio", None, "http://localhost:1234/v1/chat/completions"),
        (
            "custom",
            Some("http://[::1]:8000/v1/"),
            "http://[::1]:8000/v1/chat/completions",
        ),
        (
            "custom",
            Some("http://127.0.0.1:8080/api"),
            "http://127.0.0.1:8080/api/chat/completions",
        ),
    ] {
        let (url, model) = endpoint(&configured(provider, address)).unwrap();
        assert_eq!(url.as_str(), expected);
        assert_eq!(model, "local/qwen:7b");
    }
}

#[test]
fn no_remote_or_ambiguous_model_addresses() {
    for base in [
        "https://127.0.0.1/v1",
        "https://example.invalid/v1",
        "http://localhost.example.invalid/v1",
        "http://localhost@127.0.0.1/v1",
        "http://localhost:0/v1",
        "http://127.1/v1",
        "http://2130706433/v1",
        "http://0x7f000001/v1",
        "http://[::ffff:127.0.0.1]/v1",
        "http://127.0.0.1/../other",
        "http://127.0.0.1/v1?path=x",
        "http://localhost/v1#extra",
        "http://localhost/%2e%2e/",
    ] {
        assert!(endpoint(&configured("custom", Some(base))).is_err());
    }
    for provider in ["openai", "demo", "openrouter", "custom", "unknown"] {
        assert!(endpoint(&configured(provider, None)).is_err());
    }
    assert!(endpoint(&configured("ollama", Some("http://localhost:8000/v1"))).is_err());
    for flag in ["--fake", "--private-app", "--private-app=A"] {
        let mut spec = configured("ollama", None);
        spec.args.push(flag.into());
        assert!(endpoint(&spec).is_err());
    }
}

fn answer(text: &str) -> Value {
    json!({"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":text}}]})
}

fn turn(value: &Value) -> Option<Turn> {
    decode(&serde_json::to_vec(value).unwrap())
}

#[test]
fn answers_are_complete_unambiguous_and_never_tool_calls() {
    let reply = answer(r#"{"done":"เสร็จแล้ว"}"#);
    assert!(matches!(turn(&reply), Some(Turn::Done(s)) if s == "เสร็จแล้ว"));
    for field in ["tool_calls", "refusal", "function_call", "role"] {
        let mut invalid = reply.clone();
        invalid["choices"][0]["message"][field] = json!("unexpected");
        assert!(turn(&invalid).is_none());
    }
    let mut truncated = reply.clone();
    truncated["choices"][0]["finish_reason"] = json!("length");
    assert!(turn(&truncated).is_none());
    let duplicate = &reply["choices"][0];
    assert!(turn(&json!({"choices":[duplicate, duplicate]})).is_none());
    for text in [
        r#"{"done":"a","done":"b"}"#,
        r#"{"action":{"version":1,"kind":"read","app":"A","app":"B"}}"#,
        r#"{"action":{"version":1,"kind":"read","app":"A"},"done":"b"}"#,
        r#"{"action":{"version":1,"kind":"read","app":"A","code":"extra"}}"#,
        r#"{"action":{"version":1,"kind":"read","app":"A","view":"tree"}}"#,
        r#"{"action":{"version":1,"kind":"scroll","app":"A","x":1,"y":2,"direction":"up"}}"#,
        r#"{"action":{"version":1,"kind":"drag","app":"A","x":1,"y":2,"end_x":3,"end_y":4}}"#,
        r#"{"action":{"version":1,"kind":"click","app":"A","element":2}}"#,
        r#"{"action":[{"version":1,"kind":"read","app":"A"}]}"#,
        r#"{"action":{"version":1,"kind":"click","x":1,"y":1}}"#,
        r#"{"action":{"version":1,"kind":"click","app":"A","x":-1,"y":1}}"#,
        r#"{"action":{"version":1,"kind":"key","app":"A","text":"A\nB"}}"#,
        r#"{"done":"  "}"#,
        r#"{"done":"ok"}{}"#,
    ] {
        assert!(turn(&answer(text)).is_none());
    }
    assert!(turn(&answer(&"a".repeat(4097))).is_none());
}

#[test]
fn driver_actions_use_named_apps_only() {
    for action in [
        json!({"kind":"read", "version":1, "app":"A", "view":"image"}),
        json!({"kind":"read", "version":1, "app":"A"}),
        json!({"kind":"click", "version":1, "app":"A","x":0,"y":1}),
        json!({"kind":"double_click", "version":1, "app":"A","x":1,"y":2}),
        json!({"kind":"right_click", "version":1, "app":"A","x":3,"y":4}),
        json!({"kind":"type", "version":1, "app":"A","text":"สวัสดี"}),
        json!({"kind":"key", "version":1, "app":"A","text":"ctrl+a"}),
    ] {
        let text = json!({"action":action}).to_string();
        assert!(matches!(turn(&answer(&text)), Some(Turn::Action(a)) if a == action));
        let mut unnamed = action;
        unnamed.as_object_mut().unwrap().remove("app");
        assert!(!valid_action(&unnamed));
    }
}

fn read(app: &str) -> Turn {
    Turn::Action(json!({"version":1,"kind":"read","app":app}))
}

#[test]
fn both_sides_of_every_input_need_a_read_of_that_app() {
    let input = turn(&answer(
        r#"{"action":{"version":1,"kind":"type","app":"A","text":"hello"}}"#,
    ))
    .unwrap();
    let done = Turn::Done("Finished".into());
    let mut chat = Conversation::new("write to A").unwrap();
    assert!(chat.check(&input, 10).is_err());
    chat.check(&read("B"), 10).unwrap();
    assert!(chat.check(&input, 9).is_err());
    chat.check(&read("A"), 9).unwrap();
    assert!(chat.check(&input, 2).is_err());
    chat.check(&input, 8).unwrap();
    assert!(chat.check(&input, 7).is_err());
    assert!(chat.check(&done, 7).is_err());
    assert!(chat.check(&read("B"), 7).is_err());
    chat.check(&read("A"), 7).unwrap();
    chat.check(&done, 6).unwrap();
}

#[test]
fn only_bounded_text_and_recent_history_reach_the_request() {
    assert!(Conversation::new(&"a".repeat(4097)).is_err());
    let mut chat = Conversation::new("inspect").unwrap();
    assert!(chat.request("local", Some("unexpected")).is_err());
    assert!(chat.request("local", None).is_ok());
    chat.check(&read("A"), 8).unwrap();
    assert!(chat.request("local", None).is_err());
    assert!(chat.request("local", Some("data:image/png;base64,abc")).is_err());
    assert!(chat.request("local", Some(&"a".repeat(2049))).is_err());
    chat.request("local", Some("oldest")).unwrap();
    for _ in 0..HISTORY {
        chat.check(&read("A"), 8).unwrap();
        let body = chat.request("local", Some("app text")).unwrap();
        assert_eq!(body["stream"], false);
        assert_eq!(body["model"], "local");
        assert_eq!(body["messages"].as_array().unwrap().len(), 2);
        assert!(body["messages"][1]["content"].is_string());
    }
    assert_eq!(chat.history.len(), HISTORY);
    assert!(!json!(chat.history).to_string().contains("oldest"));
}

#[test]
fn cancel_drops_an_in_flight_future_without_resending() {
    let rt = runtime::Builder::new_current_thread().enable_time().build().unwrap();
    let cancelled = AtomicBool::new(false);
    rt.block_on(async {
        let stalled = async {
            cancelled.store(true, Ordering::Release);
            std::future::pending::<Result<Turn, &'static str>>().await
        };
        let result = timeout(Duration::from_secs(2), interruptible(&cancelled, stalled))
            .await
            .unwrap();
        assert!(matches!(result, Err(STOPPED)));
        let unstarted = async {
            assert!(!cancelled.load(Ordering::Acquire));
            Err(INVALID)
        };
        assert!(matches!(interruptible(&cancelled, unstarted).await, Err(STOPPED)));
    });
}
