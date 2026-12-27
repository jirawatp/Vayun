//! "My language" in Settings: the language the person speaks and writes to Vayun in. Automatic, the default,
//! leaves each model to guess as before. A picked language goes to the bridge as `language` on each request (the task
//! model is told to answer in it) and on the cloud voice switch (each voice's speech recognition is told it).

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Language {
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "th")]
    Thai,
    #[serde(rename = "zh-CN")]
    SimplifiedChinese,
    #[serde(rename = "ja")]
    Japanese,
    #[serde(rename = "ko")]
    Korean,
    #[serde(rename = "es")]
    Spanish,
    #[serde(rename = "fr")]
    French,
    #[serde(rename = "de")]
    German,
}

impl Language {
    /// The tag the bridge reads (`bridge/openskydive_bridge/languages.py`), or None for Automatic.
    pub fn tag(self) -> Option<&'static str> {
        Some(match self {
            Language::Auto => return None,
            Language::English => "en",
            Language::Thai => "th",
            Language::SimplifiedChinese => "zh-CN",
            Language::Japanese => "ja",
            Language::Korean => "ko",
            Language::Spanish => "es",
            Language::French => "fr",
            Language::German => "de",
        })
    }
}

/// A language this version does not know (a file from a newer one) reads as Automatic, and the rest of the file is
/// kept.
pub fn language_or_auto<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Language, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// The language a line goes with: the person's pick, but none for a task another agent asked for (MCP, a remote
/// client), which is in that agent's words.
pub fn for_request(from_another_agent: bool, picked: Language) -> Language {
    if from_another_agent {
        Language::Auto
    } else {
        picked
    }
}

/// The line for the bridge with the picked language on it: a request (`start`, `follow_up`) or cloud voice turned
/// on. Any other line, or Automatic, goes as it came, and a `language` the page put on a line is never trusted: the
/// core's own setting replaces it, or takes it away.
pub fn with_language(line: String, language: Language) -> String {
    // An escaped key such as langu\u0061ge is still "language" after parsing.
    // Keep the cheap path for PCM and other lines without JSON escapes.
    if language == Language::Auto && !line.contains("\"language\"") && !line.contains("\\u") {
        return line; // most lines (each voice_pcm among them) are not parsed at all
    }
    let Ok(Value::Object(mut command)) = serde_json::from_str::<Value>(&line) else { return line };
    let takes = match command.get("type").and_then(Value::as_str) {
        Some("start" | "follow_up") => true,
        Some("set_live_voice") => command.get("on") == Some(&Value::Bool(true)),
        _ => false,
    };
    if !takes {
        return line;
    }
    match language.tag() {
        Some(tag) => command.insert("language".into(), json!(tag)),
        None if command.contains_key("language") => command.remove("language"),
        None => return line,
    };
    Value::Object(command).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(line: &str) -> Value {
        serde_json::from_str(line).unwrap()
    }

    const START: &str = r#"{"dir":"command","type":"start","task":"t1","text":"Export","mode":"act"}"#;

    #[test]
    fn a_request_and_cloud_voice_carry_the_picked_language() {
        let follow_up = r#"{"dir":"command","type":"follow_up","task":"t1","text":"继续"}"#;
        let voice = r#"{"dir":"command","type":"set_live_voice","on":true,"voice_provider":"openai"}"#;
        assert_eq!(parsed(&with_language(START.into(), Language::English))["language"], "en");
        assert_eq!(parsed(&with_language(START.into(), Language::Thai))["language"], "th");
        assert_eq!(parsed(&with_language(follow_up.into(), Language::SimplifiedChinese))["language"], "zh-CN");
        assert_eq!(parsed(&with_language(voice.into(), Language::Japanese))["language"], "ja");
        assert_eq!(parsed(&with_language(START.into(), Language::English))["text"], "Export");
    }

    #[test]
    fn escaped_field_names_cannot_set_the_response_language() {
        for kind in ["start", "follow_up", "set_live_voice"] {
            let wire = format!(r#"{{"dir":"command","type":"{kind}","on":true,"langu\u0061ge":"de"}}"#);
            let remote = with_language(wire.clone(), for_request(true, Language::English));
            assert!(parsed(&remote).get("language").is_none());
            assert!(parsed(&with_language(wire.clone(), Language::Auto)).get("language").is_none());
            assert_eq!(parsed(&with_language(wire, Language::English))["language"], "en");
        }
    }

    #[test]
    fn automatic_sends_no_language_and_the_page_cannot_name_one() {
        assert_eq!(with_language(START.into(), Language::Auto), START);
        let named = r#"{"dir":"command","type":"start","task":"t1","text":"x","mode":"act","language":"fr"}"#;
        assert!(parsed(&with_language(named.into(), Language::Auto)).get("language").is_none());
        assert_eq!(parsed(&with_language(named.into(), Language::German))["language"], "de");
    }

    #[test]
    fn a_task_another_agent_asked_for_is_not_tagged_with_the_person_s_language() {
        assert_eq!(for_request(true, Language::SimplifiedChinese), Language::Auto);
        assert_eq!(for_request(false, Language::SimplifiedChinese), Language::SimplifiedChinese);
    }

    #[test]
    fn other_lines_go_as_they_came() {
        for line in [
            r#"{"dir":"command","type":"stop","task":"t1"}"#,
            r#"{"dir":"command","type":"set_live_voice","on":false,"why":"switch"}"#,
            r#"{"dir":"command","type":"voice_pcm","pcm":"AAA="}"#,
            "not json",
        ] {
            assert_eq!(with_language(line.into(), Language::English), line);
        }
    }

    #[test]
    fn every_language_has_the_tag_the_bridge_reads() {
        let all = [
            (Language::English, "en"),
            (Language::Thai, "th"),
            (Language::SimplifiedChinese, "zh-CN"),
            (Language::Japanese, "ja"),
            (Language::Korean, "ko"),
            (Language::Spanish, "es"),
            (Language::French, "fr"),
            (Language::German, "de"),
        ];
        for (language, tag) in all {
            assert_eq!(language.tag(), Some(tag));
            assert_eq!(serde_json::to_value(language).unwrap(), tag);
        }
        assert_eq!(Language::Auto.tag(), None);
        let bridge = include_str!("../../bridge/openskydive_bridge/languages.py");
        for (_, tag) in all {
            assert!(bridge.contains(&format!("\"{tag}\": Language(")), "the bridge does not know {tag}");
        }
    }
}
