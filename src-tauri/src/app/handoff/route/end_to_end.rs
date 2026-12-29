//! From the bar or another agent through the selector, the Agent and a real
//! worker to its first question. Nothing is allowed here, so no model, key,
//! window, picture or input is reached.
use super::*;
use crate::agent::Agent;
use crate::language::Language;
use crate::model_ref::ModelRef;
use serde_json::json;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

type Vars = &'static [(&'static str, &'static str)];

struct App {
    agent: Agent,
    events: mpsc::Receiver<Value>,
    saved: Arc<Mutex<Settings>>,
}

fn app(saved: Settings, vars: Vars) -> App {
    let (tx, events) = mpsc::channel();
    let saved = Arc::new(Mutex::new(saved));
    let choose = |pick: fn(&Ask<'_>) -> Route| {
        let saved = saved.clone();
        move |command: &Value, pending: Option<&str>| {
            let ask = Ask {
                dir: Path::new("absent-test-runtime"),
                saved: &saved.lock().unwrap(),
                command,
                pending,
                fake: false,
                voiced: false,
                var: &|name| {
                    vars.iter()
                        .find(|(key, _)| *key == name)
                        .map(|(_, value)| OsString::from(*value))
                },
            };
            super::choose(&ask, pick)
        }
    };
    let (person, client) = (choose(bar), choose(handoff));
    let sink = Arc::new(move |line: String| {
        let _ = tx.send(serde_json::from_str(&line).unwrap());
    });
    let agent = Agent::new(|| panic!("no process in this build"), sink)
        .with_overlay_route(person)
        .with_handoff_route(move |command| client(command, None));
    App { agent, events, saved }
}

impl App {
    /// The question a task waits with, or the reason why it has none.
    fn answer(&self, task: &str) -> Result<Value, String> {
        loop {
            let event = self.events.recv_timeout(Duration::from_secs(20)).expect("an answer");
            assert_eq!(event["task"], task, "{event}");
            match event["type"].as_str().unwrap() {
                "confirm" => return Ok(event),
                "failed" => return Err(event["reason"].as_str().unwrap().to_owned()),
                "thinking" | "task_model" => {}
                _ => panic!("{event}"),
            }
        }
    }

    fn ask(&self, command: &Value) -> Result<Value, String> {
        self.agent.send(&command.to_string());
        self.answer(command["task"].as_str().unwrap())
    }

    fn decline(&self, question: &Value) {
        let task = question["task"].as_str().unwrap();
        self.agent
            .send(&json!({"dir":"command","type":"answer","task":task,"id":question["id"],"allow":false}).to_string());
        let ended = self.events.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_eq!((&ended["type"], self.agent.is_busy()), (&json!("stopped"), false));
    }
}

fn local(model: &str) -> Settings {
    Settings {
        model: ModelRef::parse(model).unwrap(),
        mcp_enabled: true,
        ..Settings::default()
    }
}

fn start(mode: &str, background: bool) -> Value {
    let mut command = json!({"dir":"command","type":"start","task":"t","mode":mode,
        "text":"What is open?","ui":["confirm_picture"]});
    if background {
        command["background"] = json!(true);
    }
    command
}

fn follow_up(task: &str) -> Value {
    json!({"dir":"command","type":"follow_up","task":task,"text":"And now?","ui":["confirm_picture"],
        "previous_request":"What is open?","previous_summary":"A list."})
}

const SEES: &str = "ollama/qwen3-vl:4b";
const READS: &str = "lmstudio/llama3.2";

/// What a model without pictures reads.
const NAMED: &str = "the names, values and places of its controls";

/// Each task a person can start in the bar with a model on this computer: the
/// settings, the mode, whether it is Background, and what the question says.
fn tasks() -> Vec<(Settings, &'static str, bool, &'static str)> {
    let private = |model| Settings {
        private_mode: true,
        private_app: Some("สมุดจด".into()),
        ..local(model)
    };
    let direct = Settings {
        background_input: true,
        ..local(SEES)
    };
    let private_direct = Settings {
        background_input: true,
        ..private(SEES)
    };
    vec![
        (local(SEES), "act", false, "window image"),
        (local(READS), "act", false, NAMED),
        (local(READS), "guide", false, NAMED),
        (local(SEES), "dry", false, "text"),
        (private(SEES), "act", false, "Private app “สมุดจด”"),
        (private(READS), "act", false, "Private app “สมุดจด”"),
        (private(READS), "guide", false, "Private app “สมุดจด”"),
        (private(READS), "dry", false, "text"),
        (local(SEES), "act", true, "one background window"),
        (direct.clone(), "act", false, "one background window"),
        (direct, "guide", false, NAMED),
        (local(READS), "act", true, NAMED),
        (local(READS), "act", true, "one background window"),
        (private(READS), "act", true, "only the selected app “สมุดจด”"),
        (private(SEES), "act", true, "only the selected app “สมุดจด”"),
        (private_direct, "act", false, "only the selected app “สมุดจด”"),
    ]
}

const CHAT: &str = "openai/offline-check";
const OWN: &str = "custom/offline-check";

/// The same for a model that runs elsewhere, also one of a server of the person's own, and what each question names.
fn hosted_tasks() -> Vec<(Settings, &'static str, bool, Vec<&'static str>)> {
    let private = |model| Settings {
        private_mode: true,
        private_app: Some("สมุดจด".into()),
        ..hosted(model)
    };
    let live = |task_model| Settings {
        task_model,
        ..hosted(CHAT)
    };
    const APP: &str = "only the selected app “สมุดจด”";
    const PICTURE: &str = "a picture of each window you approve";
    const ONE: &str = "in one background window";
    let direct = |settings| Settings {
        background_input: true,
        ..settings
    };
    let mut all = Vec::new();
    for model in [CHAT, OWN] {
        all.extend([
            (private(model), "act", false, vec![model, APP, PICTURE]),
            (
                private(model),
                "guide",
                false,
                vec![model, APP, "a picture of the window you approve"],
            ),
            (private(model), "dry", false, vec![model, APP, "one dry run"]),
            (private(model), "act", true, vec![model, APP, PICTURE, ONE]),
            (direct(private(model)), "act", false, vec![model, APP, PICTURE, ONE]),
            (hosted(model), "act", true, vec![model, PICTURE, ONE]),
            (direct(hosted(model)), "act", false, vec![model, PICTURE, ONE]),
        ]);
    }
    for (brain, name) in [
        (TaskModel::QwenOmni, "qwen-omni/"),
        (TaskModel::GeminiLive, "gemini-live/"),
    ] {
        all.extend([
            (live(brain), "act", true, vec![name, PICTURE, ONE]),
            (direct(live(brain)), "act", false, vec![name, PICTURE, ONE]),
        ]);
    }
    all
}

fn hosted(model: &str) -> Settings {
    Settings {
        // Only the server of the person's own has an address of its own, and it needs no key.
        custom_address: Some("http://127.0.0.1:9/v1".into()),
        ..local(model)
    }
}

#[test]
fn each_private_or_background_task_of_a_hosted_model_names_the_model_and_the_scope() {
    for (settings, mode, background, says) in hosted_tasks() {
        let app = app(settings, &[]);
        let first = app.ask(&start(mode, background)).unwrap();
        let question = first["question"].as_str().unwrap();
        for part in &says {
            assert!(question.contains(part), "{mode} {background} {part}: {question}");
        }
        assert!(!question.contains("previous request") && !question.contains("MCP"));
        app.decline(&first);
        // Nothing was done, so there is nothing to go on with.
        assert!(app.ask(&follow_up("t")).is_err());

        // Another agent's request gets the same scope, and nothing of the person's. A provider's key is looked up
        // before its question, so only the model that needs none gets there.
        if !background && app.saved.lock().unwrap().model.provider == "custom" {
            let mut request = start(mode, false);
            request["notes"] = json!({"สมุดจด":["private note"]});
            app.agent.send_remote(&request.to_string());
            let asked = app.answer("t").unwrap();
            let question = asked["question"].as_str().unwrap();
            for part in says.iter().chain(&["MCP task", "The requesting MCP client receives"]) {
                assert!(question.contains(part), "{mode} {part}: {question}");
            }
            assert!(!question.contains("note") && !question.contains("previous request"));
            app.decline(&asked);
        }
    }
}

#[test]
fn each_local_task_reaches_its_own_question_and_goes_on_after_another_one() {
    for (settings, mode, background, says) in tasks() {
        for language in [Language::Auto, Language::Thai] {
            let app = app(
                Settings {
                    language,
                    // None of these has a say while nobody talks.
                    mic_on: true,
                    voice_on: Some(true),
                    voice_source: Some(VoiceSource::OpenAi),
                    voice_approvals: true,
                    early_start: true,
                    ..settings.clone()
                },
                &[],
            );
            let say = |mut command: Value| {
                if let Some(tag) = language.tag() {
                    command["language"] = json!(tag);
                }
                command
            };
            let first = app.ask(&say(start(mode, background))).unwrap();
            let question = first["question"].as_str().unwrap();
            assert!(question.contains(says), "{mode} {background}: {question}");
            assert!(!question.contains("previous request"));
            app.decline(&first);
            let mut choose = json!({"dir":"command","type":"set_mode","mode":mode});
            if background {
                choose["background"] = json!(true);
            }
            app.agent.send(&choose.to_string());
            let next = app.ask(&say(follow_up("t"))).unwrap();
            let again = next["question"].as_str().unwrap();
            assert!(again.contains("previous request and summary"), "{mode}: {again}");
            assert!(!says.contains("background") || again.contains(says), "{again}");
            assert_ne!(next["id"], first["id"]);
            app.decline(&next);
        }
    }
}

/// A running worker keeps what it was started with, so the switch has to end
/// it (`scope_epoch`). A new task is refused before it has any question.
#[test]
fn a_background_task_gets_a_reason_and_no_question_with_pixels_only() {
    let saved = |pixels_only| Settings {
        pixels_only,
        ..local(SEES)
    };
    let app = app(saved(false), &[]);
    app.decline(&app.ask(&start("act", true)).unwrap());
    *app.saved.lock().unwrap() = saved(true);
    assert_eq!(app.ask(&start("act", true)), Err(why::PIXELS_BACKGROUND.into()));
    app.agent.send_remote(&start("act", false).to_string());
    app.decline(&app.answer("t").unwrap());
    app.saved.lock().unwrap().background_input = true;
    assert_eq!(app.ask(&start("act", false)), Err(why::PIXELS_BACKGROUND.into()));
    app.agent.send_remote(&start("act", false).to_string());
    assert_eq!(app.answer("t"), Err(why::PIXELS_BACKGROUND.into()));
    app.saved.lock().unwrap().pixels_only = false;
    app.decline(&app.ask(&start("act", false)).unwrap());
}

#[test]
fn a_background_follow_up_needs_the_same_worker_its_mode_and_no_other_context() {
    let covered = || app(local(SEES), &[]);
    let background = json!({"dir":"command","type":"set_mode","mode":"act","background":true}).to_string();
    // Without a finished task there is nothing to go on with.
    let fresh = covered();
    fresh.agent.send(&background);
    assert!(fresh.ask(&follow_up("t")).is_err());
    for change in ["task", "mode", "model", "scope", "direct"] {
        let app = covered();
        app.decline(&app.ask(&start("act", true)).unwrap());
        let mut next = follow_up("t");
        let mut choose = background.clone();
        match change {
            "task" => next["task"] = json!("other"),
            "mode" => choose = json!({"dir":"command","type":"set_mode","mode":"act"}).to_string(),
            "model" => app.saved.lock().unwrap().model = ModelRef::parse("lmstudio/qwen3-vl:4b").unwrap(),
            "scope" => {
                let mut saved = app.saved.lock().unwrap();
                saved.private_mode = true;
                saved.private_app = Some("Notes".into());
            }
            _ => app.saved.lock().unwrap().background_input = true,
        }
        app.agent.send(&choose);
        let answer = app.ask(&next);
        // Direct input is the same worker with the same question.
        assert_eq!(answer.is_ok(), change == "direct", "{change}");
    }
}

/// As `OneApp.notes_for` and `app_notes.notes_for`: the picked app's notes in Private mode, whatever the request names,
/// and elsewhere those of the apps it names. The first question counts them, and shows none.
#[test]
fn the_notes_of_the_apps_go_along_in_every_mode_and_are_counted_first() {
    let notes = json!({"Mail":["private a", "private b"], "สมุดจด":["private c"], "Safari":["private d"]});
    let hosted = hosted_tasks()
        .into_iter()
        .map(|(settings, mode, background, _)| (settings, mode, background));
    let local = tasks()
        .into_iter()
        .map(|(settings, mode, background, _)| (settings, mode, background));
    for (settings, mode, background) in local.chain(hosted) {
        let private = settings.private_mode;
        let app = app(settings, &[]);
        for (text, front, named) in [
            ("Compare this with mail", None, true),
            ("What is open?", Some("Mail"), true),
            ("What is open?", None, false),
        ] {
            let expected = match (private, named) {
                (true, _) => Some("Include 1 saved app note(s) for the selected app “สมุดจด” "),
                (false, true) => Some("Include 2 saved app note(s) for apps named in this request or in front "),
                (false, false) => None,
            };
            let with_notes = |mut command: Value| {
                command["text"] = json!(text);
                command["notes"] = notes.clone();
                if let Some(front) = front {
                    command["front_app"] = json!(front);
                }
                command
            };
            let check = |asked: &Value| {
                let question = asked["question"].as_str().unwrap();
                match expected {
                    Some(count) => assert!(question.contains(count), "{mode} {background}: {question}"),
                    None => assert!(!question.contains("note(s)"), "{mode} {background}: {question}"),
                }
                assert!(!question.contains("private "), "{question}");
            };
            let first = app.ask(&with_notes(start(mode, background))).unwrap();
            check(&first);
            app.decline(&first);
            let mut choose = json!({"dir":"command","type":"set_mode","mode":mode});
            if background {
                choose["background"] = json!(true);
            }
            app.agent.send(&choose.to_string());
            let mut next = with_notes(follow_up("t"));
            next["previous_request"] = json!(text);
            next["previous_summary"] = json!("Stopped");
            let next = app.ask(&next).unwrap();
            check(&next);
            app.decline(&next);
        }
    }
}

#[test]
fn a_task_of_another_agent_reaches_a_question_on_this_computer_or_a_reason() {
    let direct = |model| Settings {
        background_input: true,
        ..local(model)
    };
    let private = Settings {
        private_mode: true,
        private_app: Some("Notes".into()),
        ..local(READS)
    };
    let private_direct = Settings {
        private_mode: true,
        private_app: Some("Notes".into()),
        ..direct(SEES)
    };
    let unpicked = Settings {
        private_app: None,
        ..private.clone()
    };
    for (settings, mode, says) in [
        (local(SEES), "act", Ok("foreground image")),
        (local(READS), "act", Ok("MCP")),
        (local(READS), "guide", Ok("MCP")),
        (local(READS), "dry", Ok("MCP")),
        (direct(SEES), "act", Ok("one background window")),
        (direct(READS), "act", Ok(NAMED)),
        (private.clone(), "dry", Ok("only the selected app “Notes”")),
        (private.clone(), "act", Ok("the selected Private app “Notes”")),
        (private, "guide", Ok("the selected Private app “Notes”")),
        (private_direct, "act", Ok("only the selected app “Notes”")),
        (unpicked, "act", Err(why::NO_PRIVATE_APP)),
    ] {
        let app = app(settings, &[]);
        let mut request = start(mode, false);
        // Core adds these before the worker is known.
        request["notes"] = json!({"Mail":["private note"]});
        app.agent.send_remote(&request.to_string());
        match (app.answer("t"), says) {
            (Ok(asked), Ok(says)) => {
                let question = asked["question"].as_str().unwrap();
                assert!(question.contains(says), "{mode}: {question}");
                assert!(!question.contains("note"), "{question}");
                app.decline(&asked);
            }
            (Err(reason), Err(expected)) => assert_eq!(reason, expected),
            (answer, _) => panic!("{mode}: {answer:?}"),
        }
    }
}

/// No key is stored where the tests run, so each of these ends with the worker's own reason and not the selector's.
#[test]
fn a_realtime_task_of_another_agent_reaches_a_worker_that_looks_for_the_key_first() {
    for (task_model, name) in [
        (TaskModel::QwenOmni, "qwen-omni/"),
        (TaskModel::GeminiLive, "gemini-live/"),
    ] {
        for (mode, background_input) in [("act", false), ("act", true), ("guide", false), ("dry", false)] {
            let settings = Settings {
                task_model,
                background_input,
                ..hosted(CHAT)
            };
            let app = app(settings, &[]);
            app.agent.send_remote(&start(mode, false).to_string());
            match app.answer("t") {
                Ok(asked) => {
                    assert!(asked["question"].as_str().unwrap().contains(name), "{asked}");
                    app.decline(&asked);
                }
                Err(reason) => assert_eq!(reason, "The selected cloud model needs an API key.", "{mode}"),
            }
        }
    }
}

#[test]
fn a_new_model_or_mode_takes_the_conversation_over_after_its_own_question() {
    let hosted = "openai/offline-check";
    for (before, mode, after, next) in [
        (READS, "dry", READS, "guide"),
        (READS, "guide", READS, "act"),
        (READS, "act", SEES, "act"),
        (SEES, "act", hosted, "act"),
        (hosted, "act", hosted, "guide"),
        (hosted, "act", READS, "dry"),
    ] {
        // `extra` is a word that the page adds to the turn it goes on from.
        let go_on = |extra: &str| {
            let app = app(local(before), &[]);
            let first = app.ask(&start(mode, false)).unwrap();
            let launch = pick_worker(&app, mode);
            app.decline(&first);
            app.saved.lock().unwrap().model = ModelRef::parse(after).unwrap();
            native_agent::conversation::finished(&launch, "t", mode, "What is open?", "A list.");
            app.agent
                .send(&json!({"dir":"command","type":"set_mode","mode":next}).to_string());
            let mut command = follow_up("t");
            command["previous_summary"] = json!(format!("A list.{extra}"));
            let answer = app.ask(&command);
            if let Ok(question) = &answer {
                app.decline(question);
            }
            answer
        };
        // Any other test that starts a worker takes what this process keeps.
        let asked = (0..50).find_map(|_| go_on("").ok()).expect("a question");
        let question = asked["question"].as_str().unwrap();
        assert!(question.contains("previous request"), "{before} {next}: {question}");
        assert_eq!(question.contains(&format!("went to {before}")), before != after, "{question}");
        assert!(go_on(" Allowed.").is_err());
    }
}

/// `follow_up`, as the page asks after a stop: the task has an id of its own and names the stopped one.
fn after_stop(task: &str, stopped: &str) -> Value {
    let mut command = follow_up(task);
    command["previous_task"] = json!(stopped);
    command["previous_summary"] = json!("Stopped");
    command
}

fn select_mode(app: &App, mode: &str, background: bool) {
    let mut command = json!({"dir":"command","type":"set_mode","mode":mode});
    if background {
        command["background"] = json!(true);
    }
    app.agent.send(&command.to_string());
}

#[test]
fn every_task_of_the_bar_goes_on_after_a_stop_under_a_new_id() {
    let every = tasks()
        .into_iter()
        .map(|(settings, mode, background, _)| (settings, mode, background));
    let elsewhere = hosted_tasks()
        .into_iter()
        .map(|(settings, mode, background, _)| (settings, mode, background))
        .chain(["act", "guide", "dry"].map(|mode| (hosted(CHAT), mode, false)));
    let realtime = Settings {
        task_model: TaskModel::QwenOmni,
        ..hosted(CHAT)
    };
    for (settings, mode, background) in every.chain(elsewhere).chain([(realtime, "act", false)]) {
        let what = format!("{} {mode} {background} {}", settings.model.model, settings.private_mode);
        // Any other test that starts a worker takes what this process keeps for the ones in front.
        let asked = (0..50).find_map(|_| {
            let app = app(settings.clone(), &[]);
            app.ask(&start(mode, background)).unwrap();
            app.agent.send(r#"{"dir":"command","type":"stop","task":"t"}"#);
            assert_eq!(
                app.events.recv_timeout(Duration::from_secs(20)).unwrap()["type"],
                "stopped"
            );
            select_mode(&app, mode, background);
            // The old id is gone, and another one is not the stopped task's.
            let question = app.ask(&after_stop("u", "t")).ok()?;
            app.decline(&question);
            Some(question)
        });
        let question = asked.unwrap_or_else(|| panic!("{what}"));
        let question = question["question"].as_str().unwrap();
        assert!(question.contains("previous request"), "{what}: {question}");
    }
}

#[test]
fn a_new_id_goes_on_from_the_stopped_task_only_if_it_names_that_one() {
    for settings in [local(READS), hosted(CHAT)] {
        for wrong in [None, Some("other"), Some("u")] {
            let app = app(settings.clone(), &[]);
            app.ask(&start("act", false)).unwrap();
            app.agent.send(r#"{"dir":"command","type":"stop","task":"t"}"#);
            assert_eq!(
                app.events.recv_timeout(Duration::from_secs(20)).unwrap()["type"],
                "stopped"
            );
            select_mode(&app, "act", false);
            let mut command = after_stop("u", "t");
            match wrong {
                Some(name) => command["previous_task"] = json!(name),
                None => drop(command.as_object_mut().unwrap().remove("previous_task")),
            }
            assert!(app.ask(&command).is_err(), "{wrong:?}");
            assert!(!app.agent.is_busy());
        }
    }
}

#[test]
fn a_request_that_got_no_worker_can_be_followed_up_once_the_reason_is_settled() {
    let go_on = || {
        // A server of the person's own without an address.
        let app = app(local(OWN), &[]);
        let choose = |saved: &Settings, command: &Value, pending: Option<&str>| {
            bar_or_refusal(&Ask {
                dir: Path::new("absent-test-runtime"),
                saved,
                command,
                pending,
                fake: false,
                voiced: false,
                var: &|_| None,
            })
        };
        let reason = choose(&app.saved.lock().unwrap(), &start("act", false), None).unwrap_err();
        *app.saved.lock().unwrap() = local(READS);
        select_mode(&app, "act", false);
        let mut command = follow_up("t");
        command["previous_summary"] = json!(reason);
        let question = app.ask(&command).ok()?;
        app.decline(&question);
        Some(question)
    };
    let question = (0..50).find_map(|_| go_on()).expect("a question");
    let question = question["question"].as_str().unwrap();
    assert!(
        question.contains("previous request") && !question.contains("So far"),
        "{question}"
    );
}

fn pick_worker(app: &App, mode: &str) -> Invocation {
    bar(&Ask {
        dir: Path::new("absent-test-runtime"),
        saved: &app.saved.lock().unwrap(),
        command: &start(mode, false),
        pending: None,
        fake: false,
        voiced: false,
        var: &|_| None,
    })
    .unwrap()
}
