//! **Visible pixels only**, from the saved setting to the chosen worker. The
//! same worker runs, with one word more, or the request gets a reason before
//! anything was asked.
use super::*;
use crate::model_ref::ModelRef;
use crate::native_agent::{NUMBERS, PIXELS};
use serde_json::json;

type Pick = fn(&Ask<'_>) -> Route;

fn drive_steps(ask: &Ask<'_>) -> Route {
    drive(
        ask,
        DriveCall {
            plain: true,
            live: false,
        },
    )
}

fn pick(route: Pick, saved: &Settings, command: &Value, vars: &[(&str, &str)]) -> Route {
    choose(
        &Ask {
            dir: Path::new("app"),
            saved,
            command,
            pending: None,
            fake: false,
            voiced: false,
            var: &|name| {
                let found = vars.iter().find(|(key, _)| *key == name);
                found.map(|(_, value)| OsString::from(*value))
            },
        },
        route,
    )
}

fn start(mode: &str) -> Value {
    json!({"dir":"command","type":"start","task":"t","mode":mode,"text":"What is open?","ui":["confirm_picture"]})
}

fn covered() -> Value {
    let mut command = start("act");
    command["background"] = true.into();
    command
}

/// Models with and without pictures on this PC and elsewhere, the realtime
/// ones, and each of them in Private mode.
fn everyone() -> Vec<Settings> {
    let mut all = Vec::new();
    for model in ["ollama/qwen3-vl:4b", "ollama/llama3.2", "openai/offline-check"] {
        for task_model in [TaskModel::Configured, TaskModel::QwenOmni] {
            for private_mode in [false, true] {
                all.push(Settings {
                    model: ModelRef::parse(model).unwrap(),
                    task_model,
                    private_mode,
                    private_app: private_mode.then(|| "Notes".into()),
                    mcp_enabled: true,
                    pixels_only: true,
                    ..Settings::default()
                });
            }
        }
    }
    all
}

#[test]
fn every_worker_in_front_is_the_same_one_and_knows_the_setting() {
    let mut chosen = 0;
    for on in everyone() {
        for pause_on_input in [true, false] {
            let on = Settings {
                pause_on_input,
                ..on.clone()
            };
            let off = Settings {
                pixels_only: false,
                ..on.clone()
            };
            let steps = (drive_steps as Pick, Value::Null);
            let modes = ["act", "guide", "dry"].map(start);
            let asked = modes
                .iter()
                .flat_map(|command| [(bar as Pick, command.clone()), (handoff, command.clone())]);
            for (route, command) in asked.chain([steps]) {
                let with = pick(route, &on, &command, &[]).expect("a worker");
                let without = pick(route, &off, &command, &[]).expect("a worker");
                assert!(!without.args.iter().any(|arg| arg == PIXELS));
                assert_eq!(
                    with.args.iter().filter(|arg| *arg == PIXELS).count(),
                    1,
                    "{:?}",
                    with.args
                );
                assert_eq!(native_agent::kind_of(&with), native_agent::kind_of(&without));
                // What the agent asks of a worker's arguments as they are.
                assert_eq!(
                    native_agent::supports_local(&with),
                    native_agent::supports_local(&without)
                );
                // Its pictures bring no controls, and nothing else is different.
                assert!(!with.args.iter().any(|arg| arg == NUMBERS), "{:?}", with.args);
                let mut rest = with.clone();
                rest.args.retain(|arg| arg != PIXELS);
                let mut same = without.clone();
                same.args.retain(|arg| arg != NUMBERS);
                assert_eq!(rest, same);
                chosen += 1;
            }
        }
    }
    assert_eq!(chosen, 12 * 2 * 7);
}

#[test]
fn the_special_requests_of_the_bar_know_it_too() {
    let saved = Settings {
        model: ModelRef::parse("ollama/qwen3-vl:4b").unwrap(),
        pixels_only: true,
        ..Settings::default()
    };
    let marked = |route: Route| route.expect("a worker").args.iter().any(|arg| arg == PIXELS);
    assert!(marked(pick(bar, &saved, &start("act"), &[("VAYUN_AGENT", "classic")])));
    let _on = locator::eye::Switches::on();
    for (text, last) in [
        ("/locate Notes | Save", "--local-visual"),
        ("/locate-click Notes | Save", locator::CLICK),
        (r#"/watch_and_click {"app":"Notes","target":"Save"}"#, locator::WATCH),
    ] {
        let mut search = start("act");
        search["text"] = text.into();
        let launch = pick(bar, &saved, &search, &[]).expect("a worker");
        // The kind of search stays the last word.
        assert_eq!(launch.args.last().unwrap(), last);
        assert!(marked(Ok(launch)));
    }
}

/// The local tools look at pixels alone, so they stay on offer.
#[test]
fn a_model_hears_of_the_local_tools_all_the_same() {
    let _on = locator::eye::Switches::on();
    let mut offered = 0;
    for on in everyone().into_iter().filter(|saved| !saved.private_mode) {
        let launch = pick(bar, &on, &start("act"), &[("VAYUN_NATIVE_LOCATOR", "1")]).expect("a worker");
        let off = Settings {
            pixels_only: false,
            ..on
        };
        let plain = pick(bar, &off, &start("act"), &[("VAYUN_NATIVE_LOCATOR", "1")]).expect("a worker");
        let tools = |launch: &Invocation| launch.args.last().is_some_and(|arg| arg == locator::PLANNER);
        assert_eq!(tools(&launch), tools(&plain));
        assert!(launch.args.iter().any(|arg| arg == PIXELS));
        offered += usize::from(tools(&launch));
    }
    assert!(offered >= 3, "{offered}");
}

/// The reason names both settings, and comes before every other one.
#[test]
fn a_covered_window_is_refused_before_any_question() {
    for on in everyone() {
        let direct = Settings {
            background_input: true,
            ..on.clone()
        };
        for vars in [
            &[][..],
            &[("VAYUN_NATIVE_BACKGROUND_INPUT", "0")],
            &[("VAYUN_NATIVE_BACKGROUND_READ", "1")],
            &[("VAYUN_NATIVE_BACKGROUND_READ", "0")],
        ] {
            for (route, saved, command) in [
                (bar as Pick, &on, covered()),
                (bar, &direct, covered()),
                (bar, &direct, start("act")),
                (handoff, &direct, start("act")),
                (drive_steps, &direct, Value::Null),
            ] {
                assert_eq!(
                    pick(route, saved, &command, vars).err(),
                    Some(why::PIXELS_BACKGROUND),
                    "{} {vars:?}",
                    saved.model.model
                );
                let off = Settings {
                    pixels_only: false,
                    ..saved.clone()
                };
                assert_ne!(pick(route, &off, &command, vars).err(), Some(why::PIXELS_BACKGROUND));
            }
        }
        // Neither sends any input, so the other setting has no say in them.
        for mode in ["guide", "dry"] {
            for route in [bar as Pick, handoff] {
                assert!(pick(route, &direct, &start(mode), &[]).is_ok());
            }
        }
    }
    for part in [
        "Visible pixels only",
        "Send input directly to controls (Windows)",
        "Settings",
    ] {
        assert!(why::PIXELS_BACKGROUND.contains(part));
    }
}
