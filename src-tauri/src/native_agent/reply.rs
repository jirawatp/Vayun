//! A language belongs to one in-process overlay worker. Never read an
//! instruction, model name or address from the page to construct it.
use super::planner::limits::REQUEST_BYTES;
use crate::{backend::Invocation, language::Language};
use serde_json::Value;
use std::borrow::Cow;

const PREFIX: &str = "--reply-language=";
const LANGUAGES: [(Language, &str); 8] = [
    (Language::English, "English"),
    (Language::Thai, "Thai"),
    (Language::SimplifiedChinese, "Simplified Chinese"),
    (Language::Japanese, "Japanese"),
    (Language::Korean, "Korean"),
    (Language::Spanish, "Spanish"),
    (Language::French, "French"),
    (Language::German, "German"),
];

// Preserve the exact checks on the untagged command. Only the field
// inserted by Core can be stripped. Auto, null and unknown are distinct.
fn verify(expected: Language, command: &Value) -> Option<()> {
    let Some(tag) = expected.tag() else {
        return command.get("language").is_none().then_some(());
    };
    if command.get("language")?.as_str()? != tag
        || !matches!(command["type"].as_str(), Some("start" | "follow_up"))
        || command["dir"] != "command"
        || !command.as_object()?.iter().all(|(key, value)| match key.as_str() {
            "dir" | "type" | "language" | "task" | "mode" => value.as_str().is_some_and(|s| s.len() <= 256),
            "text" | "previous_request" | "previous_summary" => {
                value.as_str().is_some_and(|s| s.len() <= REQUEST_BYTES)
            }
            "background" => value == false,
            "ui" => value
                .as_array()
                .is_some_and(|a| matches!(a.as_slice(), [v] if v == "confirm_picture")),
            _ => false,
        })
    {
        return None;
    }
    Some(())
}

pub(crate) fn request(expected: Language, command: &Value) -> Option<Cow<'_, Value>> {
    verify(expected, command)?;
    if expected == Language::Auto {
        return Some(Cow::Borrowed(command));
    }
    let mut plain = command.clone();
    plain.as_object_mut()?.remove("language");
    Some(Cow::Owned(plain))
}

// Engine owns its message, so verify and consume the marker without
// allocating a second copy of the goal and recap.
pub(super) fn consume(launch: &Invocation, message: &mut Value) -> Option<()> {
    if !marked(launch) {
        return Some(());
    }
    accepts_marker(launch)?;
    verify(language(launch)?, message)?;
    message.as_object_mut()?.remove("language")?;
    Some(())
}

pub(crate) fn bind(mut launch: Invocation, selected: Language) -> Option<Invocation> {
    if let Some(tag) = selected.tag() {
        accepts_marker(&launch)?;
        launch.args.push(format!("{PREFIX}{tag}"));
    }
    Some(launch)
}

// A saved language can accompany either approved bar route. The cloud
// transport gets no local follow-up privileges, even with this marker.
pub(super) fn accepts_marker(launch: &Invocation) -> Option<()> {
    #[cfg(all(windows, feature = "native-runtime"))]
    if super::policy_worker::requested(launch) {
        return super::policy_worker::app(launch).map(|_| ());
    }
    if launch
        .args
        .get(1)
        .is_some_and(|flag| matches!(flag.as_str(), "--cloud-bar" | "--realtime-bar"))
    {
        super::supports_cloud(launch).then_some(())
    } else if super::private_bar::requested(launch) {
        super::private_bar::scope(launch).map(|_| ())
    } else if super::private_bar::plain(launch).is_some() {
        Some(())
    } else if super::background_drive::bar(launch) {
        super::visual_model(launch).map(|_| ())
    } else {
        super::follow_up_model(launch).map(|_| ())
    }
}

pub(super) fn marked(launch: &Invocation) -> bool {
    launch.args.iter().any(|arg| arg.starts_with("--reply-language"))
}

// Exactly one tag of the fixed list.
pub(super) fn tagged(marker: &str) -> Option<Language> {
    let tag = marker.strip_prefix(PREFIX)?;
    LANGUAGES
        .iter()
        .find(|(lang, _)| lang.tag() == Some(tag))
        .map(|(lang, _)| *lang)
}

pub(super) fn language(launch: &Invocation) -> Option<Language> {
    if let Some(worker) = super::hosted::worker(launch) {
        return (!worker.origin.remote()).then_some(worker.language);
    }
    let supported = |flag: &str| {
        matches!(
            flag,
            "--local-visual" | "--local-preview" | "--local-dry" | "--local-act"
        ) || (cfg!(all(windows, feature = "native-runtime"))
            && matches!(
                flag,
                super::background_drive::BAR
                    | super::background_drive::GESTURE_BAR
                    | super::background_drive::EDITOR_BAR
                    | super::background_drive::MULTI_EDITOR_BAR
            ))
    };
    let tail = match launch.args.as_slice() {
        [base, flag]
            if cfg!(all(windows, feature = "native-runtime"))
                && base == "--native-agent"
                && matches!(
                    flag.as_str(),
                    super::background_drive::HANDOFF
                        | super::background_drive::HANDOFF_EDITOR
                        | super::background_drive::HANDOFF_MULTI_EDITOR
                ) =>
        {
            return Some(Language::Auto);
        }
        [base, flag, app, tail @ ..]
            if cfg!(all(windows, feature = "native-runtime"))
                && base == "--native-agent"
                && matches!(flag.as_str(), "--private-visual" | "--task-policy")
                && super::private_drive::valid_name(app) =>
        {
            tail
        }
        [base, flag, tail @ ..] if base == "--native-agent" && supported(flag) => tail,
        _ => return None,
    };
    match tail {
        [] => Some(Language::Auto),
        [marker] => tagged(marker),
        _ => None,
    }
}

pub(super) fn name(launch: &Invocation) -> Option<&'static str> {
    let selected = language(launch)?;
    LANGUAGES
        .iter()
        .find(|(lang, _)| *lang == selected)
        .map(|(_, name)| *name)
}
