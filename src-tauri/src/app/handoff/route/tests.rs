//! Launch choices only. No worker starts, and no key, model or window is used.
use super::*;
use crate::language::Language;
use crate::model_ref::ModelRef;
use crate::settings::VoicePictures;
use serde_json::json;

const FREE: &str = "--no-pause-on-input";
const PICKED: &str = "--private-app";
const BAD_ADDRESS: &str =
    "Enter a working server address in Settings → Models, or set VAYUN_API_BASE. No action was sent.";
type Vars<'a> = &'a [(&'a str, &'a str)];
type Pick = fn(&Ask<'_>) -> Route;

fn saved(model: &str) -> Settings {
    Settings {
        model: ModelRef::parse(model).unwrap(),
        mcp_enabled: true,
        ..Settings::default()
    }
}

fn start(mode: &str) -> Value {
    json!({"dir":"command","type":"start","task":"t","mode":mode,"text":"What is open?","ui":["confirm_picture"]})
}

fn follow_up() -> Value {
    json!({"dir":"command","type":"follow_up","task":"t","text":"And now?","ui":["confirm_picture"],
        "previous_request":"What is open?","previous_summary":"A list."})
}

fn set_mode(mode: &str, background: bool) -> String {
    json!({"dir":"command","type":"set_mode","mode":mode,"background":background}).to_string()
}

/// The worker without the argument for numbers beside pictures, which has a test of its own.
fn pick(route: Pick, saved: &Settings, command: &Value, pending: Option<&str>, vars: Vars<'_>) -> Route {
    whole(route, saved, command, pending, vars).map(|mut launch| {
        launch.args.retain(|arg| arg != NUMBERS);
        launch
    })
}

fn whole(route: Pick, saved: &Settings, command: &Value, pending: Option<&str>, vars: Vars<'_>) -> Route {
    route(&Ask {
        dir: Path::new("app"),
        saved,
        command,
        pending,
        fake: false,
        voiced: false,
        var: &|name| {
            vars.iter()
                .chain(&[SEARCH_OFF])
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(*value))
        },
    })
}

/// The search on this PC is on without a variable and adds one argument. It has a test of its own.
const SEARCH_OFF: (&str, &str) = ("VAYUN_NATIVE_LOCATOR", "0");

/// The arguments without the ones for lists and for taking over, which have tests of their own.
fn args(route: Route) -> Vec<String> {
    let launch = route.expect("a worker");
    assert!(launch.program.as_os_str().is_empty(), "never a process");
    assert_eq!(launch.args[0], "--native-agent");
    let lists = launch.args.iter().filter(|arg| *arg == LISTS).count();
    assert!(lists <= 1 && !launch.args.iter().any(|arg| arg == "--hosted-pictures" && lists > 0));
    let apart = |arg: &&String| *arg != LISTS && *arg != TAKE_OVER;
    launch.args[1..].iter().filter(apart).cloned().collect()
}

const LISTS: &str = "--window-controls";
const TAKE_OVER: &str = "--may-take-over";
const NUMBERS: &str = "--picture-controls";

fn steps(ask: &Ask<'_>) -> Route {
    drive(
        ask,
        DriveCall {
            plain: true,
            live: false,
        },
    )
}

/// Every voice setting that says nothing about a typed or an MCP request.
fn idle_voice() -> Vec<Settings> {
    let base = saved("ollama/qwen3-vl:4b");
    let mut all = Vec::new();
    for source in [
        None,
        Some(VoiceSource::Dictation),
        Some(VoiceSource::OpenAi),
        Some(VoiceSource::Gemini),
        Some(VoiceSource::Qwen),
        Some(VoiceSource::OpenRouter),
    ] {
        for bits in 0..16 {
            all.push(Settings {
                voice_source: source,
                voice_on: Some(bits & 1 != 0),
                mic_on: bits & 2 != 0,
                voice_approvals: bits & 4 != 0,
                early_start: bits & 8 != 0,
                ..base.clone()
            });
        }
    }
    all
}

#[test]
fn idle_voice_settings_and_the_saved_mode_never_change_a_typed_task() {
    let quiet = saved("ollama/qwen3-vl:4b");
    for mode in ["act", "guide", "dry"] {
        let expected = args(pick(bar, &quiet, &start(mode), None, &[]));
        assert_eq!(
            expected,
            [match mode {
                "act" => "--local-visual",
                "guide" => "--local-preview",
                _ => "--local-dry",
            }]
        );
        for settings in idle_voice() {
            for other in [
                OverlayMode::Act,
                OverlayMode::Guide,
                OverlayMode::Dry,
                OverlayMode::Background,
            ] {
                let settings = Settings {
                    mode: other,
                    ..settings.clone()
                };
                assert_eq!(args(pick(bar, &settings, &start(mode), None, &[])), expected);
                let pending = set_mode(mode, false);
                assert_eq!(args(pick(bar, &settings, &follow_up(), Some(&pending), &[])), expected);
            }
        }
    }
}

#[test]
fn a_request_beside_a_conversation_is_checked_as_a_spoken_one() {
    let settings = saved("ollama/qwen3-vl:4b");
    for (mode, name) in [
        (OverlayMode::Act, "act"),
        (OverlayMode::Guide, "guide"),
        (OverlayMode::Dry, "dry"),
    ] {
        let command = start(name);
        let at = |voiced| Ask {
            dir: Path::new("app"),
            saved: &settings,
            command: &command,
            pending: None,
            fake: false,
            voiced,
            var: &|_| None,
        };
        for voiced in [false, true] {
            let checked = perhaps_spoken(&at(voiced), mode);
            assert_eq!((checked.mic_on, checked.voice_source.is_some()), (voiced, voiced));
        }
        assert_eq!(args(bar(&at(true))), args(bar(&at(false))), "and gets the same worker");
    }
}

#[test]
fn idle_voice_settings_never_change_a_task_from_another_agent() {
    let quiet = saved("ollama/qwen3-vl:4b");
    for settings in idle_voice() {
        for mode in ["act", "guide", "dry"] {
            let expected = args(pick(handoff, &quiet, &start(mode), None, &[]));
            assert_eq!(args(pick(handoff, &settings, &start(mode), None, &[])), expected);
        }
        assert!(args(pick(steps, &settings, &Value::Null, None, &[])).is_empty());
        for (private_mode, background_input) in [(true, false), (false, true)] {
            let settings = Settings {
                private_mode,
                private_app: Some("Notes".into()),
                background_input,
                ..settings.clone()
            };
            let chosen = args(pick(steps, &settings, &Value::Null, None, &[]));
            assert_eq!(chosen.iter().any(|arg| arg == "Notes"), private_mode);
        }
    }
}

#[test]
fn a_hosted_task_ignores_idle_voice_and_keeps_its_provider() {
    for settings in idle_voice() {
        let settings = Settings {
            model: ModelRef::parse("openai/offline-check").unwrap(),
            mode: OverlayMode::Guide,
            ..settings
        };
        for vars in [
            &[][..],
            &[("VAYUN_LOCAL_VISUAL_AGENT", "1")],
            &[("VAYUN_LOCAL_VISUAL_AGENT", "0")],
            &[("VAYUN_LOCAL_PREVIEW", "1")],
        ] {
            let launch = pick(bar, &settings, &start("act"), None, vars).unwrap();
            assert_eq!(launch.args, ["--native-agent", "--cloud-bar", "--hosted-pictures"]);
            assert_eq!(launch.env, settings.model.env());
        }
    }
}

#[test]
fn a_hosted_model_gets_window_pictures_unless_the_launcher_turns_them_off() {
    const NAME: &str = "VAYUN_HOSTED_PICTURES";
    let live = |task_model| Settings {
        task_model,
        ..saved("openai/offline-check")
    };
    let mut cases: Vec<(Pick, Settings)> = vec![(bar, live(TaskModel::GeminiLive)), (bar, live(TaskModel::QwenOmni))];
    for model in [
        "openai/offline-check",
        "openrouter/offline-check",
        "google/offline-check",
        "deepseek/offline-check",
        "anthropic/offline-check",
    ] {
        cases.extend([(bar as Pick, saved(model)), (handoff, saved(model))]);
    }
    for (take, settings) in cases {
        for mode in ["act", "guide", "dry"] {
            let marked = |vars: &[(&str, &str)]| {
                let args = args(pick(take, &settings, &start(mode), None, vars));
                args.iter().filter(|arg| *arg == "--hosted-pictures").count()
            };
            // The saved model decides. No variable is needed, and 1 changes nothing.
            assert_eq!(marked(&[]), 1, "{mode}");
            assert_eq!(marked(&[(NAME, "1")]), 1, "{mode}");
            for off in ["0", "", "true"] {
                assert_eq!(marked(&[(NAME, off)]), 0, "{mode} {off}");
            }
        }
    }
    // It adds nothing to a model on this PC, nor to a task in Private mode.
    let private = Settings {
        private_mode: true,
        private_app: Some("Notes".into()),
        ..saved("ollama/qwen3-vl:4b")
    };
    for settings in [saved("ollama/qwen3-vl:4b"), private] {
        for take in [bar as Pick, handoff] {
            let chosen = args(pick(take, &settings, &start("act"), None, &[(NAME, "1")]));
            assert!(!chosen.is_empty() && chosen.iter().all(|arg| arg != "--hosted-pictures"));
        }
    }
}

#[test]
fn a_task_that_does_not_pause_on_input_only_gains_a_marker() {
    let private = Settings {
        private_mode: true,
        private_app: Some("Notes".into()),
        ..saved("ollama/qwen3-vl:4b")
    };
    let covered = Settings {
        background_input: true,
        ..saved("ollama/qwen3-vl:4b")
    };
    let hosted = saved("openai/offline-check");
    let cases: Vec<(Pick, Settings, Value)> = vec![
        (bar, saved("ollama/qwen3-vl:4b"), start("act")),
        (bar, saved("ollama/llama3.2"), start("act")),
        (bar, saved("ollama/llama3.2"), start("guide")),
        (bar, saved("ollama/llama3.2"), start("dry")),
        (bar, private.clone(), start("act")),
        (bar, private.clone(), start("guide")),
        (bar, covered.clone(), start("act")),
        (bar, hosted.clone(), start("act")),
        (bar, hosted.clone(), start("guide")),
        (handoff, saved("ollama/qwen3-vl:4b"), start("act")),
        (handoff, saved("ollama/llama3.2"), start("guide")),
        (handoff, covered.clone(), start("act")),
        (handoff, hosted.clone(), start("act")),
        (handoff, hosted, start("dry")),
        (handoff, private.clone(), start("act")),
        (steps, saved("ollama/llama3.2"), Value::Null),
        (steps, private, Value::Null),
        (steps, covered, Value::Null),
    ];
    for (route, on, command) in cases {
        let expected = args(pick(route, &on, &command, None, &[]));
        assert!(!expected.iter().any(|arg| arg == FREE));
        let off = Settings {
            pause_on_input: false,
            ..on
        };
        let chosen = args(pick(route, &off, &command, None, &[]));
        assert_eq!(chosen[0], FREE);
        assert_eq!(chosen[1..], expected);
    }
}

/// The rule of `Gate.check`: never while input goes directly to controls. And
/// only for Background mode of the bar, whichever model runs it.
#[test]
fn only_background_mode_of_the_bar_may_ask_to_take_over() {
    let live = Settings {
        task_model: TaskModel::QwenOmni,
        ..saved("openai/offline-check")
    };
    let everyone = [saved("ollama/qwen3-vl:4b"), saved("ollama/llama3.2"), live]
        .into_iter()
        .chain(elsewhere());
    let act = set_mode("act", false);
    let behind = set_mode("act", true);
    for on in everyone {
        for (private_mode, pause_on_input) in [(false, true), (false, false), (true, true)] {
            let beside = Settings {
                private_mode,
                private_app: private_mode.then(|| "Notes".into()),
                pause_on_input,
                ..on.clone()
            };
            let direct = Settings {
                background_input: true,
                ..beside.clone()
            };
            for (route, settings, command, pending, may) in [
                (bar as Pick, &beside, covered(), None, true),
                (bar, &beside, follow_up(), Some(behind.as_str()), true),
                (bar, &beside, start("act"), None, false),
                (bar, &beside, follow_up(), Some(act.as_str()), false),
                (bar, &beside, start("guide"), None, false),
                (bar, &direct, covered(), None, false),
                (bar, &direct, start("act"), None, false),
                (handoff, &beside, start("act"), None, false),
                (handoff, &direct, start("act"), None, false),
            ] {
                let Ok(launch) = pick(route, settings, &command, pending, &[]) else {
                    // Some models take no follow-up in Private mode. The others must be there.
                    assert!(
                        command["type"] == "follow_up" || private_mode,
                        "{command} {}",
                        settings.model.model
                    );
                    continue;
                };
                let found = launch.args.iter().filter(|arg| *arg == TAKE_OVER).count();
                assert_eq!(found, usize::from(may), "{command} {:?}", launch.args);
                let kind = native_agent::kind_of(&launch);
                assert!(!kind.args.iter().any(|arg| arg == TAKE_OVER), "{:?}", launch.args);
                assert_eq!(launch.args.contains(&"--no-pause-on-input".to_owned()), !pause_on_input);
            }
        }
    }
}

#[test]
fn a_model_that_sees_pictures_hears_of_the_local_tools_unless_the_launcher_turns_them_off() {
    const ON: (&str, &str) = ("VAYUN_NATIVE_LOCATOR", "1");
    let marked = |args: &[String]| args.last().is_some_and(|arg| arg == locator::PLANNER);
    let live = Settings {
        task_model: TaskModel::QwenOmni,
        ..saved("openai/offline-check")
    };
    let here = saved("ollama/qwen3-vl:4b");
    for settings in elsewhere().into_iter().chain([live, here]) {
        let local = settings.model.provider == "ollama";
        let act = set_mode("act", false);
        for (command, pending) in [(start("act"), None), (follow_up(), Some(act.as_str()))] {
            let plain = args(pick(bar, &settings, &command, pending, &[]));
            let mut with = args(pick(bar, &settings, &command, pending, &[ON]));
            assert!(marked(&with) && !marked(&plain));
            with.pop();
            assert_eq!(with, plain, "nothing else changes");
            let blind = if local {
                "VAYUN_LOCAL_VISUAL_AGENT"
            } else {
                "VAYUN_HOSTED_PICTURES"
            };
            for vars in [
                &[("VAYUN_NATIVE_LOCATOR", "0")][..],
                &[("VAYUN_NATIVE_LOCATOR", "yes")],
                &[ON, ("VAYUN_LOCATE", "off")],
                &[ON, (blind, "0")],
            ] {
                assert!(
                    !marked(&args(pick(bar, &settings, &command, pending, vars))),
                    "{vars:?}"
                );
            }
            // No variable is needed, and the words may be spoken, as in the bridge.
            let ask = |settings: &Settings, voiced| {
                args(bar(&Ask {
                    dir: Path::new("app"),
                    saved: settings,
                    command: &command,
                    pending,
                    fake: false,
                    voiced,
                    var: &|_| None,
                }))
            };
            let voice = Settings {
                mic_on: true,
                ..settings.clone()
            };
            let with = args(whole(bar, &settings, &command, pending, &[ON]));
            assert_eq!(ask(&settings, false), with);
            if pending.is_none() {
                assert_eq!(ask(&settings, true), with);
                assert_eq!(ask(&voice, false), with);
            }
        }
        for mode in ["guide", "dry"] {
            assert!(!marked(&args(pick(bar, &settings, &start(mode), None, &[ON]))));
        }
        assert!(!marked(&args(pick(bar, &settings, &covered(), None, &[ON]))));
        assert!(!marked(&args(pick(handoff, &settings, &start("act"), None, &[ON]))));
        let private = Settings {
            private_mode: true,
            private_app: Some("Notes".into()),
            ..settings
        };
        // Kept to the picked app, as every other part of the task.
        let with = args(pick(bar, &private, &start("act"), None, &[ON]));
        assert!(marked(&with) && with.iter().any(|arg| arg == "Notes"));
        assert!(!marked(&args(pick(bar, &private, &start("act"), None, &[]))));
        for command in [start("guide"), start("dry"), covered()] {
            assert!(!marked(&args(pick(bar, &private, &command, None, &[ON]))));
        }
        assert!(!marked(&args(pick(handoff, &private, &start("act"), None, &[ON]))));
    }
}

#[test]
fn classic_never_gets_the_marker_of_the_local_tools() {
    let on: Vars<'_> = &[("VAYUN_AGENT", "classic"), ("VAYUN_NATIVE_LOCATOR", "1")];
    let chosen = args(pick(bar, &saved("ollama/qwen3-vl:4b"), &start("act"), None, on));
    assert!(!chosen.is_empty() && chosen.iter().all(|arg| arg != locator::PLANNER));
}

#[test]
fn a_known_vision_model_gets_pictures_and_the_launcher_can_say_otherwise() {
    const NAME: &str = "VAYUN_LOCAL_VISUAL_AGENT";
    for (model, sees) in [("ollama/qwen3-vl:4b", true), ("lmstudio/llama3.2", false)] {
        for (vars, pictures) in [
            (&[][..], Ok(sees)),
            (&[(NAME, "1")], Ok(true)),
            (&[(NAME, "0")], Ok(false)),
            (&[(NAME, "yes")], Err(why::PICTURES_VALUE)),
            (&[(NAME, "")], Err(why::PICTURES_VALUE)),
        ] {
            let act = pick(bar, &saved(model), &start("act"), None, vars);
            match pictures {
                Ok(true) => assert_eq!(args(act), ["--local-visual"]),
                Ok(false) => assert_eq!(args(act), ["--local-act"]),
                Err(reason) => assert_eq!(act.err(), Some(reason)),
            }
            // Neither says anything about the two modes without pictures.
            assert_eq!(
                args(pick(bar, &saved(model), &start("guide"), None, vars)),
                ["--local-preview"]
            );
            assert_eq!(
                args(pick(bar, &saved(model), &start("dry"), None, vars)),
                ["--local-dry"]
            );
        }
        // Another agent has its own switch, and its plan is checked.
        let remote = |vars| pick(handoff, &saved(model), &start("act"), None, vars);
        let text = [native_agent::TEXT_HANDOFF];
        let visual = ["--local-visual", native_agent::HANDOFF_PLAN];
        assert_eq!(args(remote(&[])), if sees { &visual[..] } else { &text[..] });
        assert_eq!(args(remote(&[("VAYUN_NATIVE_HANDOFF_VISUAL", "1")])), visual);
        assert_eq!(args(remote(&[("VAYUN_NATIVE_HANDOFF_VISUAL", "0")])), text);
        assert_eq!(
            remote(&[("VAYUN_NATIVE_HANDOFF_VISUAL", "on")]).err(),
            Some(why::HANDOFF_PICTURES_VALUE)
        );
    }
}

#[test]
fn private_tasks_need_no_variable_and_keep_the_exact_app() {
    let app = "สมุดจด \"A\"";
    let private = |model: &str| Settings {
        private_mode: true,
        private_app: Some(app.into()),
        language: Language::Thai,
        ..saved(model)
    };
    let ask = |mut command: Value| {
        command["language"] = json!("th");
        command
    };
    let thai = "--reply-language=th";
    for (model, act) in [
        ("ollama/qwen3-vl:4b", "--private-visual"),
        ("lmstudio/llama3.2", "--private-text"),
    ] {
        for settings in idle_voice() {
            let settings = Settings {
                model: ModelRef::parse(model).unwrap(),
                mode: OverlayMode::Background,
                private_mode: true,
                private_app: Some(app.into()),
                language: Language::Thai,
                ..settings
            };
            for (mode, expected) in [
                ("act", vec![act, app, thai]),
                ("guide", vec!["--private-guide", app, thai]),
                ("dry", vec!["--local-dry", PICKED, app, thai]),
            ] {
                let fresh = args(pick(bar, &settings, &ask(start(mode)), None, &[]));
                assert_eq!(fresh, expected);
                let pending = set_mode(mode, false);
                let next = args(pick(bar, &settings, &ask(follow_up()), Some(&pending), &[]));
                assert_eq!(next, expected);
            }
        }
    }
    let visual = private("ollama/qwen3-vl:4b");
    fn refused(settings: &Settings, command: Value, vars: Vars<'_>) -> Option<&'static str> {
        pick(bar, settings, &command, None, vars).err()
    }
    for name in ["", " Notes", "--local-act", "A\u{202e}B", r"C:\Notes"] {
        let settings = Settings {
            private_app: Some(name.into()),
            ..visual.clone()
        };
        for mode in ["act", "guide", "dry"] {
            let reason = refused(&settings, ask(start(mode)), &[]);
            let expected = if name.is_empty() {
                why::NO_PRIVATE_APP
            } else {
                why::PRIVATE_APP
            };
            assert_eq!(reason, Some(expected), "{name}");
        }
    }
    let unpicked = Settings {
        private_app: None,
        ..visual.clone()
    };
    assert_eq!(refused(&unpicked, ask(start("act")), &[]), Some(why::NO_PRIVATE_APP));
    let mut covered = ask(start("act"));
    covered["background"] = json!(true);
    let direct = Settings {
        background_input: true,
        ..visual.clone()
    };
    for (settings, command) in [
        (&visual, covered.clone()),
        (&direct, covered.clone()),
        (&direct, ask(start("act"))),
    ] {
        assert_eq!(
            args(pick(bar, settings, &command, None, &[])),
            [background_drive::MULTI_EDITOR_BAR, PICKED, app, thai]
        );
        let off = [("VAYUN_PRIVATE_VISUAL_AGENT", "0")];
        assert_eq!(refused(settings, command, &off), Some(why::PRIVATE_OFF));
    }
    let blind = private("ollama/llama3.2");
    assert_eq!(
        args(pick(bar, &blind, &covered, None, &[])),
        [background_drive::MULTI_EDITOR_BAR, PICKED, app, thai]
    );
    let off = [("VAYUN_WINDOW_CONTROLS", "0")];
    assert_eq!(refused(&blind, covered, &off), Some(why::WINDOW_CONTROLS_OFF));
    assert!(refused(&direct, ask(start("guide")), &[]).is_none());
    for value in ["0", "", "yes"] {
        let vars = [("VAYUN_PRIVATE_VISUAL_AGENT", value)];
        assert_eq!(refused(&visual, ask(start("act")), &vars), Some(why::PRIVATE_OFF));
        assert!(refused(&visual, ask(start("dry")), &vars).is_none());
    }
    // A dry run gets no window as a picture, whatever the launcher asks for.
    let vars = [("VAYUN_LOCAL_PREVIEW", "1")];
    let dry = args(pick(bar, &visual, &ask(start("dry")), None, &vars));
    assert_eq!(dry, ["--local-dry", PICKED, app, thai]);
    assert_eq!(
        refused(&visual, ask(start("dry")), &[("VAYUN_LOCAL_PREVIEW", "0")]),
        Some(why::PREVIEW)
    );
    // Text or options that no worker reads are a refusal of their own.
    let mut early = ask(start("act"));
    early["early"] = json!(true);
    assert_eq!(refused(&visual, early, &[]), Some(why::REQUEST));
}

/// A chat model of a provider and a server of the person's own. The second needs no key and no lookup of one.
fn elsewhere() -> [Settings; 2] {
    [
        saved("openai/offline-check"),
        Settings {
            custom_address: Some("http://127.0.0.1:9/v1".into()),
            ..saved("custom/offline-check")
        },
    ]
}

fn covered() -> Value {
    let mut command = start("act");
    command["background"] = json!(true);
    command
}

#[test]
fn a_hosted_model_in_private_mode_gets_the_one_app_in_every_mode() {
    const BLIND: Vars<'_> = &[("VAYUN_HOSTED_PICTURES", "0")];
    let guide = ["--hosted-guide", "--hosted-pictures"];
    for base in elsewhere() {
        for task_model in [TaskModel::Configured, TaskModel::QwenOmni, TaskModel::GeminiLive] {
            // No realtime model runs in Private mode. The saved chat model does, and its question names it.
            let settings = Settings {
                private_mode: true,
                private_app: Some("Notes".into()),
                task_model,
                ..base.clone()
            };
            for (mode, tail) in [
                ("act", &guide[1..]),
                ("guide", &guide[..]),
                ("dry", &["--hosted-dry", "--hosted-pictures"]),
            ] {
                let fresh = pick(bar, &settings, &start(mode), None, &[]).unwrap();
                assert_eq!(fresh.args[1..4], ["--cloud-bar", PICKED, "Notes"], "{mode}");
                assert_eq!(fresh.args[4..], *tail);
                assert_eq!(fresh.env[0].1, settings.model.provider);
                let pending = set_mode(mode, false);
                assert!(pick(bar, &settings, &follow_up(), Some(&pending), &[]).is_ok_and(|next| next == fresh));
                let remote = args(pick(handoff, &settings, &start(mode), None, &[]));
                assert_eq!(remote[..3], ["--cloud-handoff", PICKED, "Notes"]);
                assert_eq!(remote[3..], *tail);
                let captions = args(pick(bar, &settings, &start(mode), None, BLIND));
                assert!(!captions.contains(&"--hosted-pictures".into()), "{captions:?}");
                assert_eq!(captions[1..3], [PICKED, "Notes"]);
            }
            for route in [bar as Pick, handoff] {
                let off = [("VAYUN_PRIVATE_VISUAL_AGENT", "0")];
                assert_eq!(
                    pick(route, &settings, &start("act"), None, &off).err(),
                    Some(why::PRIVATE_OFF)
                );
                assert!(pick(route, &settings, &start("dry"), None, &off).is_ok());
            }
            for (name, reason) in [
                ("", why::NO_PRIVATE_APP),
                (" Notes", why::PRIVATE_APP),
                ("--fake", why::PRIVATE_APP),
            ] {
                let named = Settings {
                    private_app: Some(name.into()),
                    ..settings.clone()
                };
                for (route, mode) in [(bar as Pick, "act"), (bar, "dry"), (handoff, "guide"), (handoff, "dry")] {
                    assert_eq!(
                        pick(route, &named, &start(mode), None, &[]).err(),
                        Some(reason),
                        "{name} {mode}"
                    );
                }
            }
        }
    }
    // The pause marker keeps its place in front of the kind of worker.
    let freely = Settings {
        private_mode: true,
        private_app: Some("Notes".into()),
        pause_on_input: false,
        ..saved("openai/offline-check")
    };
    let launch = args(pick(bar, &freely, &start("act"), None, &[]));
    assert_eq!(launch, [FREE, "--cloud-bar", PICKED, "Notes", "--hosted-pictures"]);
}

#[test]
fn models_that_run_elsewhere_work_in_a_background_window_with_pictures() {
    let private = |settings: &Settings| Settings {
        private_mode: true,
        private_app: Some("Notes".into()),
        ..settings.clone()
    };
    let mut hosted: Vec<_> = elsewhere()
        .into_iter()
        .map(|settings| (settings, "--cloud-bar", "--cloud-handoff"))
        .collect();
    for task_model in [TaskModel::QwenOmni, TaskModel::GeminiLive] {
        let settings = Settings {
            task_model,
            ..saved("ollama/llama3.2")
        };
        hosted.push((settings, "--realtime-bar", "--realtime-handoff"));
    }
    for (settings, bar_worker, remote) in hosted {
        let direct = Settings {
            background_input: true,
            ..settings.clone()
        };
        let shown = |kind: &str, flag: &str| [kind, "--hosted-pictures", flag].map(str::to_owned);
        for (vars, flag) in [
            (&[][..], background_drive::MULTI_EDITOR_BAR),
            (&[("VAYUN_NATIVE_BACKGROUND_GESTURES", "0")], background_drive::BAR),
            (&[("VAYUN_HOSTED_PICTURES", "1")], background_drive::MULTI_EDITOR_BAR),
        ] {
            for (settings, command) in [(&settings, covered()), (&direct, covered()), (&direct, start("act"))] {
                let launch = pick(bar, settings, &command, None, vars).unwrap();
                assert_eq!(args(Ok(launch.clone())), shown(bar_worker, flag));
                assert!(
                    background_drive::bar(&launch) && native_agent::supports_cloud(&native_agent::kind_of(&launch))
                );
                let pending = set_mode("act", command.get("background").is_some());
                let mut next = follow_up();
                next["notes"] = json!({"Mail":["a"]});
                assert!(pick(bar, settings, &next, Some(&pending), vars).is_ok_and(|next| next == launch));
            }
        }
        for (name, flag) in [
            ("gestures", background_drive::HANDOFF),
            ("editor", background_drive::HANDOFF_EDITOR),
            ("multi-editor", background_drive::HANDOFF_MULTI_EDITOR),
        ] {
            let vars = [("VAYUN_NATIVE_HANDOFF_BACKGROUND", name)];
            let launch = pick(handoff, &direct, &start("act"), None, &vars).unwrap();
            assert_eq!(launch.args[1..], shown(remote, flag));
            assert!(background_drive::valid_handoff(&launch));
        }
        // Whoever turned the pictures off did not ask for lists, so the reason comes before any question.
        let blind = [("VAYUN_HOSTED_PICTURES", "0")];
        for (route, settings, command) in [
            (bar as Pick, &settings, covered()),
            (bar, &direct, start("act")),
            (handoff, &direct, start("act")),
        ] {
            assert_eq!(
                pick(route, settings, &command, None, &blind).err(),
                Some(why::HOSTED_PICTURES_OFF)
            );
            let off = [("VAYUN_NATIVE_BACKGROUND_INPUT", "0")];
            assert_eq!(
                pick(route, settings, &command, None, &off).err(),
                Some(why::BACKGROUND_OFF)
            );
        }
        let wrong = [("VAYUN_NATIVE_HANDOFF_BACKGROUND", "0")];
        assert_eq!(
            pick(handoff, &direct, &start("act"), None, &wrong).err(),
            Some(why::HANDOFF_BACKGROUND)
        );
        for (command, reason) in [("steer", why::REQUEST), ("early", why::REQUEST)] {
            let mut odd = covered();
            odd[command] = json!(true);
            assert_eq!(pick(bar, &direct, &odd, None, &[]).err(), Some(reason));
        }
        for mode in ["guide", "dry"] {
            // Neither sends input, so both stay as they are without direct input.
            for route in [bar as Pick, handoff] {
                let plain = args(pick(route, &settings, &start(mode), None, &[]));
                assert_eq!(args(pick(route, &direct, &start(mode), None, &[])), plain);
            }
        }
    }
    for settings in elsewhere() {
        let direct = Settings {
            background_input: true,
            ..private(&settings)
        };
        for (route, settings, command, kind, flag) in [
            (
                bar as Pick,
                &private(&settings),
                covered(),
                "--cloud-bar",
                background_drive::MULTI_EDITOR_BAR,
            ),
            (
                bar,
                &direct,
                start("act"),
                "--cloud-bar",
                background_drive::MULTI_EDITOR_BAR,
            ),
            (
                handoff,
                &direct,
                start("act"),
                "--cloud-handoff",
                background_drive::HANDOFF_MULTI_EDITOR,
            ),
        ] {
            let launch = args(pick(route, settings, &command, None, &[]));
            assert_eq!(launch, [kind, PICKED, "Notes", "--hosted-pictures", flag]);
        }
    }
}

#[test]
fn background_tasks_follow_the_settings_and_never_take_the_real_mouse() {
    let mut covered = start("act");
    covered["background"] = json!(true);
    let sees = saved("ollama/qwen3-vl:4b");
    let direct = Settings {
        background_input: true,
        ..sees.clone()
    };
    for (vars, profile) in [
        (&[][..], background_drive::MULTI_EDITOR_BAR),
        (&[("VAYUN_NATIVE_BACKGROUND_GESTURES", "0")], background_drive::BAR),
        (
            &[("VAYUN_NATIVE_BACKGROUND_BAR_EDITOR", "0")],
            background_drive::GESTURE_BAR,
        ),
        (&[("VAYUN_BACKGROUND_MULTI_EDIT", "0")], background_drive::EDITOR_BAR),
        (
            &[("VAYUN_NATIVE_BACKGROUND_INPUT", "1")],
            background_drive::MULTI_EDITOR_BAR,
        ),
    ] {
        for settings in [&sees, &direct] {
            assert_eq!(args(pick(bar, settings, &covered, None, vars)), [profile]);
        }
        // With direct input on, a plain Act request keeps off the real mouse too.
        assert_eq!(args(pick(bar, &direct, &start("act"), None, vars)), [profile]);
    }
    for mode in ["guide", "dry"] {
        assert!(pick(bar, &direct, &start(mode), None, &[]).is_ok());
        let mut odd = start(mode);
        odd["background"] = json!(true);
        assert_eq!(pick(bar, &direct, &odd, None, &[]).err(), Some(why::REQUEST));
    }
    for settings in idle_voice() {
        assert!(pick(bar, &settings, &covered, None, &[]).is_ok());
    }
    let act = start("act");
    for (settings, command, vars, reason) in [
        (
            saved("ollama/llama3.2"),
            &covered,
            &[("VAYUN_WINDOW_CONTROLS", "0")][..],
            why::WINDOW_CONTROLS_OFF,
        ),
        (
            sees.clone(),
            &covered,
            &[("VAYUN_LOCAL_VISUAL_AGENT", "0")],
            why::PICTURES_OFF,
        ),
        (
            sees.clone(),
            &covered,
            &[("VAYUN_LOCAL_VISUAL_AGENT", "x")],
            why::PICTURES_VALUE,
        ),
        (
            sees.clone(),
            &covered,
            &[("VAYUN_NATIVE_BACKGROUND_INPUT", "0")],
            why::BACKGROUND_OFF,
        ),
        (
            sees.clone(),
            &covered,
            &[("VAYUN_NATIVE_BACKGROUND_READ", "1")],
            why::BACKGROUND_READ_ONLY,
        ),
        (
            Settings {
                model: ModelRef::parse("ollama/llama3.2").unwrap(),
                ..direct.clone()
            },
            &act,
            &[("VAYUN_WINDOW_CONTROLS", "no")],
            why::WINDOW_CONTROLS_OFF,
        ),
    ] {
        assert_eq!(pick(bar, &settings, command, None, vars).err(), Some(reason));
    }
    // The window decides, not a flag that says the opposite.
    let mut open = act.clone();
    open["background"] = json!(false);
    assert_eq!(pick(bar, &direct, &open, None, &[]).err(), Some(why::REQUEST));
    // The next request goes to the worker of the last one, notes or not.
    for (settings, background) in [(&sees, true), (&direct, true), (&direct, false)] {
        let pending = set_mode("act", background);
        let fresh = args(pick(bar, settings, &covered, None, &[]));
        let mut next = follow_up();
        for notes in [false, true] {
            if notes {
                next["notes"] = json!({"Mail":["a"]});
            }
            assert_eq!(args(pick(bar, settings, &next, Some(&pending), &[])), fresh);
        }
        for (key, value) in [
            ("background", json!(true)),
            ("steer", json!(true)),
            ("previous_summary", json!("")),
        ] {
            let mut odd = follow_up();
            odd[key] = value;
            let refused = pick(bar, settings, &odd, Some(&pending), &[]).err();
            assert_eq!(refused, Some(why::REQUEST), "{key}");
        }
    }
}

#[test]
fn notes_that_cannot_go_along_are_named_and_not_the_request() {
    let settings = saved("ollama/llama3.2");
    for mode in ["act", "guide", "dry"] {
        let mut request = start(mode);
        request["text"] = json!("Look at Mail");
        request["notes"] = json!({"Mail":["a"]});
        assert!(pick(bar, &settings, &request, None, &[]).is_ok());
        // A request may name every app that has notes.
        let names: Vec<_> = (0..10).map(|app| format!("App{app}")).collect();
        request["text"] = json!(names.join(" "));
        for app in &names {
            request["notes"][app] = json!(vec!["ก".repeat(200); 5]);
        }
        request["notes"].as_object_mut().unwrap().remove("Mail");
        assert!(pick(bar, &settings, &request, None, &[]).is_ok());
        request["notes"]["App1"] = json!(["two\nlines"]);
        let private = Settings {
            private_mode: true,
            private_app: Some("Notes".into()),
            ..settings.clone()
        };
        let seeing = saved("ollama/qwen3-vl:4b");
        for (name, settings) in [("text", &settings), ("private", &private), ("pictures", &seeing)] {
            let refused = pick(bar, settings, &request, None, &[]).err();
            assert_eq!(refused, Some(why::NOTES), "{mode} {name}");
        }
        if mode == "act" {
            let mut covered = request.clone();
            covered["background"] = json!(true);
            for settings in [&settings, &private, &seeing] {
                assert_eq!(pick(bar, settings, &covered, None, &[]).err(), Some(why::NOTES));
            }
        }
        request["text"] = json!("x".repeat(16 * 1024 + 1));
        assert_eq!(pick(bar, &settings, &request, None, &[]).err(), Some(why::REQUEST));
    }
}

#[test]
fn a_demo_plays_whatever_else_is_saved_and_reaches_nothing() {
    for mut settings in idle_voice() {
        settings.model = ModelRef::parse("demo/scripted").unwrap();
        for (private_mode, background_input, task_model) in [
            (false, false, TaskModel::Configured),
            (true, false, TaskModel::Configured),
            (false, true, TaskModel::QwenOmni),
            (true, true, TaskModel::GeminiLive),
        ] {
            let settings = Settings {
                private_mode,
                private_app: None,
                background_input,
                task_model,
                mode: OverlayMode::Background,
                pause_on_input: !background_input,
                ..settings.clone()
            };
            let mut commands = vec![start("act"), start("guide"), start("dry")];
            let mut covered = start("act");
            covered["background"] = json!(true);
            commands.push(covered);
            for command in &commands {
                let launch = pick(bar, &settings, command, None, &[]).unwrap();
                assert_eq!(launch.args[..3], ["--native-agent", "--fake", "--ui-demo"]);
                assert!(launch.env.is_empty());
            }
            let pending = set_mode("act", true);
            assert!(pick(bar, &settings, &follow_up(), Some(&pending), &[]).is_ok());
            for mode in ["act", "guide", "dry"] {
                let launch = pick(handoff, &settings, &start(mode), None, &[]).unwrap();
                assert!(launch.args[1] == "--fake" && launch.env.is_empty());
            }
            let launch = pick(steps, &settings, &Value::Null, None, &[]).unwrap();
            assert_eq!(launch.args[1..3], ["--fake", "--demo-drive"]);
            assert_eq!(
                pick(
                    steps,
                    &settings,
                    &Value::Null,
                    None,
                    &[("VAYUN_NATIVE_DEMO_DRIVE", "0")]
                )
                .err(),
                Some(why::DEMO_DRIVE)
            );
        }
    }
    // The launcher's Demo wins over a saved model of any kind.
    let settings = saved("openai/offline-check");
    let ask = Ask {
        dir: Path::new("app"),
        saved: &settings,
        command: &start("act"),
        pending: None,
        fake: true,
        voiced: false,
        var: &|_| None,
    };
    assert_eq!(args(bar(&ask))[..2], ["--fake", "--ui-demo"]);
    let mut odd = start("act");
    odd["mode"] = json!("other");
    let demo = saved("demo/scripted");
    assert_eq!(pick(bar, &demo, &odd, None, &[]).err(), Some(why::SCRIPT));
}

#[test]
fn each_variable_in_the_way_is_named_with_what_to_do() {
    let all: [Pick; 3] = [bar, handoff, steps];
    let settings = saved("ollama/qwen3-vl:4b");
    let guide = start("guide");
    let act = start("act");
    for (name, value, route, command, reason) in [
        ("VAYUN_AGENT", "other", all[0], &act, why::AGENT),
        ("VAYUN_AGENT", "other", all[1], &act, why::AGENT),
        ("VAYUN_AGENT", "classic", all[1], &act, why::CLASSIC),
        ("VAYUN_NATIVE_AGENT", "0", all[0], &act, why::NATIVE_AGENT),
        ("VAYUN_NATIVE_AGENT", "1", all[1], &act, why::NATIVE_AGENT),
        ("VAYUN_NATIVE_AGENT", "", all[2], &act, why::NATIVE_AGENT),
        ("VAYUN_NATIVE_DRIVE", "0", all[0], &act, why::DRIVER),
        ("VAYUN_NATIVE_DRIVE", "yes", all[1], &act, why::DRIVER),
        ("VAYUN_NATIVE_DRIVE", "", all[2], &act, why::DRIVER),
        ("VAYUN_LOCAL_PREVIEW", "0", all[0], &guide, why::PREVIEW),
        ("VAYUN_NATIVE_HANDOFF", "0", all[1], &act, why::HANDOFF_OFF),
        ("VAYUN_NATIVE_HANDOFF", "true", all[1], &act, why::HANDOFF_OFF),
        (
            "VAYUN_NATIVE_HANDOFF_PREVIEW",
            "0",
            all[1],
            &guide,
            why::HANDOFF_PREVIEW,
        ),
        ("VAYUN_TASK_POLICY", "{}", all[0], &act, why::POLICY_PROFILE),
        ("VAYUN_TASK_POLICY", "{}", all[1], &act, why::POLICY_BAR),
        ("VAYUN_TASK_POLICY", "{}", all[2], &act, why::POLICY_BAR),
    ] {
        let refused = pick(route, &settings, command, None, &[(name, value)]).err();
        assert_eq!(refused, Some(reason), "{name}={value}");
        assert!(reason.contains(name));
    }
    // The same variables with their documented values change nothing.
    for (name, value) in [
        ("VAYUN_AGENT", "default"),
        ("VAYUN_NATIVE_DRIVE", "1"),
        ("VAYUN_NATIVE_HANDOFF", "1"),
        ("VAYUN_NATIVE_CLOUD_HANDOFF", "0"),
    ] {
        for (route, command) in [(all[0], &act), (all[1], &act), (all[1], &guide), (all[2], &act)] {
            let plain = args(pick(route, &settings, command, None, &[]));
            assert_eq!(args(pick(route, &settings, command, None, &[(name, value)])), plain);
        }
    }
    // The older worker that shows one step stays a choice.
    assert_eq!(
        args(pick(
            bar,
            &settings,
            &start("dry"),
            None,
            &[("VAYUN_LOCAL_PREVIEW", "1")]
        )),
        ["--local-preview"]
    );
    assert_eq!(
        args(pick(
            handoff,
            &settings,
            &guide,
            None,
            &[("VAYUN_NATIVE_HANDOFF_PREVIEW", "1")]
        )),
        ["--local-preview"]
    );
}

#[test]
fn each_model_in_the_way_is_named_without_its_name() {
    let settings = saved("ollama/llama3.2");
    for (model, mode, reason) in [
        ("ollama/offline:cloud", "act", why::LOCAL_MODEL),
        ("lmstudio/a b", "dry", why::LOCAL_MODEL),
        ("custom/offline-check", "act", BAD_ADDRESS),
        ("custom/offline-check", "guide", BAD_ADDRESS),
    ] {
        let refused = pick(bar, &saved(model), &start(mode), None, &[]).err();
        assert_eq!(refused, Some(reason), "{model}");
    }
    for (brain, mode) in [
        (TaskModel::GeminiLive, "act"),
        (TaskModel::GeminiLive, "dry"),
        (TaskModel::QwenOmni, "act"),
        (TaskModel::QwenOmni, "guide"),
    ] {
        let settings = Settings {
            task_model: brain,
            ..settings.clone()
        };
        assert_eq!(args(pick(bar, &settings, &start(mode), None, &[]))[0], "--realtime-bar");
        // An MCP task goes to the same model, by a worker of its own that the launcher can turn off.
        let remote = pick(handoff, &settings, &start(mode), None, &[]).unwrap();
        assert_eq!(remote.args[1], "--realtime-handoff");
        assert_eq!(remote.env[0].1, brain.brain().unwrap().id());
        for (name, reason) in [
            ("VAYUN_NATIVE_CLOUD_HANDOFF", why::HANDOFF_CLOUD_OFF),
            ("VAYUN_NATIVE_HANDOFF", why::HANDOFF_OFF),
        ] {
            assert_eq!(
                pick(handoff, &settings, &start(mode), None, &[(name, "0")]).err(),
                Some(reason)
            );
        }
        for key in ["early", "steer", "background"] {
            let mut odd = start(mode);
            odd[key] = json!(true);
            assert_eq!(
                pick(handoff, &settings, &odd, None, &[]).err(),
                Some(why::REQUEST),
                "{key}"
            );
        }
        // Steps are planned elsewhere, so no saved model is in the way.
        assert!(pick(steps, &settings, &Value::Null, None, &[]).is_ok());
    }
    let mut long = start("act");
    long["text"] = json!("x".repeat(16 * 1024 + 1));
    for model in ["ollama/llama3.2", "ollama/qwen3-vl:4b", "openai/offline-check"] {
        assert_eq!(pick(bar, &saved(model), &long, None, &[]).err(), Some(why::REQUEST));
    }
}

#[test]
fn another_agents_task_names_what_keeps_it_out() {
    let act = start("act");
    let sees = saved("ollama/qwen3-vl:4b");
    let off = Settings {
        mcp_enabled: false,
        ..sees.clone()
    };
    for route in [handoff as Pick, steps] {
        assert_eq!(pick(route, &off, &act, None, &[]).err(), Some(why::MCP_OFF));
    }
    let private = Settings {
        private_mode: true,
        private_app: Some("Notes".into()),
        ..sees.clone()
    };
    for (mode, expected) in [
        // Pictures stay out, also with a model that accepts them.
        ("act", vec!["--handoff-text", "Notes"]),
        ("guide", vec!["--handoff-text", "Notes"]),
        ("dry", vec!["--local-dry", PICKED, "Notes"]),
    ] {
        assert_eq!(args(pick(handoff, &private, &start(mode), None, &[])), expected);
        // The older worker would read whatever is in front.
        let preview = [("VAYUN_NATIVE_HANDOFF_PREVIEW", "1")];
        assert_eq!(args(pick(handoff, &private, &start(mode), None, &preview)), expected);
    }
    for (vars, mode, reason) in [
        (("VAYUN_PRIVATE_VISUAL_AGENT", "0"), "act", why::PRIVATE_OFF),
        (("VAYUN_NATIVE_HANDOFF_PREVIEW", "0"), "guide", why::HANDOFF_PREVIEW),
        (("VAYUN_NATIVE_HANDOFF", "0"), "guide", why::HANDOFF_OFF),
    ] {
        assert_eq!(pick(handoff, &private, &start(mode), None, &[vars]).err(), Some(reason));
    }
    for (settings, mode, reason) in [
        (
            Settings {
                private_app: None,
                ..private.clone()
            },
            "act",
            why::NO_PRIVATE_APP,
        ),
        (
            Settings {
                private_app: Some("--fake".into()),
                ..private.clone()
            },
            "guide",
            why::PRIVATE_APP,
        ),
    ] {
        assert_eq!(pick(handoff, &settings, &start(mode), None, &[]).err(), Some(reason));
    }
    let direct = Settings {
        background_input: true,
        ..sees.clone()
    };
    let both = Settings {
        background_input: true,
        ..private.clone()
    };
    assert_eq!(
        args(pick(handoff, &both, &act, None, &[])),
        [background_drive::HANDOFF_MULTI_EDITOR, PICKED, "Notes"]
    );
    assert_eq!(
        args(pick(handoff, &both, &start("guide"), None, &[])),
        ["--handoff-text", "Notes"]
    );
    const PROFILE: &str = "VAYUN_NATIVE_HANDOFF_BACKGROUND";
    for (vars, chosen) in [
        (&[][..], Ok(background_drive::HANDOFF_MULTI_EDITOR)),
        (&[(PROFILE, "gestures")], Ok(background_drive::HANDOFF)),
        (&[(PROFILE, "editor")], Ok(background_drive::HANDOFF_EDITOR)),
        (&[(PROFILE, "multi-editor")], Ok(background_drive::HANDOFF_MULTI_EDITOR)),
        (&[(PROFILE, "0")], Err(why::HANDOFF_BACKGROUND)),
        (&[("VAYUN_NATIVE_BACKGROUND_INPUT", "0")], Err(why::BACKGROUND_OFF)),
        (&[("VAYUN_NATIVE_HANDOFF_VISUAL", "0")], Err(why::HANDOFF_PICTURES_OFF)),
    ] {
        match chosen {
            Ok(flag) => assert_eq!(args(pick(handoff, &direct, &act, None, vars)), [flag]),
            Err(reason) => assert_eq!(pick(handoff, &direct, &act, None, vars).err(), Some(reason)),
        }
    }
    let blind = Settings {
        model: ModelRef::parse("ollama/llama3.2").unwrap(),
        ..direct.clone()
    };
    assert_eq!(
        args(pick(handoff, &blind, &act, None, &[])),
        [background_drive::HANDOFF_MULTI_EDITOR]
    );
    assert_eq!(
        pick(handoff, &blind, &act, None, &[("VAYUN_WINDOW_CONTROLS", "0")]).err(),
        Some(why::WINDOW_CONTROLS_OFF)
    );
    let hosted = saved("openai/offline-check");
    let launch = pick(handoff, &hosted, &act, None, &[]).unwrap();
    assert_eq!(launch.args, ["--native-agent", "--cloud-handoff", "--hosted-pictures"]);
    assert_eq!(launch.env, hosted.model.env());
    for (mode, flags) in [
        ("guide", &["--hosted-guide", "--hosted-pictures"][..]),
        ("dry", &["--hosted-dry", "--hosted-pictures"]),
    ] {
        let shown = start(mode);
        assert_eq!(
            args(pick(handoff, &hosted, &shown, None, &[])),
            [&["--cloud-handoff"], flags].concat()
        );
        assert_eq!(
            pick(handoff, &hosted, &shown, None, &[("VAYUN_NATIVE_HANDOFF_PREVIEW", "0")]).err(),
            Some(why::HANDOFF_PREVIEW)
        );
    }
    for value in ["0", "", "true"] {
        for mode in ["act", "guide", "dry"] {
            let off = [("VAYUN_NATIVE_CLOUD_HANDOFF", value)];
            assert_eq!(
                pick(handoff, &hosted, &start(mode), None, &off).err(),
                Some(why::HANDOFF_CLOUD_OFF)
            );
        }
    }
    // A request can carry no steering, first words or background of its own.
    for key in ["early", "background", "steer"] {
        let mut odd = start("act");
        odd[key] = json!(true);
        for settings in [&sees, &direct] {
            assert_eq!(
                pick(handoff, settings, &odd, None, &[]).err(),
                Some(why::REQUEST),
                "{key}"
            );
        }
    }
    let mut search = start("act");
    search["text"] = json!("/locate Notes | Save");
    assert_eq!(pick(handoff, &sees, &search, None, &[]).err(), Some(why::LOCATE_REMOTE));
}

#[test]
fn steps_from_another_agent_keep_to_the_app_and_the_window_the_settings_allow() {
    let base = saved("openai/offline-check");
    let launch = pick(steps, &base, &Value::Null, None, &[]).unwrap();
    assert!(launch.env.is_empty(), "no model, no key");
    let private = Settings {
        private_mode: true,
        private_app: Some("Notes".into()),
        ..base.clone()
    };
    assert_eq!(
        args(pick(steps, &private, &Value::Null, None, &[])),
        ["--private-drive", "Notes"]
    );
    for (app, reason) in [("", why::NO_PRIVATE_APP), (" Notes", why::PRIVATE_APP)] {
        let settings = Settings {
            private_app: Some(app.into()),
            ..private.clone()
        };
        assert_eq!(pick(steps, &settings, &Value::Null, None, &[]).err(), Some(reason));
    }
    let covered = Settings {
        background_input: true,
        ..base.clone()
    };
    let both = Settings {
        background_input: true,
        ..private.clone()
    };
    for (vars, flag) in [
        (&[][..], "--background-directed-editor"),
        (&[("VAYUN_NATIVE_BACKGROUND_EDITOR", "0")], "--background-directed"),
        (&[("VAYUN_NATIVE_BACKGROUND_INPUT", "0")], "--background-read"),
    ] {
        assert_eq!(
            args(pick(steps, &both, &Value::Null, None, vars)),
            [flag, PICKED, "Notes"]
        );
    }
    for (vars, expected) in [
        (&[][..], background_drive::editor_launch(Path::new("app"))),
        (
            &[("VAYUN_NATIVE_BACKGROUND_EDITOR", "0")],
            background_drive::directed_launch(Path::new("app")),
        ),
        (
            &[("VAYUN_NATIVE_BACKGROUND_INPUT", "0")],
            background_drive::launch(Path::new("app")),
        ),
        (
            &[("VAYUN_NATIVE_BACKGROUND_READ", "1")],
            background_drive::launch(Path::new("app")),
        ),
    ] {
        assert!(pick(steps, &covered, &Value::Null, None, vars).is_ok_and(|launch| launch == expected));
    }
    assert_eq!(
        pick(
            steps,
            &covered,
            &Value::Null,
            None,
            &[("VAYUN_NATIVE_BACKGROUND_READ", "0")]
        )
        .err(),
        Some(why::BACKGROUND_READ_OFF)
    );
    // Only a plain request gets one of the two narrow workers.
    let odd: Pick = |ask| {
        drive(
            ask,
            DriveCall {
                plain: false,
                live: false,
            },
        )
    };
    for settings in [&private, &covered] {
        assert_eq!(pick(odd, settings, &Value::Null, None, &[]).err(), Some(why::REQUEST));
    }
}

#[test]
fn classic_takes_a_fresh_local_task_in_any_saved_mode_and_names_the_rest() {
    let vars: Vars<'_> = &[("VAYUN_AGENT", "classic")];
    for settings in idle_voice() {
        for (mode, flag) in [
            ("act", "--local-act"),
            ("guide", "--local-preview"),
            ("dry", "--local-dry"),
        ] {
            let settings = Settings {
                mode: OverlayMode::Background,
                ..settings.clone()
            };
            assert_eq!(
                args(pick(bar, &settings, &start(mode), None, vars)),
                [flag, "--classic-bar"]
            );
        }
    }
    let base = saved("ollama/llama3.2");
    let pending = set_mode("act", false);
    assert_eq!(
        pick(bar, &base, &follow_up(), Some(&pending), vars).err(),
        Some(why::CLASSIC)
    );
    for settings in [
        Settings {
            private_mode: true,
            private_app: Some("Notes".into()),
            ..base.clone()
        },
        Settings {
            background_input: true,
            ..base.clone()
        },
        Settings {
            task_model: TaskModel::QwenOmni,
            ..base.clone()
        },
        saved("openai/offline-check"),
    ] {
        assert_eq!(
            pick(bar, &settings, &start("act"), None, vars).err(),
            Some(why::CLASSIC_PROFILE)
        );
    }
    // The agent for tasks from the bar says nothing about steps from outside.
    assert!(pick(steps, &base, &Value::Null, None, vars).is_ok());
}

#[test]
fn a_task_policy_ignores_idle_settings_and_says_what_it_needs() {
    let raw = r#"{"app":"Notes","actions":["image"],"model_origin":"http://localhost:11434"}"#;
    let vars: Vars<'_> = &[("VAYUN_TASK_POLICY", raw)];
    let private = Settings {
        private_mode: true,
        private_app: Some("Notes".into()),
        ..saved("ollama/qwen3-vl:4b")
    };
    let probe = pick(bar, &private, &start("act"), None, vars);
    let expected = args(probe);
    assert_eq!(expected, ["--task-policy", "Notes"]);
    for settings in idle_voice() {
        let settings = Settings {
            mode: OverlayMode::Guide,
            private_mode: true,
            private_app: Some("Notes".into()),
            background_input: true,
            pause_on_input: false,
            ..settings
        };
        let launch = pick(bar, &settings, &start("act"), None, vars).unwrap();
        assert!(single_use(&launch));
        // The person's input always ends this one.
        assert_eq!(launch.args[1..], expected);
    }
    assert!(!single_use(&pick(bar, &private, &start("act"), None, &[]).unwrap()));
    for settings in [
        saved("ollama/qwen3-vl:4b"),
        saved("demo/scripted"),
        Settings {
            model: ModelRef::parse("openai/offline-check").unwrap(),
            ..private.clone()
        },
    ] {
        assert_eq!(
            pick(bar, &settings, &start("act"), None, vars).err(),
            Some(why::POLICY_PROFILE)
        );
    }
    // The policy's own words for a wrong app or a wrong policy.
    let other = Settings {
        private_app: Some("Mail".into()),
        ..private.clone()
    };
    assert_eq!(
        pick(bar, &other, &start("act"), None, vars).err(),
        Some(crate::task_policy::BLOCKED)
    );
    for bad in ["", "{", "[]", r#"{"app":"Notes"}"#] {
        assert_eq!(
            pick(bar, &private, &start("act"), None, &[("VAYUN_TASK_POLICY", bad)]).err(),
            Some(crate::task_policy::INVALID)
        );
    }
}

/// The worker does not depend on the mode, or a follow-up in another one would lose the conversation.
#[test]
fn a_task_policy_has_one_worker_for_every_mode_and_for_follow_ups() {
    let raw = r#"{"app":"Notes","actions":["tree","image"],"model_origin":"http://localhost:11434"}"#;
    let vars: Vars<'_> = &[("VAYUN_TASK_POLICY", raw)];
    let own = Settings {
        private_mode: true,
        private_app: Some("Notes".into()),
        language: Language::Thai,
        ..saved("ollama/qwen3-vl:4b")
    };
    let worded = |mut command: Value| {
        command["language"] = json!("th");
        command["notes"] = json!({"Notes":["Titles are red."]});
        command["front_app"] = json!("Notes");
        command
    };
    for mode in ["act", "guide", "dry"] {
        let first = pick(bar, &own, &worded(start(mode)), None, vars);
        let pending = set_mode(mode, false);
        let next = pick(bar, &own, &worded(follow_up()), Some(&pending), vars);
        for launch in [first, next] {
            assert_eq!(
                args(launch),
                ["--task-policy", "Notes", "--reply-language=th"],
                "{mode}"
            );
        }
    }
    let reason = |command: &Value, pending: Option<&str>| pick(bar, &own, command, pending, vars).err();
    let mut background = worded(start("act"));
    background["background"] = json!(true);
    let mut early = worded(start("act"));
    early["early"] = json!(true);
    let next = worded(follow_up());
    for (command, pending) in [
        (&background, None),
        (&early, None),
        (&next, None),
        (&next, Some(set_mode("act", true))),
        (&next, Some(set_mode("background", false))),
        (&start("act"), None),
    ] {
        assert_eq!(
            reason(command, pending.as_deref()),
            Some(why::POLICY_REQUEST),
            "{command}"
        );
    }
    let mut notes = worded(start("act"));
    notes["notes"] = json!({"Notes":[1]});
    assert_eq!(reason(&notes, None), Some(why::NOTES));
}

#[test]
fn a_task_policy_takes_the_first_task_and_its_follow_ups_and_no_conversation() {
    let mut first = None;
    let command = |kind: &str, task: &str| json!({"type":kind,"task":task});
    for (kind, task, taken) in [
        ("follow_up", "a", false),
        ("start", "a", true),
        ("follow_up", "a", true),
        ("start", "b", false),
        ("follow_up", "b", false),
        ("start", "a", false),
        ("follow_up", "a", true),
    ] {
        assert_eq!(takes_place(&mut first, &command(kind, task)), taken, "{kind} {task}");
    }
    assert!(!takes_place(&mut None, &json!({"type":"start"})));

    let vars: Vars<'_> = &[("VAYUN_TASK_POLICY", "{}")];
    let voice = json!({"dir":"command","type":"set_live_voice","on":true,"voice_provider":"openai"});
    let saved = saved("ollama/qwen3-vl:4b");
    assert_eq!(pick(bar, &saved, &voice, None, vars).err(), Some(why::POLICY_VOICE));
}

#[test]
fn a_picture_search_that_cannot_run_says_so() {
    let mut search = start("act");
    search["text"] = json!("/locate Notes | Save");
    let sees = saved("ollama/qwen3-vl:4b");
    let reason = |settings: &Settings, vars: Vars<'_>| pick(bar, settings, &search, None, vars).err();
    // It runs without a variable, and the launcher can turn it off.
    const ON: (&str, &str) = ("VAYUN_NATIVE_LOCATOR", "1");
    assert_eq!(args(pick(bar, &sees, &search, None, &[ON])), ["--local-visual"]);
    for off in [&[SEARCH_OFF][..], &[ON, ("VAYUN_LOCATE", "off")]] {
        assert_eq!(reason(&sees, off), Some(why::LOCATE));
    }
    for settings in [
        saved("demo/scripted"),
        Settings {
            private_mode: true,
            private_app: Some("Notes".into()),
            ..sees.clone()
        },
        Settings {
            background_input: true,
            ..sees.clone()
        },
    ] {
        assert_eq!(reason(&settings, &[ON]), Some(why::LOCATE));
    }
    for (name, value, expected) in [
        ("VAYUN_AGENT", "classic", why::CLASSIC),
        ("VAYUN_AGENT", "other", why::AGENT),
        ("VAYUN_NATIVE_AGENT", "1", why::NATIVE_AGENT),
        ("VAYUN_TASK_POLICY", "{}", why::POLICY_REQUEST),
    ] {
        assert_eq!(reason(&sees, &[(name, value)]), Some(expected));
    }
}

/// A conversation has a model that chooses the words, so its request is not a
/// typed one. The reason names every switch and setting in the way.
#[test]
fn only_typed_words_start_a_picture_search() {
    let _on = locator::eye::Switches::on();
    let sees = saved("ollama/qwen3-vl:4b");
    let dictated = Settings {
        mic_on: true,
        ..sees.clone()
    };
    for (text, kind) in [
        ("/locate Notes | Save", None),
        ("/locate-click Notes | Save", Some(locator::CLICK)),
        (
            r#"/watch_and_click {"app":"Notes","target":"Save"}"#,
            Some(locator::WATCH),
        ),
    ] {
        let mut search = start("act");
        search["text"] = json!(text);
        let ask = |saved, voiced| {
            bar(&Ask {
                dir: Path::new("app"),
                saved,
                command: &search,
                pending: None,
                fake: false,
                voiced,
                var: &|_| None,
            })
        };
        let typed: Vec<_> = ["--local-visual"].into_iter().chain(kind).collect();
        assert_eq!(args(ask(&sees, false)), typed);
        assert_eq!(ask(&sees, true).err(), Some(why::LOCATE));
        assert_eq!(ask(&dictated, false).err(), Some(why::LOCATE));
        assert!(why::LOCATE.contains(text.split(' ').next().unwrap()));
    }
    for part in [
        "VAYUN_NATIVE_LOCATOR unset or 1",
        "VAYUN_NATIVE_LOCATOR_CLICK",
        "VAYUN_NATIVE_WATCH_AND_CLICK",
        "microphone",
        "Private mode",
        "Background",
        "Send input directly to controls",
    ] {
        assert!(why::LOCATE.contains(part), "{part}");
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn cloud_voice_starts_beside_any_agent_and_says_why_it_does_not() {
    let on = json!({"dir":"command","type":"set_live_voice","on":true,"voice_provider":"openai"});
    let base = Settings {
        voice_source: Some(VoiceSource::OpenAi),
        ..saved("ollama/llama3.2")
    };
    for vars in [&[][..], &[("VAYUN_AGENT", "classic")], &[("VAYUN_NATIVE_DRIVE", "0")]] {
        let launch = pick(bar, &base, &on, None, vars).unwrap();
        assert!(crate::native_voice::bar::selected(&launch));
    }
    let mut pictures = base.clone();
    pictures.voice_pictures.insert(
        VoiceSource::OpenAi,
        VoicePictures {
            task: true,
            idle: false,
        },
    );
    for (settings, reason) in [
        (
            Settings {
                private_mode: true,
                ..base.clone()
            },
            why::VOICE_PRIVATE,
        ),
        (
            Settings {
                model: ModelRef::parse("demo/scripted").unwrap(),
                ..base.clone()
            },
            why::VOICE_DEMO,
        ),
        (
            Settings {
                voice_source: Some(VoiceSource::Dictation),
                ..base.clone()
            },
            why::VOICE_SOURCE,
        ),
    ] {
        assert_eq!(pick(bar, &settings, &on, None, &[]).err(), Some(reason));
    }
    // What the page shares must be saved too. What is only saved is not shared.
    let shares = Settings {
        voice_approvals: true,
        ..pictures
    };
    assert!(pick(bar, &shares, &on, None, &[]).is_ok());
    for (field, reason) in [
        ("voice_screen", why::VOICE_PICTURES),
        ("voice_screen_idle", why::VOICE_PICTURES),
        ("voice_answers", why::VOICE_ANSWERS),
    ] {
        let mut asks = on.clone();
        asks[field] = json!(true);
        assert_eq!(pick(bar, &base, &asks, None, &[]).err(), Some(reason));
        let saved = field != "voice_screen_idle";
        assert_eq!(pick(bar, &shares, &asks, None, &[]).is_ok(), saved, "{field}");
    }
    let mut wrong = on.clone();
    wrong["voice_provider"] = json!("qwen");
    assert_eq!(pick(bar, &base, &wrong, None, &[]).err(), Some(why::VOICE_REQUEST));
}

#[test]
fn each_reason_is_one_short_plain_text_of_its_own() {
    let mut seen = std::collections::HashSet::new();
    for (name, text) in why::ALL {
        assert!(seen.insert(*text), "{name} repeats another reason");
        assert!(text.ends_with('.') && text.len() <= 320, "{name}: {}", text.len());
        for word in ["Python", "worker", "bridge", "  ", "\n"] {
            assert!(!text.contains(word) || *name == "REQUEST", "{name}: {word}");
        }
    }
    assert!(why::ALL.len() >= 40);
}

#[test]
fn a_model_without_pictures_gets_the_controls_of_a_window_and_the_launcher_can_say_otherwise() {
    const ALL: &str = "VAYUN_WINDOW_CONTROLS";
    const LOCAL: &str = "VAYUN_LOCAL_VISUAL_AGENT";
    const REMOTE: &str = "VAYUN_NATIVE_HANDOFF_VISUAL";
    const HOSTED: &str = "VAYUN_HOSTED_PICTURES";
    let blind = || saved("ollama/llama3.2");
    let sees = || saved("ollama/qwen3-vl:4b");
    let hosted = || saved("openai/offline-check");
    let private = |settings| Settings {
        private_mode: true,
        private_app: Some("Notes".into()),
        ..settings
    };
    let direct = |settings| Settings {
        background_input: true,
        ..settings
    };
    let given = |route: Pick, settings: &Settings, command: &Value, vars: Vars<'_>| {
        // Without a worker for it, there is no launch.
        let launch = pick(route, settings, command, None, vars).unwrap();
        let has = |name: &str| launch.args.iter().filter(|arg| *arg == name).count();
        assert!(has("--hosted-pictures") * (has("--hosted-controls") + has(LISTS)) == 0);
        has("--hosted-controls") + has(LISTS)
    };
    // A model on this PC, in front and in the background, in Private mode too.
    for (route, settings, command) in [
        (bar as Pick, blind(), start("act")),
        (bar, blind(), start("guide")),
        (bar, sees(), start("guide")),
        (bar, private(blind()), start("act")),
        (bar, private(blind()), start("guide")),
        (bar, blind(), start("dry")),
        (bar, sees(), start("dry")),
        (bar, private(blind()), start("dry")),
        (handoff, blind(), start("dry")),
        (bar, blind(), covered()),
        (bar, private(blind()), covered()),
        (bar, direct(blind()), start("act")),
        (handoff, blind(), start("act")),
        (handoff, blind(), start("guide")),
        (handoff, private(blind()), start("act")),
        (handoff, direct(blind()), start("act")),
        (handoff, private(direct(blind())), start("act")),
    ] {
        assert_eq!(given(route, &settings, &command, &[]), 1, "{command}");
        assert_eq!(given(route, &settings, &command, &[(ALL, "1")]), 1);
        let covered = command["background"] == true || (settings.background_input && command["mode"] == "act");
        // Whoever turned pictures off once keeps captions, or the reason of today.
        let captions = [(LOCAL, "0"), (REMOTE, "0")];
        match covered {
            false => assert_eq!(given(route, &settings, &command, &captions), 0, "{command}"),
            true => assert!(pick(route, &settings, &command, None, &captions).is_err()),
        }
        let both = [(LOCAL, "0"), (REMOTE, "0"), (ALL, "1")];
        assert_eq!(given(route, &settings, &command, &both), 1);
        for off in ["0", "", "yes"] {
            match covered {
                false => assert_eq!(given(route, &settings, &command, &[(ALL, off)]), 0),
                true => assert_eq!(
                    pick(route, &settings, &command, None, &[(ALL, off)]).err(),
                    Some(why::WINDOW_CONTROLS_OFF)
                ),
            }
        }
    }
    // Never in place of a picture, or for the older worker that shows one step.
    for (route, settings, command, vars) in [
        (bar as Pick, sees(), start("act"), &[(ALL, "1")][..]),
        (bar, sees(), covered(), &[(ALL, "1")]),
        (bar, private(sees()), start("act"), &[(ALL, "1")]),
        (handoff, sees(), start("act"), &[(ALL, "1")]),
        (
            bar,
            blind(),
            start("guide"),
            &[(ALL, "1"), ("VAYUN_LOCAL_PREVIEW", "1")],
        ),
        (bar, hosted(), start("act"), &[(ALL, "1")]),
        (bar, hosted(), covered(), &[(ALL, "1")]),
        (handoff, hosted(), start("act"), &[(ALL, "1")]),
        (bar, hosted(), start("act"), &[(HOSTED, "0")]),
    ] {
        assert_eq!(given(route, &settings, &command, vars), 0, "{command} {vars:?}");
    }
    // A model elsewhere gets them once its pictures are off and lists are asked for.
    for (route, settings, command) in [
        (bar as Pick, hosted(), start("act")),
        (bar, hosted(), start("guide")),
        (bar, hosted(), start("dry")),
        (bar, hosted(), covered()),
        (bar, private(hosted()), covered()),
        (handoff, hosted(), start("act")),
        (handoff, direct(hosted()), start("act")),
    ] {
        assert_eq!(
            given(route, &settings, &command, &[(HOSTED, "0"), (ALL, "1")]),
            1,
            "{command}"
        );
    }
    // The steps of another agent have lists of their own.
    assert_eq!(given(steps, &blind(), &Value::Null, &[(ALL, "1")]), 0);
}

/// The bridge's reads gave both, so a picture brings the controls of its window. Never instead of the list, for a
/// dry run, or when somebody turned the controls off.
#[test]
fn a_model_with_pictures_gets_the_controls_of_each_window_too() {
    let sees = || saved("ollama/qwen3-vl:4b");
    let hosted = || saved("openai/offline-check");
    let live = || Settings {
        task_model: TaskModel::QwenOmni,
        ..hosted()
    };
    let private = |settings| Settings {
        private_mode: true,
        private_app: Some("Notes".into()),
        ..settings
    };
    let direct = |settings| Settings {
        background_input: true,
        ..settings
    };
    let numbers = |route: Pick, settings: &Settings, command: &Value, vars: Vars<'_>| {
        let launch = whole(route, settings, command, None, vars).unwrap();
        let has = |name: &str| launch.args.iter().filter(|arg| *arg == name).count();
        assert!(has(LISTS) == 0 && has("--hosted-controls") == 0, "{:?}", launch.args);
        // The worker knows its own kind, whatever stands in front of it.
        assert!(!native_agent::kind_of(&launch).args.iter().any(|arg| arg == NUMBERS));
        has(NUMBERS)
    };
    for (route, settings, command) in [
        (bar as Pick, sees(), start("act")),
        (bar, private(sees()), start("act")),
        (bar, sees(), covered()),
        (bar, private(sees()), covered()),
        (bar, direct(sees()), start("act")),
        (handoff, sees(), start("act")),
        (handoff, direct(sees()), start("act")),
        (bar, hosted(), start("act")),
        (bar, hosted(), start("guide")),
        (bar, private(hosted()), start("act")),
        (bar, hosted(), covered()),
        (bar, live(), start("act")),
        (bar, live(), covered()),
        (handoff, hosted(), start("act")),
        (handoff, hosted(), start("guide")),
        (handoff, private(hosted()), start("act")),
        (handoff, direct(hosted()), start("act")),
        (handoff, live(), start("act")),
    ] {
        assert_eq!(numbers(route, &settings, &command, &[]), 1, "{settings:?} {command}");
        for off in ["0", "", "yes"] {
            let vars = [("VAYUN_WINDOW_CONTROLS", off)];
            assert_eq!(numbers(route, &settings, &command, &vars), 0, "{command}");
        }
        let private = settings.private_mode;
        let keep_on = Settings {
            pause_on_input: false,
            ..settings
        };
        assert_eq!(numbers(route, &keep_on, &command, &[]), 1, "{private}");
    }
    for (route, command) in [(bar as Pick, start("dry")), (handoff, start("dry"))] {
        assert_eq!(numbers(route, &hosted(), &command, &[]), 0, "{command}");
    }
}
