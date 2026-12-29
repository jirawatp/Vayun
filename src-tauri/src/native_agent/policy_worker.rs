//! The worker for `VAYUN_TASK_POLICY`. Its launch has no executable, no key
//! and no input path. The mode and the instruction come with each command, so
//! one worker keeps the conversation of the one task that the policy allows.
use super::{policy::Session, private_drive, reply, Invocation};
use crate::{agent::Route, providers, settings::Settings, task_policy::BLOCKED};
use serde_json::Value;
use std::{ffi::OsStr, path::Path};

pub(super) const FLAG: &str = "--task-policy";

pub(crate) fn requested(launch: &Invocation) -> bool {
    launch.args.iter().any(|v| v == FLAG)
}

/// The picked app, if these are the arguments of such a worker and nothing else.
pub(super) fn app(launch: &Invocation) -> Option<&str> {
    let [native, flag, app, tail @ ..] = launch.args.as_slice() else {
        return None;
    };
    let worded = match tail {
        [] => true,
        [tag] => reply::tagged(tag).is_some(),
        _ => false,
    };
    let plain = launch.program.as_os_str().is_empty() && native == "--native-agent" && flag == FLAG;
    (plain && worded && private_drive::valid_name(app)).then_some(app)
}

/// The model and the base of its address, which `Session` compares with the policy's origin.
pub(super) fn model(launch: &Invocation) -> Option<(&str, &str)> {
    let (id, model, own) = match launch.env.as_slice() {
        [(p, id), (m, model)] if p == "VAYUN_PROVIDER" && m == "VAYUN_MODEL" => (id, model, None),
        [(p, id), (m, model), (a, base)]
            if p == "VAYUN_PROVIDER" && m == "VAYUN_MODEL" && a == providers::ADDRESS_VARIABLE =>
        {
            (id, model, Some(base.as_str()))
        }
        _ => return None,
    };
    let base = match (id.as_str(), own) {
        ("ollama" | "lmstudio", None) => providers::find(id)?.address.as_deref()?,
        ("custom", Some(base)) if crate::decision::validate("custom", base, model).is_ok() => base,
        _ => return None,
    };
    // Ollama forwards the models with this word in their names. A key pasted as a name goes nowhere.
    let name = model.to_ascii_lowercase();
    (crate::decision::valid_model(model) && !name.contains("cloud") && !name.starts_with("sk-"))
        .then_some((model, base))
}

/// Whether the launcher or the person set a key for a server of their own. The worker never sends one, but such a
/// server is not the keyless one that the policy asks for.
fn keyed(saved: &Settings) -> bool {
    use crate::{keys, login_env};
    saved.model.provider == "custom"
        && keys::key_variable("custom")
            .is_some_and(|name| keys::find_key(name, &login_env::lookup, &keys::SystemVault).is_some())
}

/// Why there is no worker is said in the policy's own words.
pub(crate) fn choose(dir: &Path, raw: &OsStr, saved: &Settings) -> Route {
    choose_with(dir, raw, saved, keyed(saved))
}

fn choose_with(dir: &Path, raw: &OsStr, saved: &Settings, keyed: bool) -> Route {
    let mut launch = Invocation {
        program: Default::default(),
        cwd: dir.to_path_buf(),
        args: vec![
            "--native-agent".into(),
            FLAG.into(),
            saved.shared_app().unwrap_or_default().into(),
        ],
        env: saved.model.env().into_iter().collect(),
    };
    let own = saved.address_env(&crate::login_env::lookup);
    launch
        .env
        .extend(own.map(|(name, base)| (name, base.trim().to_owned())));
    // The policy itself comes first: a broken one says so whatever else is wrong.
    let base = model(&launch).map(|(_, base)| base).unwrap_or_default();
    Session::bind(raw, saved.shared_app(), base, keyed)?;
    let launch = reply::bind(launch, saved.language).ok_or(BLOCKED)?;
    bind(&launch, raw)?;
    Ok(launch)
}

pub(super) fn from_environment(launch: &Invocation) -> Result<Session, &'static str> {
    if !requested(launch) {
        return Err(BLOCKED);
    }
    bind(launch, &std::env::var_os("VAYUN_TASK_POLICY").ok_or(BLOCKED)?)
}

pub(super) fn bind(launch: &Invocation, raw: &OsStr) -> Result<Session, &'static str> {
    let app = app(launch).ok_or(BLOCKED)?;
    let (_, base) = model(launch).ok_or(BLOCKED)?;
    Session::bind(raw, Some(app), base, false)
}

/// A new request or a follow-up as this worker takes it, without notes and language. What a page says of the turns
/// before is left out: the worker has them itself.
pub(crate) fn admitted(command: &Value, mode: &str) -> bool {
    if !matches!(mode, "act" | "guide" | "dry") {
        return false;
    }
    if command["type"] != "follow_up" {
        return super::overlay_start(command, mode);
    }
    let mut start = command.clone();
    let Some(fields) = start.as_object_mut() else {
        return false;
    };
    for earlier in ["previous_request", "previous_summary"] {
        if fields.remove(earlier).is_some_and(|text| !text.is_string()) {
            return false;
        }
    }
    if fields.contains_key("mode") || fields.contains_key("background") {
        return false;
    }
    fields.insert("type".into(), "start".into());
    fields.insert("mode".into(), mode.into());
    super::overlay_start(&start, mode)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{language::Language, model_ref::ModelRef};
    use serde_json::json;

    const RAW: &str = r#"{"app":"Notes","actions":["tree","image"],"model_origin":"http://localhost:11434"}"#;

    fn saved(model: &str, address: Option<&str>) -> Settings {
        Settings {
            model: ModelRef::parse(model).unwrap(),
            custom_address: address.map(str::to_owned),
            private_mode: true,
            private_app: Some("Notes".into()),
            ..Settings::default()
        }
    }

    fn pick(raw: &str, saved: &Settings, keyed: bool) -> Route {
        choose_with(Path::new("app"), OsStr::new(raw), saved, keyed)
    }

    #[test]
    fn a_keyless_server_of_the_persons_own_is_as_good_as_ollama_and_lm_studio() {
        let at = |origin: &str| RAW.replace("http://localhost:11434", origin);
        for (model, address, origin) in [
            ("ollama/qwen3-vl:4b", None, "http://localhost:11434"),
            ("lmstudio/gemma", None, "http://localhost:1234"),
            (
                "custom/own",
                Some(" http://127.0.0.1:8080/v1 "),
                "http://127.0.0.1:8080",
            ),
            (
                "custom/own",
                Some("https://localhost:8443/v1"),
                "https://localhost:8443",
            ),
        ] {
            let settings = saved(model, address);
            let launch = pick(&at(origin), &settings, false).unwrap();
            assert_eq!(launch.args, ["--native-agent", FLAG, "Notes"]);
            assert!(requested(&launch) && launch.program.as_os_str().is_empty());
            let (name, base) = super::model(&launch).unwrap();
            assert_eq!((name, base), (&*settings.model.model, &*format!("{origin}/v1")));
            assert!(!format!("{:?}", launch.env).to_lowercase().contains("key"));
            // The address must be the policy's own, to the port, and no key may be set for it.
            assert_eq!(pick(&at("http://localhost:9"), &settings, false).err(), Some(BLOCKED));
            assert_eq!(pick(&at(origin), &settings, true).err(), Some(BLOCKED));
        }
        for (model, address) in [
            ("custom/own", None),
            ("custom/own", Some("http://localhost:11434/")),
            ("custom/own", Some("http://localhost:11434@remote.invalid/v1")),
            ("custom/own", Some("http://localhost:11434/v1?url=elsewhere")),
            ("custom/own", Some("https://remote.invalid/v1")),
            ("ollama/remote-Cloud", None),
            ("openai/own", None),
        ] {
            let refused = pick(RAW, &saved(model, address), false).err();
            assert_eq!(refused, Some(BLOCKED), "{model} {address:?}");
        }
    }

    #[test]
    fn the_app_is_the_one_picked_in_private_mode_and_a_worker_has_no_other_argument() {
        let settings = saved("ollama/own", None);
        for (mode, app) in [
            (false, Some("Notes")),
            (true, None),
            (true, Some("notes")),
            (true, Some("Mail")),
        ] {
            let settings = Settings {
                private_mode: mode,
                private_app: app.map(str::to_owned),
                ..settings.clone()
            };
            assert_eq!(pick(RAW, &settings, false).err(), Some(BLOCKED), "{mode} {app:?}");
        }
        for raw in ["", "{", r#"{"app":"Notes"}"#] {
            assert_eq!(pick(raw, &settings, false).err(), Some(crate::task_policy::INVALID));
        }
        let thai = Settings {
            language: Language::Thai,
            ..settings
        };
        let launch = pick(RAW, &thai, false).unwrap();
        assert_eq!(launch.args[3..], ["--reply-language=th"]);
        assert!(bind(&launch, OsStr::new(RAW)).is_ok());
        for extra in ["--no-pause-on-input", "--reply-language=th", "--local-act"] {
            let mut altered = launch.clone();
            altered.args.push(extra.into());
            assert_eq!(bind(&altered, OsStr::new(RAW)).err(), Some(BLOCKED));
        }
        for more in [
            ("VAYUN_API_BASE", "http://localhost:11434/v1"),
            ("VAYUN_API_KEY", "none"),
        ] {
            let mut altered = launch.clone();
            altered.env.push((more.0.into(), more.1.into()));
            assert_eq!(bind(&altered, OsStr::new(RAW)).err(), Some(BLOCKED));
        }
    }

    #[test]
    fn a_follow_up_is_read_like_a_new_request_and_brings_no_mode_of_its_own() {
        let start = |mode: &str| {
            json!({"dir":"command","type":"start","task":"t","mode":mode,"text":"What is open?",
                "ui":["confirm_picture"]})
        };
        let next = json!({"dir":"command","type":"follow_up","task":"t","text":"And now?","ui":["confirm_picture"],
            "previous_request":"What is open?","previous_summary":"x".repeat(9000)});
        for mode in ["act", "guide", "dry"] {
            assert!(admitted(&start(mode), mode) && admitted(&next, mode));
            assert!(!admitted(&start(mode), "background"));
        }
        assert!(!admitted(&start("act"), "guide"));
        for (field, value) in [
            ("mode", json!("act")),
            ("background", json!(false)),
            ("steer", json!(true)),
            ("early", json!(true)),
            ("notes", json!({"Notes":["One"]})),
            ("text", json!(" ")),
            ("ui", json!([])),
            ("previous_summary", json!(1)),
        ] {
            let mut bad = next.clone();
            bad[field] = value;
            assert!(!admitted(&bad, "act"), "{field}");
        }
    }
}
