//! Select only app notes explicitly named in this Windows bar instruction.
//! The caller authenticates the source and validates the stripped command.
use super::commitment::word_char;
use crate::notes::{MAX_APPS, MAX_CHARS, MAX_NOTES};
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::sync::LazyLock;

const MAX_SELECTED_BYTES: usize = 4096;

fn plain(text: &str) -> bool {
    super::preview_goal(text)
        && text.trim() == text
        && !text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

// Python app_notes._names uses (?<!\w)literal(?!\w), including for
// names ending in punctuation. Do not guess Unicode character classes.
fn boundary(adjacent: Option<&u8>) -> Result<bool, ()> {
    match adjacent {
        None => Ok(true),
        Some(b) if b.is_ascii() => Ok(!b.is_ascii_alphanumeric() && *b != b'_'),
        _ => Err(()),
    }
}

// Outside ASCII, accept only uncased letters, numbers and their marks.
// Exclude invisible format characters and marks-only names. Python 3.12's
// IGNORECASE then leaves the non-ASCII spelling intact, without normalization.
fn caseless_name(app: &str) -> bool {
    static SUPPORTED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"\A(?:[\x20-\x7e]|[[[\pL\pM\pN]&&\p{Age=15.0}]",
            r"--[\p{Cased}\p{Default_Ignorable_Code_Point}]])+\z"
        ))
        .expect("uncased app names")
    });
    SUPPORTED.is_match(app) && app.chars().any(|c| !c.is_ascii() && word_char(c))
}

fn names(text: &str, app: &str, unicode: bool) -> Result<bool, ()> {
    let bytes = text.as_bytes();
    let mut found = false;
    // An invalid occurrence can overlap a valid one, as in "ax-x-x"
    // for the app "x-x". Check each start, then both literal edges.
    for (i, candidate) in bytes.windows(app.len()).enumerate() {
        if candidate.eq_ignore_ascii_case(app.as_bytes()) {
            if unicode {
                let before = text.get(..i).ok_or(())?;
                let after = text.get(i + app.len()..).ok_or(())?;
                if !before.ends_with(word_char) && !after.starts_with(word_char) {
                    return Ok(true);
                }
                continue;
            }
            let before = boundary(i.checked_sub(1).and_then(|n| bytes.get(n)))?;
            let after = boundary(bytes.get(i + app.len()))?;
            found |= before && after;
        }
    }
    Ok(found)
}

/// Err means the command cannot use this profile. Ok(None) means every
/// entry was checked and no notes belong to this particular instruction.
pub(crate) fn select(command: &Value) -> Result<Option<Value>, ()> {
    checked(command, false)
}

/// The authenticated local bar can also compare Unicode word boundaries.
/// The fields, storage limits and selected-note budget stay identical.
pub(crate) fn select_local(command: &Value) -> Result<Option<Value>, ()> {
    if command["text"].as_str().is_some_and(str::is_ascii)
        && command["notes"]
            .as_object()
            .is_some_and(|notes| notes.len() <= MAX_APPS && notes.keys().all(|app| app.is_ascii()))
    {
        return select(command);
    }
    checked(command, true)
}

fn checked(command: &Value, unicode: bool) -> Result<Option<Value>, ()> {
    let start = match command["type"].as_str() {
        Some("start") => true,
        Some("follow_up") => false,
        _ => return Err(()),
    };
    let text = command["text"].as_str().ok_or(())?;
    if command["dir"] != "command"
        || !command.as_object().ok_or(())?.keys().all(|key| match key.as_str() {
            "dir" | "type" | "task" | "text" | "ui" | "language" | "notes" => true,
            "mode" | "background" => start,
            "steer" | "previous_request" | "previous_summary" => !start,
            _ => false,
        })
        || !super::preview_goal(text)
        || text.trim() != text
        // Python IGNORECASE can equate these with ASCII letters.
        || text.contains(['İ', 'ı', 'ſ', 'K'])
    {
        return Err(());
    }
    let notes = command["notes"].as_object().ok_or(())?;
    if !(1..=MAX_APPS).contains(&notes.len()) {
        return Err(());
    }
    let mut seen = HashSet::with_capacity(notes.len());
    let mut selected = Map::new();
    for (app, entries) in notes {
        let list = entries.as_array().ok_or(())?;
        if app.len() > 256
            || !(app.is_ascii() || unicode && caseless_name(app))
            || !plain(app)
            || !seen.insert(app.to_ascii_lowercase())
            || !(1..=MAX_NOTES).contains(&list.len())
            || !list.iter().all(|entry| {
                entry
                    .as_str()
                    .is_some_and(|s| s.len() <= MAX_CHARS * 4 && s.chars().count() <= MAX_CHARS && plain(s))
            })
        {
            return Err(());
        }
        if names(text, app, unicode)? {
            selected.insert(app.clone(), entries.clone());
        }
    }
    if selected.is_empty() {
        return Ok(None);
    }
    if serde_json::to_vec(&selected).map_err(|_| ())?.len() > MAX_SELECTED_BYTES {
        return Err(());
    }
    Ok(Some(Value::Object(selected)))
}

/// Keep the existing strict selectors. Do not copy unused note bodies
/// or allow another unverified command field to be dropped.
pub(crate) fn without_notes(command: &Value) -> Option<Value> {
    Some(Value::Object(
        command
            .as_object()?
            .iter()
            .filter(|(key, _)| key.as_str() != "notes")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn start(text: &str) -> Value {
        json!({"dir":"command","type":"start","task":"t","mode":"dry","text":text,
            "ui":["confirm_picture"], "notes":{"Mail":["One","Two"],"C++":["Three"],"x-x":["Four"]}})
    }

    #[test]
    fn names_are_case_insensitive_literals_with_two_nonword_edges() {
        let command = start("ช่วยร่างใน (mAiL), C++ และ ax-x-x");
        assert!(matches!(select(&command), Ok(Some(notes)) if notes == command["notes"]));
        let command = start("Email MAILBOX _Mail Mail_ Mail5 C++17 C+# ax-x");
        assert!(matches!(select(&command), Ok(None)));
        let command = start("Mail, then MAIL.");
        assert!(matches!(select(&command), Ok(Some(notes)) if notes == json!({"Mail":["One","Two"]})));
    }

    #[test]
    fn only_the_current_text_can_nominate_an_app() {
        let mut command = json!({"dir":"command","type":"follow_up","task":"t","text":"ลองใหม่",
            "previous_request":"Mail","previous_summary":"C++","notes":start("test")["notes"]});
        assert!(matches!(select(&command), Ok(None)));
        let fields = command.as_object_mut().unwrap();
        fields.remove("previous_request");
        fields.remove("previous_summary");
        command["steer"] = json!(true);
        command["text"] = json!("ใช้ C++");
        assert!(matches!(select(&command), Ok(Some(notes)) if notes == json!({"C++":["Three"]})));
    }

    #[test]
    fn uncertain_unicode_and_unsupported_sources_never_select_notes() {
        for text in [
            "ในMail",
            "Mailไทย",
            "Maİl",
            "Maıl",
            "ſ",
            "K",
            " ",
            " Mail",
            "Mail ",
            "data:image/png",
        ] {
            assert!(select(&start(text)).is_err());
        }
        for (field, value) in [
            ("dir", json!("event")),
            ("type", json!("drive")),
            ("front_app", Value::Null),
            ("app_notes", json!({})),
            ("text", json!("x".repeat(4097))),
        ] {
            let mut command = start("Mail");
            command[field] = value;
            assert!(select(&command).is_err());
        }
    }

    #[test]
    fn validate_even_unmatched_entries_and_enforce_storage_limits() {
        for notes in [
            json!({}),
            json!({"Mail":[]}),
            json!({"Mail":[42]}),
            json!({"Mail":"One"}),
            json!({"Mail":["One"],"mail":["Two"]}),
            json!({"Mail":["One"],"Unrelated":["data:image/png"]}),
            json!({"อื่น":["One"]}),
            json!({"":["One"]}),
            json!({"Mail ":["One"]}),
            json!({"Mail":[" One"]}),
            json!({"Mail":["a\nb"]}),
            json!({"Mail":[""]}),
            json!({"Mail":["ก".repeat(MAX_CHARS + 1)]}),
            json!({"Mail":vec!["One"; MAX_NOTES + 1]}),
        ] {
            let mut command = start("Mail");
            command["notes"] = notes;
            assert!(select(&command).is_err());
        }
        let mut command = start("Mail");
        command["notes"] = json!({});
        for n in 0..=MAX_APPS {
            command["notes"][format!("App{n}")] = json!(["One"]);
        }
        assert!(select(&command).is_err());
    }

    #[test]
    fn size_limit_applies_to_serialized_selected_notes_only() {
        let mut command = start("Mail");
        command["notes"] = json!({"Mail":vec!["ก".repeat(MAX_CHARS); MAX_NOTES],
            "Other":vec!["ก".repeat(MAX_CHARS); MAX_NOTES]});
        assert!(matches!(select(&command), Ok(Some(notes)) if notes.as_object().unwrap().len() == 1));
        command["text"] = json!("Mail and Other");
        assert!(select(&command).is_err());
    }

    #[test]
    fn local_names_are_literal_and_only_current_mentions_qualify() {
        let mut command = start("เปิด (บันทึก) แล้วไปที่【微信】และ aPPไทย");
        command["notes"] = json!({
            "บันทึก":["One"], "微信":["Two"], "Appไทย":["Three"], "อื่น":["Never"]
        });
        let expected = json!({"บันทึก":["One"], "微信":["Two"], "Appไทย":["Three"]});
        assert_eq!(select_local(&command), Ok(Some(expected)));
        command["text"] = json!("ในบันทึก เปิด微信版 Appไทย_");
        assert_eq!(select_local(&command), Ok(None));
        command["type"] = json!("follow_up");
        command.as_object_mut().unwrap().remove("mode");
        command["previous_request"] = json!("บันทึก");
        command["previous_summary"] = json!("Appไทย");
        command["text"] = json!("ใช้ 微信");
        assert_eq!(select_local(&command), Ok(Some(json!({"微信":["Two"]}))));
        command["steer"] = json!(true);
        command["text"] = json!("稍后");
        assert_eq!(select_local(&command), Ok(None));
    }

    #[test]
    fn python_word_edges_apply_to_the_adjacent_character_even_after_punctuation() {
        for text in [
            "ในMail",
            "Mailไทย",
            "中Mail",
            "Mail๕",
            "Mail²",
            "C++ไทย",
            "Mail中 Mail_",
        ] {
            assert_eq!(select_local(&start(text)), Ok(None), "{text}");
        }
        // Python's \w excludes combining marks and non-underscore connectors.
        for text in [
            "ใช้Mail",
            "Mail\u{0301}",
            "Mail\u{203f}",
            "ในMail、MAIL。",
            "Mailไทย Mail!",
        ] {
            assert_eq!(
                select_local(&start(text)),
                Ok(Some(json!({"Mail":["One","Two"]}))),
                "{text}"
            );
        }
        let mut command = start("กรุณาเปิด กกก-ก-ก");
        command["notes"] = json!({"ก-ก":["One"]});
        assert_eq!(select_local(&command), Ok(Some(command["notes"].clone())));
    }

    #[test]
    fn local_admission_still_refuses_unverified_folds_and_unrelated_malformed_notes() {
        let mut command = start("Mail และ 微信");
        for name in [
            "Éditeur",
            "Книга",
            "İ",
            "ı",
            "ſ",
            "K",
            "微信\u{200b}",
            "\u{0e48}",
            "แอป\u{fe0f}",
        ] {
            command["notes"] = json!({"Mail":["One"], (name):["Two"]});
            assert!(select_local(&command).is_err(), "{name}");
        }
        for notes in [
            json!({"Appไทย":["One"], "APPไทย":["Two"]}),
            json!({"Mail":["One"], "微信":["data:image/png"]}),
            json!({"Mail":["One"], "อื่น":[]}),
            json!({"Mail":["One"], ("ก".repeat(86)):["Two"]}),
            json!({"Mail":vec!["ก".repeat(MAX_CHARS);MAX_NOTES],"微信":vec!["ก".repeat(MAX_CHARS);MAX_NOTES]}),
        ] {
            command["notes"] = notes;
            assert!(select_local(&command).is_err());
        }
        command["notes"] = json!({"微信":["One"]});
        for text in ["Maİl 微信", "Maıl 微信", "ſ 微信", "K 微信"] {
            command["text"] = json!(text);
            assert!(select_local(&command).is_err());
        }
        command["text"] = json!("微信");
        command["front_app"] = json!("微信");
        assert!(select_local(&command).is_err());
    }
}

#[cfg(test)]
mod comparison {
    use super::*;
    use serde_json::json;

    fn fixtures() -> (Vec<Value>, Vec<Option<Value>>) {
        parse(include_str!("../../../qa/windows-runtime/notes-cases.json"))
    }

    fn unicode() -> (Vec<Value>, Vec<Option<Value>>) {
        parse(include_str!("../../../qa/windows-runtime/notes-unicode-cases.json"))
    }

    fn parse(data: &str) -> (Vec<Value>, Vec<Option<Value>>) {
        let cases: Value = serde_json::from_str(data).unwrap();
        let requests = cases["requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|text| {
                json!({"type":"start","dir":"command","task":"t","text":text,"mode":"dry",
                "notes":cases["notes"],"ui":["confirm_picture"]})
            })
            .collect::<Vec<_>>();
        let expected = cases["expected"]
            .as_array()
            .unwrap()
            .iter()
            .map(|keys| {
                let mut selected = Map::new();
                for name in keys.as_array().unwrap() {
                    let app = name.as_str().unwrap();
                    selected.insert(app.into(), cases["notes"][app].clone());
                }
                (!selected.is_empty()).then_some(Value::Object(selected))
            })
            .collect();
        (requests, expected)
    }

    #[test]
    fn selection_matches_the_shared_windows_cases() {
        let (requests, expected) = fixtures();
        assert_eq!(requests.len(), 10);
        assert_eq!(
            requests.iter().map(|c| select(c).unwrap()).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            requests.iter().map(|c| select_local(c).unwrap()).collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn selection_matches_the_shared_unicode_cases() {
        let (requests, expected) = unicode();
        assert_eq!(requests.len(), 20);
        assert_eq!(
            requests.iter().map(|c| select_local(c).unwrap()).collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    #[ignore = "one release host, compare with qa/bench_note_selection.py --unicode"]
    fn unicode_selection_benchmark() {
        measure(unicode());
    }

    #[test]
    #[ignore = "one release host, compare with qa/bench_note_selection.py"]
    fn note_selection_benchmark() {
        measure(fixtures());
    }

    fn measure((requests, expected): (Vec<Value>, Vec<Option<Value>>)) {
        let mut elapsed = Vec::new();
        for _ in 0..31 {
            let start = std::time::Instant::now();
            let result = requests.iter().map(|c| select_local(c).unwrap()).collect::<Vec<_>>();
            elapsed.push(start.elapsed().as_nanos() as u64);
            assert_eq!(result, expected);
        }
        let mut warm = elapsed[1..].to_vec();
        warm.sort_unstable();
        println!(
            "NOTE_RESULT {}",
            json!({"selector":"rust","batch":requests.len(),"first_ns":elapsed[0],
            "warm_ns":elapsed[1..],"median_ns":(warm[14]+warm[15]) as f64 / 2.0,"p95_ns":warm[28]})
        );
    }
}
