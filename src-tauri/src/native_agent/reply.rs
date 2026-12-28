//! A language belongs to one in-process overlay worker. Never read an
//! instruction, model name or address from the page to construct it.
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
            "text" | "previous_request" | "previous_summary" => value.as_str().is_some_and(|s| s.len() <= 4096),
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
    super::follow_up_model(launch)?;
    verify(language(launch)?, message)?;
    message.as_object_mut()?.remove("language")?;
    Some(())
}

pub(crate) fn bind(mut launch: Invocation, selected: Language) -> Option<Invocation> {
    if let Some(tag) = selected.tag() {
        // Only a validated built-in loopback worker may gain this marker.
        // No environment change, no subprocess and no arbitrary string.
        super::follow_up_model(&launch)?;
        launch.args.push(format!("{PREFIX}{tag}"));
    }
    Some(launch)
}

pub(super) fn marked(launch: &Invocation) -> bool {
    launch.args.iter().any(|arg| arg.starts_with("--reply-language"))
}

pub(super) fn language(launch: &Invocation) -> Option<Language> {
    match launch.args.as_slice() {
        [base, flag]
            if base == "--native-agent"
                && matches!(flag.as_str(), "--local-visual" | "--local-preview" | "--local-dry" | "--local-act") =>
        {
            Some(Language::Auto)
        }
        [base, flag, marker]
            if base == "--native-agent"
                && matches!(flag.as_str(), "--local-visual" | "--local-preview" | "--local-dry" | "--local-act") =>
        {
            let tag = marker.strip_prefix(PREFIX)?;
            LANGUAGES
                .iter()
                .find(|(lang, _)| lang.tag() == Some(tag))
                .map(|(lang, _)| *lang)
        }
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
