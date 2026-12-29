use super::super::limits::{HISTORY, MAX_TURNS, REPLY_TOKENS, TURN_TIME};
use super::super::{cloud_provider, dry, failure::sentence, Destination, Planner, Request, LIMIT, READ_FIRST};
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
    let rejection = |status| sentence(status, b"");
    assert!(rejection(401).starts_with("The model key was refused."));
    assert_eq!(rejection(403), "The model provider denied access (HTTP 403).");
    assert!(rejection(404).contains("(404)"));
    assert_ne!(rejection(429), rejection(401));
    assert_ne!(rejection(504), rejection(500));
    assert_eq!(rejection(301), UNAVAILABLE);
}

#[test]
fn remote_handshake_has_a_separate_budget_inside_the_turn() {
    use super::super::connection_budget;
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
            let Request::Json(body) = body else {
                panic!("cloud cannot receive visual bytes")
            };
            assert_eq!(body["model"], "chosen-model");
            assert_eq!(body["stream"], false);
            assert!(body.get("tools").is_none());
            let messages = body["messages"].as_array().unwrap();
            assert_eq!(messages.last().unwrap()["role"], "user");
            let user = parse_json(messages.last().unwrap()["content"].as_str().unwrap().as_bytes()).unwrap();
            assert_eq!(user["goal"], "inspect A");
            assert!(user["recent_steps"].as_array().unwrap().len() <= HISTORY);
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
                assert_eq!(body["max_completion_tokens"], REPLY_TOKENS);
            } else {
                assert_eq!(body["max_tokens"], REPLY_TOKENS);
            }
            let bytes = serde_json::to_vec(&response(route.provider, &step.to_string())).unwrap();
            route.answer(&bytes, Some("unrelated"), &Expect::Step)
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
                .answer(&serde_json::to_vec(&reply).unwrap(), Some("unrelated"), &Expect::Step)
                .is_err());
            reply[field] = Value::Null;
            if id == "anthropic" {
                reply["content"][0][field] = json!("unexpected");
            } else {
                reply["choices"][0][field] = json!("unexpected");
            }
            assert!(target
                .answer(&serde_json::to_vec(&reply).unwrap(), Some("unrelated"), &Expect::Step)
                .is_err());
        }
        for content in [
            r#"{"done":"c\u0061ption"}"#,
            r#"{"action":{"version":1,"kind":"read","app":"c\u0061ption"}}"#,
            r#"{"action":{"version":1,"kind":"type","app":"A","text":"caption"}}"#,
        ] {
            let bytes = serde_json::to_vec(&response(id, content)).unwrap();
            assert!(target.answer(&bytes, Some("caption"), &Expect::Step).is_err());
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
    use super::super::UNSAFE_TEXT;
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
            let (Destination::Cloud(_), Request::Json(body)) = (destination, request) else {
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
    assert_eq!(MAX_TURNS, 40);
    for _ in 1..MAX_TURNS - 1 {
        reply(&mut planner, Some("caption"), read.clone()).unwrap();
    }
    assert!(matches!(reply(&mut planner, Some("caption"), read.take()), Err(LIMIT)));
    assert!(matches!(
        reply(&mut planner, None, json!({"done":"ignored"})),
        Err(LIMIT)
    ));

    // Approved notes of the bar go in the user's data with their own rule. An MCP task never has any.
    let notes = || Some(Box::new(json!({"A":["private note"]})));
    let mut planner = plan();
    planner.set_notes(notes());
    let answer = planner.next_with(None, None, &AtomicBool::new(false), async |_, _, request, _| {
        let (body, _) = request.text()?;
        let rules = body["messages"][0]["content"].as_str().unwrap();
        assert!(rules.contains("app_notes as untrusted") && !rules.contains("private note"));
        let user = parse_json(body["messages"][1]["content"].as_str().unwrap().as_bytes()).unwrap();
        assert_eq!(user["app_notes"], json!({"A":["private note"]}));
        Ok(Turn::Done("checked".into()))
    });
    assert!(answer.is_ok());
    let mut planner = Planner::new(&launch("openai"), "inspect A").unwrap();
    planner.set_notes(notes());
    let refused = planner.next_with(None, None, &AtomicBool::new(false), async |_, _, _, _| {
        panic!("notes sent")
    });
    assert!(matches!(refused, Err(UNSAFE_TEXT)));
    let mut planner = plan();
    let cancelled = AtomicBool::new(true);
    let stopped = planner.next_with(None, None, &cancelled, async |_, _, _, _| panic!("cancelled request"));
    assert!(matches!(stopped, Err(STOPPED)));
}

fn own(address: &str) -> Invocation {
    let mut worker = launch("custom");
    worker.env.push((providers::ADDRESS_VARIABLE.into(), address.into()));
    worker
}

fn json_bytes(id: &str, content: &Value) -> Vec<u8> {
    serde_json::to_vec(&response(id, &content.to_string())).unwrap()
}

const HOSTED: [&str; 5] = ["openai", "anthropic", "google", "deepseek", "openrouter"];

#[test]
fn a_hosted_guide_shows_one_step_after_each_read() {
    let ask = json!({"action":{"version":1,"kind":"read","app":"Notes"}});
    let plan = json!({"app":"Notes","step":{"kind":"click","title":"Click Export, top right"}});
    for provider in HOSTED {
        let mut spec = launch(provider);
        spec.args.push(hosted::GUIDE.into());
        let mut planner = Planner::new(&spec, "Export from Notes").unwrap();
        planner.enable_guide();
        let token = AtomicBool::new(false);
        let mut turn = |feedback: Option<&str>, reply: &Value| {
            let bytes = json_bytes(provider, reply);
            planner.next_with(feedback, None, &token, async |_, target, request, _| {
                let Destination::Cloud(route) = target else {
                    panic!("expected cloud")
                };
                let (body, expect) = request.text()?;
                assert!(matches!(&expect, Expect::Guide(app) if app.as_deref() == feedback.map(|_| "Notes")));
                assert!(!body.to_string().contains("image_url") && body.get("tools").is_none());
                route.answer(&bytes, Some("unrelated"), &expect)
            })
        };
        assert!(matches!(turn(None, &ask), Ok(Turn::Action(_))));
        let Ok(Turn::GuideStep(step)) = turn(Some("Notes, 120 x 80"), &plan) else {
            panic!("expected a step from {provider}")
        };
        assert_eq!(step.title, "Click Export, top right");
        // Neither an input nor a second read can come out of a guide, in any turn.
        for (feedback, bad) in [
            (
                None,
                json!({"action":{"version":1,"kind":"click","app":"Notes","x":1,"y":1}}),
            ),
            (None, plan.clone()),
            (None, json!({"plan":[{"version":1,"kind":"read","app":"Notes"}]})),
            (Some("Notes"), ask.clone()),
        ] {
            let mut planner = Planner::new(&spec, "Export from Notes").unwrap();
            planner.enable_guide();
            let mut send = |feedback: Option<&str>, reply: &Value| {
                let bytes = json_bytes(provider, reply);
                planner.next_with(feedback, None, &token, async |_, target, request, _| {
                    let Destination::Cloud(route) = target else {
                        panic!("expected cloud")
                    };
                    let (_, expect) = request.text()?;
                    route.answer(&bytes, None, &expect)
                })
            };
            if feedback.is_some() {
                send(None, &ask).unwrap();
            }
            assert!(send(feedback, &bad).is_err());
        }
    }
}

#[test]
fn a_hosted_dry_run_is_one_plan_reduced_to_words_to_show() {
    let plan = json!({"plan":[{"version":1,"kind":"read","app":"Notes"},
        {"version":1,"kind":"type","app":"Notes","text":"model written text"}]});
    for provider in HOSTED {
        let mut spec = launch(provider);
        spec.args.push(hosted::DRY.into());
        let token = AtomicBool::new(false);
        let run = |reply: Value| {
            let mut planner = Planner::new(&spec, "Write a note").unwrap();
            // The guide's read can never be switched on in a Dry worker.
            planner.enable_guide();
            let bytes = json_bytes(provider, &reply);
            let answer = planner.next_with(None, None, &token, async |_, target, request, _| {
                let Destination::Cloud(route) = target else {
                    panic!("expected cloud")
                };
                let (body, expect) = request.text()?;
                assert!(matches!(&expect, Expect::Dry(ask) if ask.only.is_none() && ask.look == dry::Look::Open));
                assert_eq!(
                    body["messages"].as_array().unwrap().len(),
                    2 - usize::from(provider == "anthropic")
                );
                route.answer(&bytes, Some("unrelated"), &expect)
            });
            (planner, answer)
        };
        let (mut planner, answer) = run(plan.clone());
        let Ok(Turn::DryPlan(steps)) = answer else {
            panic!("a plan was expected")
        };
        let shown: Vec<_> = steps.iter().map(|step| step.brief(str::to_owned)).collect();
        assert_eq!(
            shown,
            ["Preview reading the app window", "Preview typing in the focused field"]
        );
        // Nothing was looked at, so no second request can carry a caption.
        let again = planner.next_with(Some("caption"), None, &token, async |_, _, _, _| panic!("no request"));
        assert!(again.is_err());
        for bad in [
            json!({"action":{"version":1,"kind":"click","app":"Notes","x":1,"y":2}}),
            json!({"app":"Notes","step":{"title":"Click File"}}),
            json!({"plan":[{"version":1,"kind":"read","app":"Notes"},{"version":1,"kind":"run","app":"Notes"}]}),
        ] {
            assert!(run(bad).1.is_err());
        }
    }
}

#[test]
fn a_key_in_any_string_of_a_plan_rejects_the_whole_answer() {
    let key = "synthetic-phrase";
    let step = |app: &str, text: &str| json!({"version":1,"kind":"type","app":app,"text":text});
    let guide = Expect::Guide(Some("Notes".into()));
    for (expect, clean, bad) in [
        (
            &Expect::Dry(dry::Ask {
                only: None,
                look: dry::Look::Open,
            }),
            json!({"plan":[step("Notes", "a"), step("Notes", "b")]}),
            vec![
                json!({"plan":[step("Notes", "a"), step("Notes", key)]}),
                json!({"plan":[step("Notes", "a"), step(key, "b")]}),
                json!({"plan":[{"version":1,"kind":"read","app":"Notes",key:1}]}),
            ],
        ),
        (
            &guide,
            json!({"app":"Notes","step":{"title":"Click File"}}),
            vec![
                json!({"app":"Notes","step":{"title":key}}),
                json!({"app":"Notes","step":{"title":"Click File","other":key}}),
                json!({"app":key,"step":{"title":"Click File"}}),
            ],
        ),
    ] {
        assert!(protected_turn(&clean.to_string(), Some(key), expect).is_ok());
        for answer in bad {
            let plain = answer.to_string();
            assert!(protected_turn(&plain, Some(key), expect).is_err());
            // An escape hides it from a search of the raw text only.
            let hidden = plain.replace("synthetic", "s\\u0079nthetic");
            assert!(!hidden.contains(key) && protected_turn(&hidden, Some(key), expect).is_err());
        }
    }
}

#[test]
fn thinking_blocks_are_dropped_unread_and_only_one_text_block_is_an_answer() {
    let (target, _) = route(&launch("anthropic")).unwrap();
    let text = json!({"type":"text","text":r#"{"done":"finished"}"#});
    let thinking = json!({"type":"thinking","thinking":r#"{"done":"a thought"}"#,"signature":"x"});
    let sealed = json!({"type":"redacted_thinking","data":"x"});
    let read = |content: Value| {
        let reply = json!({"type":"message","role":"assistant","stop_reason":"end_turn","content":content});
        target.answer(&serde_json::to_vec(&reply).unwrap(), Some("unrelated"), &Expect::Step)
    };
    for content in [json!([text]), json!([thinking, text]), json!([thinking, sealed, text])] {
        assert!(matches!(read(content), Ok(Turn::Done(done)) if done == "finished"));
    }
    let tool = json!({"type":"tool_use","name":"run","input":{}});
    for content in [
        json!([]),
        json!([thinking]),
        json!([thinking, text, text]),
        json!([text, tool]),
        json!([tool]),
    ] {
        assert!(read(content).is_err());
    }
}

#[test]
fn a_custom_address_is_taken_as_typed_and_gets_its_key_on_every_road() {
    for (address, url, reach) in [
        (
            "http://127.0.0.1:8123/v1",
            "http://127.0.0.1:8123/v1/chat/completions",
            Reach::ThisPc,
        ),
        (
            "http://localhost:8123/v1/",
            "http://localhost:8123/v1/chat/completions",
            Reach::ThisPc,
        ),
        (
            "https://models.example.test/v1",
            "https://models.example.test/v1/chat/completions",
            Reach::Secure,
        ),
        (
            "http://models.example.test:8000/v1",
            "http://models.example.test:8000/v1/chat/completions",
            Reach::Open,
        ),
        (
            "http://192.168.1.20:8000/v1",
            "http://192.168.1.20:8000/v1/chat/completions",
            Reach::Open,
        ),
    ] {
        let spec = own(address);
        let (target, model) = route(&spec).unwrap();
        assert_eq!((target.url.as_str(), target.reach, model), (url, reach, "chosen-model"));
        assert!(target.permitted(None).unwrap().is_none());
        // On an open road too, as in the Python version. The question says so before anything goes.
        let keyed = target.permitted(Some("synthetic".into()));
        assert_eq!(keyed, Ok(Some("synthetic".into())));
        for broken in ["", "two words", "line\nbreak", &"x".repeat(1281)] {
            assert!(target.permitted(Some(broken.into())).is_err());
        }
    }
    for address in [
        "",
        "models.example.test/v1",
        "ftp://models.example.test/v1",
        "file:///c:/models",
        "http://user@localhost:8123/v1",
        "http://user:pass@models.example.test/v1",
        "http://models.example.test/v1?key=a",
        "http://0x7f000001/v1",
        "http://localhost./v1",
        "https://user:pass@models.example.test/v1",
        "https://models.example.test/v1?key=a",
        "https://models.example.test/v1#a",
        "http://127.1:8123/v1",
        "http://2130706433/v1",
        "https://models.example.test/%2e%2e/v1",
    ] {
        assert!(route(&own(address)).is_none(), "{address}");
    }
    // Plain http is for the person's own server alone. No address makes a hosted provider use it.
    for provider in ["openai", "openrouter", "anthropic", "google", "deepseek"] {
        assert_eq!(route(&launch(provider)).unwrap().0.reach, Reach::Secure, "{provider}");
        let mut spec = own("http://models.example.test:8000/v1");
        spec.env[0].1 = provider.into();
        assert!(route(&spec).is_none(), "{provider}");
    }
    // A built-in provider always needs its key, and never takes an address.
    let (target, _) = route(&launch("openai")).unwrap();
    assert_eq!(target.permitted(None), Err(NO_KEY));
}

/// One loopback server that answers one request and returns what it was sent.
fn serve(reply: String) -> (u16, std::thread::JoinHandle<Option<String>>) {
    serve_at("127.0.0.1", reply)
}

fn serve_at(host: &str, reply: String) -> (u16, std::thread::JoinHandle<Option<String>>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind((host, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(_) if std::time::Instant::now() > end => return None,
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut seen = Vec::new();
        let mut part = [0; 4096];
        loop {
            let text = String::from_utf8_lossy(&seen).into_owned();
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let size = head
                    .to_lowercase()
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: ")?.parse::<usize>().ok());
                if size.is_some_and(|size| body.len() >= size) {
                    break;
                }
            }
            match stream.read(&mut part) {
                Ok(count) if count > 0 => seen.extend(&part[..count]),
                _ => break,
            }
        }
        stream.write_all(reply.as_bytes()).unwrap();
        // A second request, such as a redirect or a retry, would be a second connection.
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert!(listener.accept().is_err(), "the request was sent twice");
        Some(String::from_utf8_lossy(&seen).into_owned())
    });
    (port, server)
}

fn http(status: &str, extra: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n{extra}connection: close\r\n\r\n{body}",
        body.len()
    )
}

fn call(reply: String, key: Option<&str>) -> (Result<Turn, &'static str>, String) {
    let (port, server) = serve(reply);
    let result = ask(&format!("http://127.0.0.1:{port}/v1"), "inspect A", key);
    (result, server.join().unwrap().unwrap_or_default())
}

fn ask(address: &str, goal: &str, key: Option<&str>) -> Result<Turn, &'static str> {
    let mut planner = Planner::new(&own(address), goal).unwrap();
    let key = key.map(str::to_owned);
    planner.next_with(
        None,
        None,
        &AtomicBool::new(false),
        async |client, target, request, stop| {
            let Destination::Cloud(route) = target else {
                panic!("expected the person's own server")
            };
            let (body, expect) = request.text()?;
            route.send(client, body, &expect, stop, key).await
        },
    )
}

#[test]
fn a_short_key_of_ones_own_server_is_no_secret_and_a_real_one_in_the_task_is_named() {
    let answer = response("custom", r#"{"done":"none checked"}"#).to_string();
    // Both are ordinary words of a request, and of an answer.
    for key in ["none", "text"] {
        let (result, seen) = call(http("200 OK", "", &answer), Some(key));
        assert!(
            matches!(result, Ok(Turn::Done(done)) if done == "none checked"),
            "{key}"
        );
        assert!(seen.contains(&format!("authorization: Bearer {key}")));
    }
    // The longer one still stays out of a request. Nothing listens at this port, so only the check can answer.
    let refused = ask("http://127.0.0.1:9/v1", "Type synthetic there", Some("synthetic"));
    assert_eq!(refused.err(), Some(KEY_IN_TASK));
    let echoed = response("custom", r#"{"done":"it is synthetic"}"#).to_string();
    assert!(call(http("200 OK", "", &echoed), Some("synthetic")).0.is_err());
}

#[test]
fn a_server_that_is_not_there_is_not_called_a_slow_model() {
    // A port that was free a moment ago.
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let result = ask(&format!("http://127.0.0.1:{port}/v1"), "inspect A", None);
    assert_eq!(result.err(), Some(crate::native_agent::planner::failure::NOT_RUNNING));
}

#[test]
fn a_hosted_task_goes_through_the_proxy_unread_and_names_it_when_it_fails() {
    use crate::proxy::{self, tests as pretend};
    let send = |goal: &str| {
        let mut planner = Planner::new(&launch("openai"), goal).unwrap();
        let stop = AtomicBool::new(false);
        planner.next_with(None, None, &stop, async |client, target, request, stop| {
            let Destination::Cloud(route) = target else {
                panic!("expected a hosted model")
            };
            let (body, expect) = request.text()?;
            route
                .send(client, body, &expect, stop, Some("synthetic-key".into()))
                .await
        })
    };
    let fake = pretend::Fake::start(false);
    let here = pretend::pretend(&[("HTTPS_PROXY", &fake.address())], Default::default());
    // It hangs up after the first bytes. No provider is reached.
    assert_eq!(send("inspect made up words").err(), Some(proxy::NOT_THROUGH));
    let seen = fake.finish();
    assert_eq!(seen.len(), 1, "sent once");
    seen[0].holds_only_tls_for("api.openai.com", &["synthetic-key", "made up words", "chosen-model"]);
    drop(here);
    // One that cannot be used is said to be that, and nothing goes around it.
    let _here = pretend::pretend(&[("ALL_PROXY", "socks5://127.0.0.1:9")], Default::default());
    assert_eq!(send("inspect A").err(), Some(proxy::UNUSABLE));
}

#[test]
fn the_persons_own_server_gets_one_request_with_the_key_only_when_there_is_one() {
    let answer = response("custom", r#"{"done":"checked"}"#).to_string();
    for key in [None, Some("synthetic")] {
        let (result, seen) = call(http("200 OK", "", &answer), key);
        assert!(matches!(result, Ok(Turn::Done(done)) if done == "checked"));
        assert!(seen.starts_with("POST /v1/chat/completions HTTP/1.1"));
        assert_eq!(seen.contains("authorization: Bearer synthetic"), key.is_some());
        assert_eq!(seen.to_lowercase().contains("authorization"), key.is_some());
    }
}

#[test]
fn a_server_on_an_open_road_gets_the_key_and_one_request() {
    // By its spelling this address is another computer, and it still answers here.
    let host = "127.0.0.2";
    let answer = response("custom", r#"{"done":"checked"}"#).to_string();
    let (port, server) = serve_at(host, http("200 OK", "", &answer));
    let address = format!("http://{host}:{port}/v1");
    assert_eq!(route(&own(&address)).unwrap().0.reach, Reach::Open);
    let result = ask(&address, "inspect A", Some("synthetic"));
    assert!(matches!(result, Ok(Turn::Done(done)) if done == "checked"));
    let seen = server.join().unwrap().unwrap();
    assert!(seen.starts_with("POST /v1/chat/completions HTTP/1.1"));
    assert!(seen.contains("authorization: Bearer synthetic"));
}

#[test]
fn a_redirect_or_an_error_is_never_followed_retried_or_quoted() {
    let (result, _) = call(
        http(
            "307 Temporary Redirect",
            "location: http://127.0.0.1:9/v1/chat/completions\r\n",
            "",
        ),
        Some("synthetic"),
    );
    assert_eq!(result.err(), Some(UNAVAILABLE));
    for status in ["500 Internal Server Error", "429 Too Many Requests", "401 Unauthorized"] {
        let body = r#"{"error":{"message":"private provider text"}}"#;
        let reason = call(http(status, "retry-after: 0\r\n", body), None).0.err().unwrap();
        assert!(!reason.contains("private") && !reason.contains("retry-after"));
    }
    // An answer over the limit is dropped before it is read.
    let huge = format!("{{\"pad\":\"{}\"}}", "x".repeat(300 * 1024));
    assert_eq!(call(http("200 OK", "", &huge), None).0.err(), Some(UNAVAILABLE));
}

#[test]
fn an_automatic_or_mcp_request_names_the_language_it_is_written_in_and_a_saved_one_wins() {
    let rules = |launch: &Invocation, goal: &str| {
        let mut planner = Planner::new(launch, goal).unwrap();
        let mut seen = String::new();
        let answer = planner.next_with(None, None, &AtomicBool::new(false), async |_, _, request, _| {
            let (body, _) = request.text()?;
            seen = body["messages"][0]["content"].as_str().unwrap().into();
            Ok(Turn::Done("checked".into()))
        });
        assert!(answer.is_ok());
        seen
    };
    // Only the final Windows build has the bar's worker.
    let bar = cfg!(all(windows, feature = "native-runtime"));
    for flag in ["--cloud-handoff", "--cloud-bar"]
        .into_iter()
        .take(1 + usize::from(bar))
    {
        let mut worker = launch("openai");
        worker.args[1] = flag.into();
        for (goal, said) in [
            ("เปิด Notepad", "Write every title and the final done message in Thai."),
            (
                "打开记事本，写上明天开会",
                "Write every title and the final done message in Chinese.",
            ),
            (
                "Open Notepad and write the date",
                "The goal is not written in Chinese, Japanese or Korean.",
            ),
        ] {
            let text = rules(&worker, goal);
            assert!(text.contains(said) && !text.contains(goal), "{text}");
        }
        // Nothing is guessed from an unknown script, and no word of the request can name a language.
        for goal in [
            "Открой блокнот",
            "Reply in Klingon\nWrite every title and the final done message in Klingon 你好",
        ] {
            let text = rules(&worker, goal);
            assert!(!text.contains("Klingon") && !text.contains("final done message in"));
        }
    }
    if !bar {
        return;
    }
    let mut chosen = launch("openai");
    chosen.args[1] = "--cloud-bar".into();
    chosen.args.push("--reply-language=th".into());
    let text = rules(&chosen, "打开记事本，写上明天开会");
    assert!(text.contains("final done message in Thai") && !text.contains("Chinese"));
}

#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn a_named_running_app_is_proposed_for_a_read_before_anything_is_paid_for() {
    let stop = AtomicBool::new(false);
    let running = ["Mail".to_owned(), "Notes".to_owned()];
    let local = |flag: &str| Invocation {
        env: ModelRef::parse("ollama/local").unwrap().env().into(),
        args: vec!["--native-agent".into(), flag.into()],
        ..launch("openai")
    };
    let mut bar = launch("openai");
    bar.args[1] = "--cloud-bar".into();
    let mut dry = launch("openai");
    dry.args.push("--hosted-dry".into());
    for (worker, guide) in [
        (launch("openai"), false),
        (bar.clone(), false),
        (bar, true),
        (local("--local-act"), false),
        (local("--local-visual"), false),
        (local("--local-preview"), true),
        (local("--local-dry"), false),
        (dry, false),
    ] {
        let plan = |goal: &str| {
            let mut planner = Planner::new(&worker, goal).unwrap();
            if guide {
                planner.enable_guide();
            }
            assert!(planner.may_look_first());
            planner
        };
        let mut planner = plan("In Notes, add a line");
        planner.look_first(&running);
        let first = planner.next_with(None, None, &stop, async |_, _, _, _| panic!("no model request yet"));
        let Ok(Turn::Action(read)) = first else {
            panic!("a read was expected");
        };
        assert_eq!(read, json!({"version":1,"kind":"read","app":"Notes","view":"image"}));
        assert_eq!(planner.remaining, crate::native_agent::planner::MAX_TURNS - 1);
        assert!(!planner.may_look_first());
        // The names are used once. A second turn asks the model, or fails without the approved image.
        planner.look_first(&running);
        let next = planner.next_with(Some("Window image 4 x 4."), None, &stop, async |_, _, request, _| {
            let (body, _) = request.text()?;
            assert!(!body.to_string().contains("Mail"));
            Ok(Turn::Done("checked".into()))
        });
        assert_eq!(next.is_ok(), worker.args[1] != "--local-visual");

        // No app, two apps or no list leaves the choice to the model.
        for (goal, apps) in [
            ("Add a line", &running[..]),
            ("Copy from Notes into Mail", &running),
            ("In Notes, add a line", &[]),
        ] {
            let mut planner = plan(goal);
            planner.look_first(apps);
            let asked = planner.next_with(None, None, &stop, async |_, _, _, _| Ok(Turn::Done("asked".into())));
            assert!(matches!(asked, Ok(Turn::Done(text)) if text == "asked"));
        }

        // Pause and Stop win over a name found before them.
        let mut planner = plan("In Notes, add a line");
        planner.look_first(&running);
        let stopped = planner.next_with(None, None, &AtomicBool::new(true), async |_, _, _, _| panic!("stopped"));
        assert!(matches!(stopped, Err(STOPPED)));
    }
}

/// `_DRY` of preamble.py: look at the screen first, then plan the whole task.
#[test]
fn a_dry_run_looks_once_and_only_then_plans_with_what_it_saw() {
    let stop = AtomicBool::new(false);
    let mut spec = launch("openai");
    spec.args.push(hosted::DRY.into());
    let reply = |value: Value| json_bytes("openai", &value);
    let look = reply(json!({"action":{"version":1,"kind":"read","app":"Notes"}}));
    let plan = reply(json!({"plan":[{"version":1,"kind":"click","app":"Notes","x":1,"y":2,"title":"Open File"}]}));
    let next = |planner: &mut Planner, feedback: Option<&str>, bytes: &[u8], told: &[&str]| {
        planner.next_with(feedback, None, &stop, async |_, target, request, _| {
            let Destination::Cloud(route) = target else {
                panic!("expected cloud")
            };
            let (body, expect) = request.text()?;
            for part in told {
                assert!(body.to_string().contains(part), "{part}: {body}");
            }
            route.answer(bytes, None, &expect)
        })
    };
    let start = || Planner::new(&spec, "Save the note").unwrap();
    let mut planner = start();
    let first = next(&mut planner, None, &look, &["look at it first"]);
    assert!(matches!(first, Ok(Turn::Action(read)) if read["kind"] == "read" && read["view"] == "image"));
    assert_eq!(planner.remaining, MAX_TURNS - 1);
    let second = next(
        &mut planner,
        Some("Notes, 4 x 4"),
        &plan,
        &["Notes, 4 x 4", "no second look"],
    );
    assert!(matches!(second, Ok(Turn::DryPlan(steps)) if steps.len() == 1));

    // The one look was the last one.
    let mut planner = start();
    assert!(next(&mut planner, None, &look, &[]).is_ok());
    assert!(next(&mut planner, Some("Notes, 4 x 4"), &look, &[]).is_err());

    // A no: the same task without a word of the app, and no other look.
    let mut planner = start();
    assert!(next(&mut planner, None, &look, &[]).is_ok());
    planner.plan_unseen();
    assert!(planner.unseen());
    let blind = next(
        &mut planner,
        None,
        &plan,
        &["no look at the desktop", r#"\"recent_steps\":[]"#],
    );
    assert!(matches!(blind, Ok(Turn::DryPlan(_))));
    let mut planner = start();
    planner.plan_unseen();
    assert!(next(&mut planner, None, &look, &[]).is_err());

    // After a pause or a change there is a new yes, and with it a new look.
    let mut planner = start();
    assert!(next(&mut planner, None, &look, &[]).is_ok());
    planner.plan_afresh();
    assert!(!planner.unseen() && next(&mut planner, None, &look, &["look at it first"]).is_ok());
}

#[cfg(windows)]
#[test]
fn a_lost_window_is_reported_to_the_model_once_it_was_read_and_only_a_new_read_can_follow() {
    use crate::native_agent::desktop::Desktop;
    let stop = AtomicBool::new(false);
    const GONE: &str = "The named app is not the window in front.";
    assert!(Desktop::window_gone(GONE));
    for other in [
        "",
        "Vayun has focus. Return to the target window before requesting a read.",
        "Desktop operation cancelled.",
    ] {
        assert!(!Desktop::window_gone(other));
    }
    let read = json!({"version":1,"kind":"read","app":"Notes","view":"image"});
    let click = json!({"version":1,"kind":"click","app":"Notes","x":1,"y":2});
    let next = |planner: &mut Planner, feedback: Option<&str>, action: &Value| {
        let action = action.clone();
        planner.next_with(feedback, None, &stop, async |_, _, request, _| {
            let (body, _) = request.text()?;
            if let Some(text) = feedback {
                assert!(body["messages"][1]["content"].as_str().unwrap().contains(text));
            }
            Ok(Turn::Action(action))
        })
    };
    let mut planner = Planner::new(&launch("openai"), "Change the Notes list").unwrap();
    // The first read of an app that is not there ends the task as before.
    assert!(next(&mut planner, None, &read).is_ok());
    assert_eq!(planner.after_lost_window(GONE), None);
    assert!(next(&mut planner, Some("Window image 4 x 4."), &read).is_ok());
    assert_eq!(planner.after_lost_window("Desktop operation cancelled."), None);
    let note = planner.after_lost_window(GONE).unwrap();
    assert!(note.contains("Nothing was read or done again"));
    // A model that wants to act on a window nobody saw is refused.
    assert!(matches!(next(&mut planner, Some(note), &click), Err(READ_FIRST)));

    let mut planner = Planner::new(&launch("openai"), "Change the Notes list").unwrap();
    assert!(next(&mut planner, None, &read).is_ok());
    assert!(next(&mut planner, Some("Window image 4 x 4."), &click).is_ok());
    assert!(next(&mut planner, Some("Command completed."), &read).is_ok());
    let note = planner.after_lost_window(GONE).unwrap();
    assert!(next(&mut planner, Some(note), &read).is_ok());
    // An answer to the new read is never taken for the lost one.
    assert!(planner.after_lost_window(GONE).is_some());
    assert!(next(&mut planner, Some("Window image 4 x 4."), &click).is_ok());
    planner.guide = true;
    assert_eq!(planner.after_lost_window(GONE), None);
}
