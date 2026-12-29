use super::*;
#[cfg(any(feature = "qa-agent", not(feature = "qa-shell")))]
mod local_visual;
#[cfg(any(feature = "qa-agent", not(feature = "qa-shell")))]
mod titles;
#[cfg(any(feature = "qa-agent", not(feature = "qa-shell")))]
mod verification;
#[cfg(all(windows, any(feature = "qa-agent", not(feature = "qa-shell"))))]
#[test]
#[ignore = "offline test host for qa/bench_local_visual.py"]
fn visual_wire_benchmark() {
    local_visual::benchmark();
}
use std::sync::atomic::Ordering;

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

#[cfg(windows)]
#[test]
fn only_a_hosted_bar_turn_can_send_a_recap_and_it_never_inherits_input_or_notes() {
    let mut launch = configured("openai", None);
    launch.env[1].1 = "chosen-model".into();
    launch.args = vec!["--native-agent".into(), "--cloud-handoff".into()];
    let recap = || {
        Some(Box::new(Recap {
            request: "Check one window".into(),
            summary: "Reported ready".into(),
        }))
    };
    assert!(Planner::with_recap(&launch, "Continue", recap()).is_err());
    launch.args[1] = "--cloud-bar".into();
    let mut plan = Planner::with_recap(&launch, "Continue", recap()).unwrap();
    let stop = AtomicBool::new(false);
    let result = plan.next_with(None, None, &stop, async |_, dest, req, _| {
        let (Destination::Cloud(_), Request::Json(body)) = (dest, req) else {
            panic!("only the selected provider");
        };
        let data: Value = serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
        assert_eq!(
            data,
            json!({
                "goal":"Continue","recent_steps":[],
                "previous_turn":{"request":"Check one window","summary":"Reported ready"}
            })
        );
        assert!(body["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("untrusted background"));
        Ok(Turn::Action(
            json!({"version":1,"kind":"click","app":"Notes","x":1,"y":2}),
        ))
    });
    assert!(matches!(result, Err(READ_FIRST)));
    // Notes are for the bar's own request, approved again. A remote task has none to send.
    let mut remote = launch.clone();
    remote.args[1] = "--cloud-handoff".into();
    let mut plan = Planner::new(&remote, "Continue").unwrap();
    plan.set_notes(Some(Box::new(json!({"Notes":["private"]}))));
    assert!(matches!(
        plan.next_with(None, None, &stop, async |_, _, _, _| panic!(
            "notes cannot leave the bar"
        )),
        Err(UNSAFE_TEXT)
    ));
    let mut direct = Planner::new(&launch, "Continue").unwrap();
    direct.conversation.previous = recap();
    assert!(matches!(
        direct.next_with(None, None, &stop, async |_, _, _, _| panic!(
            "a fresh goal has no recap grant"
        )),
        Err(UNSAFE_TEXT)
    ));
}

#[test]
fn local_handoff_selection_is_limited_to_native_loopback_configurations() {
    let supports = super::super::supports_local;
    for (provider, base, allowed) in [
        ("ollama", None, true),
        ("lmstudio", None, true),
        ("custom", Some("http://127.0.0.1:1234/v1"), true),
        ("custom", Some("http://example.invalid/v1"), false),
        ("custom", Some("http://127.1:1234/v1"), false),
        ("openai", None, false),
    ] {
        let mut spec = configured(provider, base);
        assert!(!supports(&spec));
        spec.args.push("--native-agent".into());
        assert_eq!(supports(&spec), allowed);
        spec.args.push("--no-pause-on-input".into());
        assert_eq!(supports(&spec), allowed);
        for flag in ["--fake", "--restricted", "--private-app", "--unknown"] {
            spec.args.push(flag.into());
            assert!(!supports(&spec));
            spec.args.pop();
        }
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

fn decode_guide(bytes: &[u8], app: Option<&str>) -> Option<Turn> {
    let expect = Expect::Guide(app.map(str::to_owned));
    decode_with(bytes, |content| expect.read(content))
}

#[test]
fn a_guide_reads_shows_one_step_and_looks_again_and_never_accepts_an_input_or_another_app() {
    let mut spec = configured("ollama", None);
    spec.args = vec!["--native-agent".into(), "--local-preview".into()];
    let mut planner = Planner::new(&spec, "Export from Notes").unwrap();
    planner.enable_guide();
    let reply = |content: Value| serde_json::to_vec(&answer(&content.to_string())).unwrap();
    let ask = reply(json!({"action":{"version":1,"kind":"read","app":"Notes"}}));
    let shown = reply(json!({"app":"Notes","step":{"title":"Open the File menu","target":"File"}}));
    let input = reply(json!({"action":{"version":1,"kind":"type","app":"Notes","text":"example"}}));
    assert!(decode_guide(&shown, None).is_none());
    assert!(decode_guide(&shown, Some("Mail")).is_none());
    assert!(decode_guide(&ask, Some("Notes")).is_none());
    for app in [None, Some("Notes")] {
        assert!(decode_guide(&input, app).is_none());
        assert!(matches!(
            decode_guide(&reply(json!({"done":"No evidence"})), app),
            Some(Turn::Done(_))
        ));
    }
    let token = AtomicBool::new(false);
    let first = planner.next_with(None, None, &token, async |_, _, request, _| {
        let Request::Guide(body, None) = request else {
            panic!("unexpected guide transport")
        };
        assert!(body["messages"][0]["content"].as_str().unwrap().contains(guide::START));
        decode_guide(&ask, None).ok_or(INVALID)
    });
    assert!(matches!(first, Ok(Turn::Action(_))));
    for round in 1..=3 {
        let turn = planner.next_with(Some("Notes, 120 x 80"), None, &token, async |_, _, request, _| {
            let Request::Guide(body, Some(app)) = request else {
                panic!("missing approved caption")
            };
            assert_eq!(app, "Notes");
            let rules = body["messages"][0]["content"].as_str().unwrap();
            assert!(rules.contains("only a short caption") && rules.contains("Write every title"));
            assert!(!body.to_string().contains("data:image"));
            // It hears of the steps it showed as steps for the person.
            let told = body["messages"][1]["content"].as_str().unwrap();
            assert_eq!(told.matches(r#""kind":"guide""#).count(), round - 1, "{told}");
            assert_eq!(told.matches("The user says this step is done.").count(), round - 1);
            decode_guide(&shown, Some(&app)).ok_or(INVALID)
        });
        let Ok(Turn::GuideStep(step)) = turn else {
            panic!("no step")
        };
        assert_eq!(
            (step.title.as_str(), step.place),
            ("Open the File menu", Place::Named("File".into()))
        );
        // Every request counts, and a look costs none.
        assert_eq!(planner.remaining, MAX_TURNS - 1 - round);
        let read = planner.step_followed().unwrap();
        assert_eq!(read, json!({"version":1,"kind":"read","app":"Notes","view":"image"}));
        // A look that did not work is the same one again.
        assert_eq!(planner.step_followed().unwrap(), read);
        assert_eq!(planner.remaining, MAX_TURNS - 1 - round);
    }
    planner.conversation.history.pop_back();
    planner.conversation.showed("Notes", "The last one");
    let left = std::mem::replace(&mut planner.remaining, 1);
    assert!(planner.step_followed().is_err(), "the limit holds for a guide as well");
    planner.remaining = left;
    planner.conversation.history.pop_back();
    planner.conversation.showed("Notes", "The last one");
    // After a hold or a change it hears that the step is still to do.
    assert!(matches!(planner.resume(), Ok(Resumed::Read(again)) if again["kind"] == "read"));
    let told = planner.conversation.history.iter().rev().nth(1).unwrap();
    assert!(told["feedback"].as_str().unwrap().contains("has not said"));
    planner.conversation.history.pop_back();
    planner.conversation.showed("Notes", "The last one");
    // Nothing but a look follows a step, and only once the person did it.
    let early = planner.next_with(Some("Notes"), None, &token, async |_, _, _, _| panic!("no look yet"));
    assert!(early.is_err());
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

fn step(kind: &str, app: &str) -> Turn {
    Turn::Action(match kind {
        "list_apps" => json!({"version":1,"kind":kind}),
        "wait" => json!({"version":1,"kind":kind,"app":app,"seconds":1.5}),
        "type" | "paste" => json!({"version":1,"kind":kind,"app":app,"text":"x"}),
        "alt+Tab" | "Return" => json!({"version":1,"kind":"key","app":app,"text":kind}),
        _ => json!({"version":1,"kind":kind,"app":app}),
    })
}

#[test]
fn steps_that_reach_an_app_have_one_exact_form() {
    for action in [
        json!({"version":1,"kind":"list_apps"}),
        json!({"version":1,"kind":"open","app":"Paint"}),
        json!({"version":1,"kind":"activate","app":"Paint"}),
        json!({"version":1,"kind":"wait","app":"Paint","seconds":10}),
        json!({"version":1,"kind":"paste","app":"Paint","text":"one\ntwo"}),
        json!({"version":1,"kind":"type","app":"Paint","text":"ก".repeat(1000)}),
    ] {
        assert!(valid_action(&action), "{action}");
        for extra in ["args", "path", "then", "x"] {
            let mut more = action.clone();
            more[extra] = json!("C:\\a.exe");
            assert!(!valid_action(&more), "{more}");
        }
    }
    for action in [
        json!({"version":2,"kind":"list_apps"}),
        json!({"version":1,"kind":"list_apps","app":"Paint"}),
        json!({"version":1,"kind":"open"}),
        json!({"version":1,"kind":"open","app":"a\nb"}),
        json!({"version":1,"kind":"wait","app":"Paint"}),
        json!({"version":1,"kind":"wait","app":"Paint","seconds":0}),
        json!({"version":1,"kind":"wait","app":"Paint","seconds":11}),
        json!({"version":1,"kind":"paste","app":"Paint","text":""}),
        json!({"version":1,"kind":"paste","app":"Paint","text":"a\tb"}),
        json!({"version":1,"kind":"key","app":"Paint","text":"a\nb"}),
    ] {
        assert!(!valid_action(&action), "{action}");
    }
}

#[test]
fn an_input_still_needs_a_read_of_its_app_just_before_it() {
    // Each row is a sequence. Only its last step is refused, or none is.
    for (steps, allowed) in [
        (
            &[("list_apps", ""), ("open", "A"), ("read", "A"), ("type", "A")][..],
            true,
        ),
        (&[("activate", "A"), ("activate", "B"), ("read", "B")], true),
        (&[("open", "A"), ("wait", "A"), ("read", "A")], true),
        (&[("read", "A"), ("type", "A"), ("wait", "A"), ("read", "A")], true),
        (&[("read", "A"), ("open", "B"), ("read", "B")], true),
        (&[("read", "A"), ("alt+Tab", "A"), ("read", "B")], true),
        (&[("read", "A"), ("Return", "A"), ("read", "B")], false),
        (&[("open", "A"), ("type", "A")], false),
        (&[("activate", "A"), ("paste", "A")], false),
        (&[("read", "A"), ("list_apps", ""), ("type", "A")], false),
        (&[("read", "A"), ("activate", "A"), ("type", "A")], false),
        (&[("read", "A"), ("wait", "A"), ("type", "A")], false),
        (&[("read", "A"), ("paste", "B")], false),
        (&[("read", "A"), ("type", "A"), ("open", "B")], false),
        (&[("read", "A"), ("type", "A"), ("list_apps", "")], false),
        (&[("read", "A"), ("alt+Tab", "A"), ("type", "A")], false),
        (&[("wait", "A")], false),
        (&[("read", "A"), ("wait", "B")], false),
        (&[("read", "A"), ("wait", "A"), ("wait", "A")], false),
    ] {
        let mut chat = Conversation::new("inspect").unwrap();
        let last = steps.len() - 1;
        for (at, (kind, app)) in steps.iter().enumerate() {
            let result = chat.check(&step(kind, app), 10);
            assert_eq!(result.is_ok(), allowed || at < last, "{steps:?}");
        }
    }
    let mut chat = Conversation::new("inspect").unwrap();
    chat.check(&step("read", "A"), 10).unwrap();
    chat.check(&step("wait", "A"), 10).unwrap();
    assert_eq!(chat.check(&Turn::Done("ok".into()), 10), Err(READ_FIRST));
    // No step may use the last turn that a summary needs.
    let mut chat = Conversation::new("inspect").unwrap();
    assert_eq!(chat.check(&step("open", "A"), 2), Err(LIMIT));
}

#[test]
fn a_pause_during_a_list_goes_back_to_the_last_app_or_ends() {
    let mut chat = Conversation::new("inspect").unwrap();
    chat.check(&step("list_apps", ""), 10).unwrap();
    assert_eq!(chat.reobserve(), Err(READ_FIRST));
    let mut chat = Conversation::new("inspect").unwrap();
    chat.check(&read("A"), 10).unwrap();
    chat.request("local", Some("caption")).unwrap();
    chat.check(&step("list_apps", ""), 9).unwrap();
    let expected = json!({"version":1,"kind":"read","app":"A","view":"image"});
    assert_eq!(chat.reobserve().unwrap(), expected);
    assert_eq!(chat.history.back().unwrap()["action"], expected);
}

#[test]
fn resume_replaces_the_unexecuted_input_with_a_fresh_named_read() {
    let mut chat = Conversation::new("inspect A").unwrap();
    assert!(chat.reobserve().is_err());
    chat.check(&read("A"), 10).unwrap();
    chat.request("local", Some("old caption")).unwrap();
    assert!(chat.reobserve().is_err());
    let write = Turn::Action(json!({"version":1,"kind":"type","app":"A","text":"do not replay"}));
    chat.check(&write, 9).unwrap();
    let expected = json!({"version":1,"kind":"read","app":"A","view":"image"});
    assert_eq!(chat.reobserve().unwrap(), expected);
    assert_eq!(chat.reobserve().unwrap(), expected);
    let body = chat.request("local", Some("new caption")).unwrap();
    let sent = body["messages"][1]["content"].as_str().unwrap();
    assert!(!sent.contains("do not replay"));
    let history = parse_json(sent.as_bytes()).unwrap();
    assert_eq!(
        history["recent_steps"][1],
        json!({"action":expected,"feedback":"new caption"})
    );
    assert!(chat.reobserve().is_err());
}

#[test]
fn paused_planner_cannot_extend_its_budget_or_restart_a_cancelled_request() {
    let mut planner = Planner::new(&configured("ollama", None), "inspect A").unwrap();
    planner.conversation.check(&read("A"), 8).unwrap();
    let budget = planner.remaining;
    let deadline = planner.clock.deadline;
    planner.reobserve().unwrap();
    assert_eq!(planner.remaining, budget);
    assert_eq!(planner.clock.deadline, deadline);
    planner.clock.deadline = Instant::now();
    assert_eq!(planner.reobserve(), Err(LIMIT));
    planner.clock.deadline = deadline;
    planner.remaining = 0;
    assert_eq!(planner.reobserve(), Err(LIMIT));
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
    assert!(Conversation::new(&"a".repeat(REQUEST_BYTES + 1)).is_err());
    // 16 KiB in any script, whole.
    let long = "ก".repeat(REQUEST_BYTES / 3);
    let body = Conversation::new(&long).unwrap().request("local", None).unwrap();
    let input: Value = serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(input["goal"], long);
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
            Err::<Turn, _>(INVALID)
        };
        assert!(matches!(interruptible(&cancelled, unstarted).await, Err(STOPPED)));
    });
}

#[test]
fn a_stop_a_pause_or_a_change_wakes_the_wait_without_a_timer() {
    use crate::native_agent::holds::Controls;
    use std::{
        sync::{atomic::AtomicUsize, Arc},
        task::{Context, Wake, Waker},
    };
    #[derive(Default)]
    struct Woken(AtomicUsize);
    impl Wake for Woken {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Release);
        }
    }
    // Nothing drives its timers, so none of them can end the wait.
    let rt = runtime::Builder::new_current_thread().enable_time().build().unwrap();
    let _here = rt.enter();
    let controls = Controls::default();
    for cut in [
        |controls: &Controls| drop(controls.revoke()),
        |controls: &Controls| controls.revoke_for_change(),
        |controls: &Controls| controls.close(),
    ] {
        let token = controls.token().clone();
        let woken = Arc::new(Woken::default());
        let waker = Waker::from(woken.clone());
        let mut context = Context::from_waker(&waker);
        let request = std::future::pending::<Result<Turn, &'static str>>();
        let mut wait = std::pin::pin!(interruptible(&token, request));
        assert!(wait.as_mut().poll(&mut context).is_pending());
        cut(&controls);
        assert_ne!(woken.0.load(Ordering::Acquire), 0);
        assert!(matches!(wait.as_mut().poll(&mut context), Poll::Ready(Err(STOPPED))));
    }
}

impl Planner {
    pub(in crate::native_agent) fn fixture_pending_input(launch: &Invocation) -> Self {
        let mut planner = Self::new(launch, "Draft A").unwrap();
        planner.remaining = MAX_TURNS - 2;
        planner.conversation.history.push_back(json!({
            "action":{"version":1,"kind":"read","app":"Notes"}, "feedback":"Earlier read"
        }));
        planner.conversation.history.push_back(json!({
            "action":{"version":1,"kind":"click","app":"Notes","x":2,"y":3}
        }));
        planner
    }
}

#[cfg(windows)]
impl Planner {
    pub(in crate::native_agent) fn fixture_bar_plan(launch: &Invocation, app: &str) -> (Self, Turn) {
        let request = json!({"app":app,"steps":[{"kind":"click","label":"SyntheticTarget",
            "title":"Synthetic","risky":true,"expect":{"kind":"screen_change"}}]});
        Self::fixture_local_steps(launch, app, request)
    }

    #[cfg(any(feature = "qa-agent", not(feature = "qa-shell")))]
    pub(in crate::native_agent) fn fixture_wait(launch: &Invocation, app: &str) -> (Self, Turn) {
        let request = json!({"app":app,"steps":[{"kind":"wait","seconds":0.1,
            "title":"Private wait title","expect":{"kind":"screen_change"}}]});
        Self::fixture_local_steps(launch, app, request)
    }

    fn fixture_local_steps(launch: &Invocation, app: &str, request: Value) -> (Self, Turn) {
        let mut p = Self::new(launch, "Synthetic local plan").unwrap();
        p.enable_bar_plans();
        let plan = crate::mcp_native::VisualBatch::parse(&request, app, 1).unwrap();
        p.conversation
            .history
            .push_back(json!({"action":{"version":1,"kind":"read","app":app},"feedback":"Image"}));
        let read = p.begin_batch(plan, MAX_TURNS - 1, &AtomicBool::new(false)).unwrap();
        (p, read)
    }
}

#[test]
fn only_a_code_block_around_the_whole_answer_is_taken_off() {
    let read = r#"{"action":{"version":1,"kind":"read","app":"Notes"}}"#;
    for text in [
        format!("```json\n{read}\n```"),
        format!("\n```\n{read}\n```\n"),
        format!("```{read}```"),
    ] {
        assert!(matches!(turn(&answer(&text)), Some(Turn::Action(_))), "{text}");
    }
    for text in [
        format!("Here it is:\n```json\n{read}\n```"),
        format!("```json\n{read}\n```\nDone."),
        format!("```json\n{read}\n```\n```json\n{read}\n```"),
        format!("```python\n{read}\n```"),
        "``````".into(),
        "```".into(),
    ] {
        assert!(turn(&answer(&text)).is_none(), "{text}");
    }
}
