use super::super::{cloud_provider, Destination, Planner, LIMIT, READ_FIRST};
use super::*;
use crate::model_ref::ModelRef;
use std::sync::atomic::Ordering;

fn launch(provider: &str) -> Invocation {
    let model = ModelRef::parse(&format!("{provider}/chosen-model")).unwrap();
    Invocation {
        program: Default::default(),
        args: vec!["--native-agent".into(), "--cloud-handoff".into()],
        env: model.env().into(),
        cwd: Default::default(),
    }
}

#[test]
fn cloud_failures_expose_only_static_categories() {
    assert_eq!(rejection(401), "The cloud provider rejected the task key.");
    assert_eq!(rejection(403), "The cloud provider denied access (HTTP 403).");
    assert_eq!(rejection(404), "The cloud model or endpoint was not found (HTTP 404).");
    assert_ne!(rejection(429), rejection(401));
    assert_ne!(rejection(504), rejection(500));
    assert_eq!(rejection(301), UNAVAILABLE);
}

#[test]
fn remote_handshake_has_a_separate_budget_inside_the_turn() {
    use super::super::{connection_budget, TURN_TIME};
    use std::time::Duration;
    let local = Destination::Local(Url::parse("http://localhost:11434").unwrap());
    let cloud = Destination::Cloud(route(&launch("openai")).unwrap().0);
    assert_eq!(connection_budget(&local), Duration::from_secs(3));
    assert!(connection_budget(&cloud) >= Duration::from_secs(10));
    assert!(connection_budget(&cloud) < TURN_TIME);
}

#[test]
fn only_the_core_can_select_a_builtin_cloud_endpoint() {
    for (id, expected) in [
        ("openai", "https://api.openai.com/v1/chat/completions"),
        ("openrouter", "https://openrouter.ai/api/v1/chat/completions"),
        (
            "google",
            "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions",
        ),
        ("deepseek", "https://api.deepseek.com/chat/completions"),
        ("anthropic", "https://api.anthropic.com/v1/messages"),
    ] {
        let mut spec = launch(id);
        assert_eq!(cloud_provider(&spec), Some(id));
        let (target, model) = route(&spec).unwrap();
        assert_eq!(target.url.as_str(), expected);
        assert_eq!(model, "chosen-model");
        spec.args.insert(1, "--no-pause-on-input".into());
        assert_eq!(cloud_provider(&spec), Some(id));
        spec.args.pop();
        assert_eq!(cloud_provider(&spec), None);
    }
    for id in ["ollama", "lmstudio", "custom", "demo"] {
        assert!(Planner::new(&launch(id), "inspect A").is_err());
    }
    for flag in ["--fake", "--private-app", "--restricted", "--cloud-handoff"] {
        let mut spec = launch("openai");
        spec.args.insert(1, flag.into());
        assert!(cloud_provider(&spec).is_none());
    }
    let mut spec = launch("openai");
    spec.env
        .push((providers::ADDRESS_VARIABLE.into(), "https://example.invalid".into()));
    assert!(cloud_provider(&spec).is_none());
    spec.env.pop();
    spec.env[1].1 = "https://example.invalid".into();
    assert!(cloud_provider(&spec).is_none());
    spec.env[1] = spec.env[0].clone();
    assert!(cloud_provider(&spec).is_none());
}

fn response(id: &str, content: &str) -> Value {
    if id == "anthropic" {
        json!({"type":"message","role":"assistant","stop_reason":"end_turn","content":[{"type":"text","text":content}]})
    } else {
        json!({"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":content}}]})
    }
}

// Exercise the production budget, request shaping, parser and conversation
// without opening a socket or looking up a credential.
fn reply(planner: &mut Planner, feedback: Option<&str>, step: Value) -> Result<Turn, &'static str> {
    planner.next_with(
        feedback,
        None,
        &AtomicBool::new(false),
        async move |_, target, body, _| {
            let Destination::Cloud(route) = target else {
                panic!("expected cloud")
            };
            let super::super::Request::Json(body) = body else {
                panic!("cloud cannot receive visual bytes")
            };
            assert_eq!(body["model"], "chosen-model");
            assert_eq!(body["stream"], false);
            assert!(body.get("tools").is_none());
            let messages = body["messages"].as_array().unwrap();
            assert_eq!(messages.last().unwrap()["role"], "user");
            let user = parse_json(messages.last().unwrap()["content"].as_str().unwrap().as_bytes()).unwrap();
            assert_eq!(user["goal"], "inspect A");
            assert!(user["recent_steps"].as_array().unwrap().len() <= 4);
            if route.provider == "anthropic" {
                assert_eq!(messages.len(), 1);
                assert!(body["system"].is_string());
                assert!(body.get("response_format").is_none());
            } else {
                assert_eq!(messages.len(), 2);
                assert_eq!(body["response_format"]["type"], "json_object");
            }
            if route.provider == "openai" {
                assert_eq!(body["store"], false);
                assert!(body.get("temperature").is_none());
                assert!(body.get("max_tokens").is_none());
                assert_eq!(body["max_completion_tokens"], 768);
            } else {
                assert_eq!(body["max_tokens"], 768);
            }
            let bytes = serde_json::to_vec(&response(route.provider, &step.to_string())).unwrap();
            route.answer(&bytes, "unrelated")
        },
    )
}

#[test]
fn cloud_turns_require_an_observation_on_each_side_of_an_input() {
    let read = json!({"action":{"version":1,"kind":"read","app":"A"}});
    let input = json!({"action":{"version":1,"kind":"type","app":"A","text":"hello"}});
    let done = json!({"done":"checked"});
    for provider in ["openai", "anthropic", "google", "deepseek", "openrouter"] {
        let mut planner = Planner::new(&launch(provider), "inspect A").unwrap();
        assert!(matches!(reply(&mut planner, None, input.clone()), Err(READ_FIRST)));
        assert!(matches!(reply(&mut planner, None, read.clone()), Err(LIMIT)));
        let mut planner = Planner::new(&launch(provider), "inspect A").unwrap();
        reply(&mut planner, None, read.clone()).unwrap();
        reply(&mut planner, Some("caption"), input.clone()).unwrap();
        assert!(matches!(
            reply(&mut planner, Some("typed"), done.clone()),
            Err(READ_FIRST)
        ));
        let mut planner = Planner::new(&launch(provider), "inspect A").unwrap();
        reply(&mut planner, None, read.clone()).unwrap();
        reply(&mut planner, Some("caption"), input.clone()).unwrap();
        assert_eq!(planner.reobserve().unwrap()["kind"], "read");
        reply(&mut planner, Some("fresh"), input.clone()).unwrap();
        reply(&mut planner, Some("typed"), read.clone()).unwrap();
        assert!(matches!(
            reply(&mut planner, Some("caption"), done.clone()),
            Ok(Turn::Done(_))
        ));
        assert!(matches!(reply(&mut planner, None, read.clone()), Err(LIMIT)));
    }
}

#[test]
fn cloud_rejects_escaped_protected_text_and_nontext_responses() {
    for id in ["anthropic", "openai"] {
        let (target, _) = route(&launch(id)).unwrap();
        for field in ["error", "refusal", "function_call", "tool_calls"] {
            let mut reply = response(id, r#"{"done":"finished"}"#);
            reply[field] = json!("unexpected");
            assert!(target
                .answer(&serde_json::to_vec(&reply).unwrap(), "unrelated")
                .is_err());
            reply[field] = Value::Null;
            if id == "anthropic" {
                reply["content"][0][field] = json!("unexpected");
            } else {
                reply["choices"][0][field] = json!("unexpected");
            }
            assert!(target
                .answer(&serde_json::to_vec(&reply).unwrap(), "unrelated")
                .is_err());
        }
        for content in [
            r#"{"done":"c\u0061ption"}"#,
            r#"{"action":{"version":1,"kind":"read","app":"c\u0061ption"}}"#,
            r#"{"action":{"version":1,"kind":"type","app":"A","text":"caption"}}"#,
        ] {
            let bytes = serde_json::to_vec(&response(id, content)).unwrap();
            assert!(target.answer(&bytes, "caption").is_err());
        }
    }
    let valid = response("anthropic", r#"{"done":"finished"}"#);
    for (key, value) in [
        ("stop_reason", json!("max_tokens")),
        ("stop_reason", json!("refusal")),
        ("refusal", json!(true)),
        ("role", json!("user")),
        ("content", json!([valid["content"][0], valid["content"][0]])),
        (
            "content",
            json!([{"type":"tool_use","text":valid["content"][0]["text"]}]),
        ),
    ] {
        let mut modified = valid.clone();
        modified[key] = value;
        assert!(anthropic(&serde_json::to_vec(&modified).unwrap()).is_none());
    }
}

#[test]
fn cancel_during_a_cloud_request_discards_the_answer_and_seals_the_planner() {
    let mut planner = Planner::new(&launch("openai"), "inspect A").unwrap();
    let cancelled = AtomicBool::new(false);
    let result = planner.next_with(None, None, &cancelled, async |_, _, _, stop| {
        stop.store(true, Ordering::Release);
        std::future::pending().await
    });
    assert!(matches!(result, Err(STOPPED)));
    assert!(matches!(
        reply(&mut planner, None, json!({"done":"ignored"})),
        Err(LIMIT)
    ));
}

#[test]
fn cloud_bar_cannot_override_the_endpoint_or_adopt_a_handoff_marker() {
    let mut worker = launch("openai");
    worker.args[1] = "--cloud-bar".into();
    assert_eq!(route(&worker).is_some(), cfg!(all(windows, feature = "native-runtime")));
    for extra in [
        "--cloud-handoff",
        "--reply-language=auto",
        "--reply-language=other",
        "--no-pause-on-input",
    ] {
        worker.args.push(extra.into());
        assert!(route(&worker).is_none());
        worker.args.pop();
    }
    worker
        .env
        .push((providers::ADDRESS_VARIABLE.into(), "https://example.invalid".into()));
    assert!(route(&worker).is_none());
    for provider in ["ollama", "lmstudio", "custom", "demo"] {
        let mut local = launch(provider);
        local.args[1] = "--cloud-bar".into();
        assert!(Planner::new(&local, "inspect A").is_err());
    }
    let mut remote = launch("openai");
    remote.args.push("--reply-language=th".into());
    assert!(route(&remote).is_none());
}

#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn cloud_bar_limits_requests_preserves_language_and_rejects_context_without_io() {
    use super::super::{MAX_TURNS, UNSAFE_TEXT};
    let mut worker = launch("openai");
    worker.args[1] = "--cloud-bar".into();
    worker.args.push("--reply-language=th".into());
    let plan = || Planner::new(&worker, "inspect A").unwrap();
    let mut planner = plan();
    let mut read = json!({"action":{"version":1,"kind":"read","app":"A"}});
    let first = planner.next_with(
        None,
        None,
        &AtomicBool::new(false),
        async |_, destination, request, _| {
            let (Destination::Cloud(_), super::super::Request::Json(body)) = (destination, request) else {
                panic!("expected cloud text only")
            };
            let messages = &body["messages"];
            assert!(messages[0]["content"].as_str().unwrap().contains("in Thai"));
            let user = parse_json(messages[1]["content"].as_str().unwrap().as_bytes()).unwrap();
            assert_eq!(user, json!({"goal":"inspect A","recent_steps":[]}));
            Ok(Turn::Action(read["action"].clone()))
        },
    );
    assert!(matches!(first, Ok(Turn::Action(_))));
    assert_eq!(MAX_TURNS, 16);
    for _ in 1..MAX_TURNS - 1 {
        reply(&mut planner, Some("caption"), read.clone()).unwrap();
    }
    assert!(matches!(reply(&mut planner, Some("caption"), read.take()), Err(LIMIT)));
    assert!(matches!(
        reply(&mut planner, None, json!({"done":"ignored"})),
        Err(LIMIT)
    ));

    let mut planner = plan();
    planner.set_notes(Some(Box::new(json!({"A":["private note"]}))));
    assert!(matches!(
        reply(&mut planner, None, json!({"done":"ignored"})),
        Err(UNSAFE_TEXT)
    ));
    let mut planner = plan();
    let cancelled = AtomicBool::new(true);
    let stopped = planner.next_with(None, None, &cancelled, async |_, _, _, _| panic!("cancelled request"));
    assert!(matches!(stopped, Err(STOPPED)));
}
