//! The saved notes that go with an instruction from the bar, by the rules of
//! app_notes.py: those of an app the instruction names, and of the app in
//! front. In Private mode only those of the picked app go along, whatever the
//! instruction names (`scope.notes_for`). The caller authenticates the source and validates the stripped
//! command. A name is only compared here. It never leaves this PC by itself.
use super::commitment::word_char;
use crate::notes::{MAX_APPS, MAX_CHARS, MAX_NOTES};
use serde_json::{Map, Value};
use std::collections::HashSet;

const MAX_NAME: usize = 256;

fn plain(text: &str) -> bool {
    super::preview_goal(text)
        && text.trim() == text
        && !text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

/// One letter in lowercase. Python also takes a few letters for an ASCII one, such as a dotless i or the Kelvin
/// sign. Here such a letter stays itself: a doubtful spelling selects no note.
fn fold(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(one), None) if c.is_ascii() || !one.is_ascii() => one,
        _ => c,
    }
}

fn folded(text: &str) -> Vec<char> {
    text.chars().map(fold).collect()
}

// Python app_notes._names uses (?<!\w)literal(?!\w), including for names
// ending in punctuation. An invalid occurrence can overlap a valid one, as in
// "ax-x-x" for the app "x-x". Check each start, then both literal edges.
fn names(text: &[char], app: &[char]) -> bool {
    text.windows(app.len()).enumerate().any(|(at, found)| {
        let word = |at: Option<usize>| at.and_then(|at| text.get(at)).is_some_and(|c| word_char(*c));
        found == app && !word(at.checked_sub(1)) && !word(Some(at + app.len()))
    })
}

/// Whether these are the notes of this one app.
pub(super) fn only_of(notes: &Value, app: &str) -> bool {
    let app = folded(app);
    notes
        .as_object()
        .is_some_and(|notes| notes.keys().all(|name| folded(name) == app))
}

/// The limits of Settings bound the size too, at some 45 KB for every app and every note in any script.
/// Err means the command cannot use this profile. Ok(None) means every
/// entry was checked and no notes belong to this particular instruction.
#[cfg(any(test, windows))]
pub(crate) fn select_local(command: &Value) -> Result<Option<Value>, ()> {
    select(command, None)
}

/// As `select_local`. With `only`, the app picked in Private mode, nothing else chooses a note.
pub(super) fn select(command: &Value, only: Option<&str>) -> Result<Option<Value>, ()> {
    let start = match command["type"].as_str() {
        Some("start") => true,
        Some("follow_up") => false,
        _ => return Err(()),
    };
    let text = command["text"].as_str().ok_or(())?;
    if command["dir"] != "command"
        || !command.as_object().ok_or(())?.keys().all(|key| match key.as_str() {
            "dir" | "type" | "task" | "text" | "ui" | "language" | "notes" | "front_app" => true,
            "mode" | "background" => start,
            "steer" | "previous_request" | "previous_summary" => !start,
            _ => false,
        })
        || !super::preview_goal(text)
        || text.trim() != text
    {
        return Err(());
    }
    // Core adds it together with the notes, never without them.
    let front = match command.get("front_app") {
        None => None,
        Some(name) => Some(folded(
            name.as_str()
                .filter(|name| name.len() <= MAX_NAME && plain(name))
                .ok_or(())?,
        )),
    };
    let text = folded(text);
    let only = only.map(folded);
    let notes = command["notes"].as_object().ok_or(())?;
    if !(1..=MAX_APPS).contains(&notes.len()) {
        return Err(());
    }
    let mut seen = HashSet::with_capacity(notes.len());
    let mut selected = Map::new();
    for (app, entries) in notes {
        let list = entries.as_array().ok_or(())?;
        let name = folded(app);
        if app.len() > MAX_NAME
            || !plain(app)
            || seen.contains(&name)
            || !(1..=MAX_NOTES).contains(&list.len())
            || !list.iter().all(|entry| {
                entry
                    .as_str()
                    .is_some_and(|s| s.len() <= MAX_CHARS * 4 && s.chars().count() <= MAX_CHARS && plain(s))
            })
        {
            return Err(());
        }
        let wanted = match &only {
            Some(app) => *app == name,
            None => names(&text, &name) || front.as_ref() == Some(&name),
        };
        if wanted {
            selected.insert(app.clone(), entries.clone());
        }
        seen.insert(name);
    }
    if selected.is_empty() {
        return Ok(None);
    }
    Ok(Some(Value::Object(selected)))
}

/// Keep the existing strict selectors. Do not copy unused note bodies
/// or allow another unverified command field to be dropped.
#[cfg(any(test, windows))]
pub(crate) fn without_notes(command: &Value) -> Option<Value> {
    Some(Value::Object(
        command
            .as_object()?
            .iter()
            .filter(|(key, _)| !matches!(key.as_str(), "notes" | "front_app"))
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
        assert!(matches!(select_local(&command), Ok(Some(notes)) if notes == command["notes"]));
        let command = start("Email MAILBOX _Mail Mail_ Mail5 C++17 C+# ax-x");
        assert!(matches!(select_local(&command), Ok(None)));
        let command = start("Mail, then MAIL.");
        assert!(matches!(select_local(&command), Ok(Some(notes)) if notes == json!({"Mail":["One","Two"]})));
    }

    // test_app_notes.py: in_private_mode_only_the_shared_apps_notes_reach_the_agent and
    // in_private_mode_the_shared_apps_notes_apply_without_naming_it.
    #[test]
    fn in_private_mode_only_the_notes_of_the_picked_app_are_chosen() {
        let mut command = start("Compare C++ with x-x");
        command["front_app"] = json!("x-x");
        let mail = json!({"Mail":["One","Two"]});
        for picked in ["Mail", "mail"] {
            assert_eq!(select(&command, Some(picked)), Ok(Some(mail.clone())));
        }
        assert_eq!(select(&command, Some("Safari")), Ok(None));
        assert!(only_of(&mail, "MAIL") && !only_of(&mail, "Mai") && !only_of(&command["notes"], "Mail"));
        // The rest has to be readable all the same.
        command["notes"]["C++"] = json!(["two\nlines"]);
        assert_eq!(select(&command, Some("Mail")), Err(()));
    }

    #[test]
    fn every_note_that_settings_can_store_fits() {
        let mut command = start("");
        let names: Vec<_> = (0..MAX_APPS).map(|n| format!("{n}{}", "ก".repeat(85))).collect();
        command["text"] = json!(names.join(" "));
        let full = vec!["🦉".repeat(MAX_CHARS); MAX_NOTES];
        command["notes"] = names
            .iter()
            .map(|name| (name.clone(), json!(full)))
            .collect::<Map<_, _>>()
            .into();
        assert_eq!(select_local(&command), Ok(Some(command["notes"].clone())));
    }

    #[test]
    fn only_the_current_text_can_nominate_an_app() {
        let mut command = json!({"dir":"command","type":"follow_up","task":"t","text":"ลองใหม่",
            "previous_request":"Mail","previous_summary":"C++","notes":start("test")["notes"]});
        assert!(matches!(select_local(&command), Ok(None)));
        let fields = command.as_object_mut().unwrap();
        fields.remove("previous_request");
        fields.remove("previous_summary");
        command["steer"] = json!(true);
        command["text"] = json!("ใช้ C++");
        assert!(matches!(select_local(&command), Ok(Some(notes)) if notes == json!({"C++":["Three"]})));
    }

    #[test]
    fn uncertain_unicode_and_unsupported_sources_never_select_notes() {
        // A letter that only looks like an ASCII one is not that letter, and a word cannot run on.
        for text in ["ในMail", "Mailไทย", "Ma\u{130}l", "Ma\u{131}l", "\u{17f}", "\u{212a}"] {
            assert_eq!(select_local(&start(text)), Ok(None), "{text}");
        }
        for text in [" ", " Mail", "Mail ", "data:image/png"] {
            assert!(select_local(&start(text)).is_err());
        }
        for (field, value) in [
            ("dir", json!("event")),
            ("type", json!("drive")),
            ("front_app", Value::Null),
            ("front_app", json!("Mail\n")),
            ("front_app", json!("x".repeat(MAX_NAME + 1))),
            ("app_notes", json!({})),
            ("text", json!("x".repeat(16 * 1024 + 1))),
        ] {
            let mut command = start("Mail");
            command[field] = value;
            assert!(select_local(&command).is_err());
        }
    }

    #[test]
    fn the_app_in_front_adds_its_own_notes_and_only_those() {
        let mut command = start("Reply to the last message");
        assert_eq!(select_local(&command), Ok(None));
        command["front_app"] = json!("mAIL");
        assert_eq!(select_local(&command), Ok(Some(json!({"Mail":["One","Two"]}))));
        // The whole name counts. A name that merely contains it is another app.
        for other in ["Mail Center", "Gmail", "C", "Ma\u{131}l"] {
            command["front_app"] = json!(other);
            assert_eq!(select_local(&command), Ok(None), "{other}");
        }
        command["text"] = json!("Open C++");
        command["front_app"] = json!("Mail");
        let both = select_local(&command).unwrap().unwrap();
        assert_eq!(both, json!({"C++":["Three"],"Mail":["One","Two"]}));
        let plain = without_notes(&command).unwrap();
        assert!(plain.get("notes").is_none() && plain.get("front_app").is_none());
        // Without notes there is nothing to select, and the name is no part of a request.
        command.as_object_mut().unwrap().remove("notes");
        assert!(select_local(&command).is_err());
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
            assert!(select_local(&command).is_err());
        }
        let mut command = start("Mail");
        command["notes"] = json!({});
        for n in 0..=MAX_APPS {
            command["notes"][format!("App{n}")] = json!(["One"]);
        }
        assert!(select_local(&command).is_err());
    }

    #[test]
    fn only_the_apps_that_the_request_names_are_taken_from_a_full_file() {
        let mut command = start("App0");
        for n in 0..MAX_APPS {
            command["notes"][format!("App{n}")] = json!(vec!["ก".repeat(MAX_CHARS); MAX_NOTES]);
        }
        for name in ["Mail", "C++", "x-x"] {
            command["notes"].as_object_mut().unwrap().remove(name);
        }
        assert!(matches!(select_local(&command), Ok(Some(notes)) if notes.as_object().unwrap().len() == 1));
        command["text"] = json!("App0 App1 App2 App3");
        assert!(matches!(select_local(&command), Ok(Some(notes)) if notes.as_object().unwrap().len() == 4));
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
        // A name in any script is stored and compared. One that the text does not contain adds nothing.
        for name in [
            "Éditeur",
            "Книга",
            "\u{130}",
            "\u{131}",
            "\u{17f}",
            "\u{212a}",
            "微信\u{200b}",
            "\u{0e48}",
            "แอป\u{fe0f}",
        ] {
            command["notes"] = json!({"Mail":["One"], (name):["Two"]});
            assert_eq!(select_local(&command), Ok(Some(json!({"Mail":["One"]}))), "{name}");
        }
        for (name, text) in [("Éditeur", "Ouvre éditeur"), ("Книга", "Открой КНИГА.")] {
            let mut command = start(text);
            command["notes"] = json!({"Mail":["One"], (name):["Two"]});
            assert_eq!(select_local(&command), Ok(Some(json!({(name):["Two"]}))));
        }
        for notes in [
            json!({"Appไทย":["One"], "APPไทย":["Two"]}),
            json!({"Éditeur":["One"], "éditeur":["Two"]}),
            json!({"Mail":["One"], "微信":["data:image/png"]}),
            json!({"Mail":["One"], "อื่น":[]}),
            json!({"Mail":["One"], ("ก".repeat(86)):["Two"]}),
        ] {
            command["notes"] = notes;
            assert!(select_local(&command).is_err());
        }
        // An odd spelling of one app does not hide another that is named plainly.
        command["notes"] = json!({"Mail":["One"], "微信":["Two"]});
        for text in ["Ma\u{130}l 微信", "Ma\u{131}l 微信", "\u{17f} 微信", "\u{212a} 微信"] {
            command["text"] = json!(text);
            assert_eq!(select_local(&command), Ok(Some(json!({"微信":["Two"]}))));
        }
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
