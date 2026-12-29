//! Short notes a person keeps for one app, such as how to sign an email in Mail. Stored as one local JSON file.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const MAX_APPS: usize = 10;
pub const MAX_NOTES: usize = 5;
pub const MAX_CHARS: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NotesForApp {
    pub app: String,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AppNotes {
    /// While on, no note goes with any request.
    pub never_send: bool,
    pub apps: Vec<NotesForApp>,
}

impl AppNotes {
    /// Adds a note to an app, matched in any case; the reason is shown to the person as it is.
    pub fn add(&mut self, app: &str, note: &str) -> Result<(), String> {
        let (app, note) = (app.trim(), note.trim());
        if app.is_empty() {
            return Err("Name the app the note is for.".into());
        }
        if note.is_empty() {
            return Err("Write the note first.".into());
        }
        let length = note.chars().count();
        if length > MAX_CHARS {
            return Err(format!("A note can be {MAX_CHARS} characters long. This one has {length}."));
        }
        match self.find(app) {
            Some(at) if self.apps[at].notes.len() >= MAX_NOTES => Err(format!(
                "{} has {MAX_NOTES} notes, the most one app can have. Remove one to add another.",
                self.apps[at].app
            )),
            Some(at) => {
                self.apps[at].notes.push(note.into());
                Ok(())
            }
            None if self.apps.len() >= MAX_APPS => Err(format!(
                "You can keep notes for {MAX_APPS} apps. Remove an app's notes to add another app."
            )),
            None => {
                self.apps.push(NotesForApp { app: app.into(), notes: vec![note.into()] });
                Ok(())
            }
        }
    }

    /// Removes one note; an app left with none is removed too.
    pub fn remove(&mut self, app: &str, index: usize) -> Result<(), String> {
        let gone = || "That note is already gone.".to_string();
        let at = self.find(app.trim()).ok_or_else(gone)?;
        let notes = &mut self.apps[at].notes;
        if index >= notes.len() {
            return Err(gone());
        }
        notes.remove(index);
        if notes.is_empty() {
            self.apps.remove(at);
        }
        Ok(())
    }

    fn find(&self, app: &str) -> Option<usize> {
        let app = app.to_lowercase();
        self.apps.iter().position(|entry| entry.app.to_lowercase() == app)
    }

    /// Revalidate the exact subset approved earlier. Removing or editing a
    /// note may revoke the whole subset, but can never add a new note.
    #[cfg(any(test, windows))]
    pub(crate) fn permits(&self, approved: &Value) -> bool {
        !self.never_send
            && approved.as_object().is_some_and(|selected| {
                !selected.is_empty()
                    && selected.iter().all(|(app, notes)| {
                        self.apps.iter().any(|stored| {
                            &stored.app == app
                                && notes.as_array().is_some_and(|items| {
                                    !items.is_empty()
                                        && items.len() == stored.notes.len()
                                        && items
                                            .iter()
                                            .zip(&stored.notes)
                                            .all(|(item, text)| item.as_str() == Some(text.as_str()))
                                })
                        })
                    })
            })
    }

    /// The notes the worker gets with each request: none while sending is off.
    fn sent(&self) -> BTreeMap<&str, &[String]> {
        if self.never_send {
            return BTreeMap::new();
        }
        self.apps.iter().map(|entry| (entry.app.as_str(), entry.notes.as_slice())).collect()
    }
}

/// A `start` or `follow_up` line with the notes and the app in front added for the worker, which picks the
/// notes that go to the model; any other line, or a line while no note is sent, is unchanged.
pub fn with_notes(line: &str, notes: &AppNotes, front_app: Option<&str>) -> String {
    let sent = notes.sent();
    if sent.is_empty() || !is_request(line) {
        return line.into();
    }
    let Ok(Value::Object(mut command)) = serde_json::from_str::<Value>(line) else {
        return line.into();
    };
    command.insert("notes".into(), json!(sent));
    if let Some(app) = front_app {
        command.insert("front_app".into(), json!(app));
    }
    Value::Object(command).to_string()
}

/// A command line as the worker should get it: a request with the stored notes added. Other lines are
/// unchanged and read neither the file nor the app in front. With no note to send, nobody asks for that app.
pub fn line_for_worker(line: &str, file: &NotesFile, front_app: impl FnOnce() -> Option<String>) -> Result<String, String> {
    if !is_request(line) {
        return Ok(line.into());
    }
    let notes = file.load()?;
    if notes.sent().is_empty() {
        return Ok(line.into());
    }
    Ok(with_notes(line, &notes, front_app().as_deref()))
}

/// The same for a task that may see one app: the notes of that app and of no other. It counts as the app in front,
/// because the task is for it whatever the request names.
pub fn line_for_app(line: &str, file: &NotesFile, app: &str) -> Result<String, String> {
    if !is_request(line) {
        return Ok(line.into());
    }
    let mut notes = file.load()?;
    notes
        .apps
        .retain(|entry| entry.app.to_lowercase() == app.to_lowercase());
    Ok(with_notes(
        line,
        &notes,
        notes.apps.first().map(|entry| entry.app.as_str()),
    ))
}

/// Whether this command line asks the model for something, so notes may go with it.
fn is_request(line: &str) -> bool {
    serde_json::from_str::<Value>(line)
        .is_ok_and(|command| matches!(command.get("type").and_then(Value::as_str), Some("start" | "follow_up")))
}

/// The notes of a file as `add` would have built them; a file that breaks a rule is an error.
fn checked(stored: AppNotes) -> Result<AppNotes, String> {
    let mut notes = AppNotes { never_send: stored.never_send, apps: Vec::new() };
    for entry in &stored.apps {
        for note in &entry.notes {
            notes
                .add(&entry.app, note)
                .map_err(|reason| format!("Your app notes break a rule: {reason}"))?;
        }
    }
    Ok(notes)
}

pub struct NotesFile {
    path: PathBuf,
}

impl NotesFile {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// No file means no notes; a file that cannot be read is an error, so the next save cannot overwrite it.
    pub fn load(&self) -> Result<AppNotes, String> {
        let unreadable = |error: &dyn std::fmt::Display| format!("Your app notes could not be read: {error}");
        match fs::read_to_string(&self.path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(AppNotes::default()),
            Err(error) => Err(unreadable(&error)),
            Ok(text) => checked(serde_json::from_str(&text).map_err(|error| unreadable(&error))?),
        }
    }

    pub fn save(&self, notes: &AppNotes) -> Result<(), String> {
        let write = || -> io::Result<()> {
            if let Some(dir) = self.path.parent() {
                fs::create_dir_all(dir)?;
            }
            fs::write(&self.path, serde_json::to_string_pretty(notes)?)
        };
        write().map_err(|error| format!("Your app notes could not be saved: {error}"))
    }

    /// Loads, applies one change and saves; a refused change saves nothing.
    pub fn change(&self, edit: impl FnOnce(&mut AppNotes) -> Result<(), String>) -> Result<AppNotes, String> {
        let mut notes = self.load()?;
        edit(&mut notes)?;
        self.save(&notes)?;
        Ok(notes)
    }
}

#[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
mod tests {
    use super::*;

    const FIXTURES: &str = include_str!("../../protocol/fixtures.jsonl");
    const START: &str = r#"{"dir":"command","type":"start","task":"t1","text":"Reply to Mara","mode":"act"}"#;

    fn mail() -> AppNotes {
        let mut notes = AppNotes::default();
        notes.add("Mail", "Sign emails with 'Best, Sam'").unwrap();
        notes
    }

    fn file() -> (tempfile::TempDir, NotesFile) {
        let dir = tempfile::tempdir().unwrap();
        let file = NotesFile::new(dir.path().join("data").join("app-notes.json"));
        (dir, file)
    }

    fn parsed(line: &str) -> Value {
        serde_json::from_str(line).unwrap()
    }

    #[test]
    fn revocation_applies_to_pending_notes_even_if_the_person_later_resumes() {
        let mut notes = mail();
        let snapshot = json!(notes.sent());
        assert!(notes.permits(&snapshot));
        notes.add("Chat", "Example").unwrap();
        assert!(notes.permits(&snapshot));
        notes.never_send = true;
        assert!(!notes.permits(&snapshot));
        notes.never_send = false;
        notes.add("Mail", "Edited").unwrap();
        assert!(!notes.permits(&snapshot));
        notes.remove("Mail", 0).unwrap();
        assert!(!notes.permits(&snapshot));
    }

    #[test]
    fn a_note_is_kept_under_its_app() {
        assert_eq!(mail().apps, [NotesForApp { app: "Mail".into(), notes: vec!["Sign emails with 'Best, Sam'".into()] }]);
    }

    #[test]
    fn an_app_is_the_same_app_in_any_case() {
        let mut notes = mail();
        notes.add("mail", "Reply all only when asked").unwrap();
        assert_eq!(notes.apps.len(), 1);
        assert_eq!(notes.apps[0].notes.len(), 2);
    }

    #[test]
    fn names_and_notes_are_trimmed_and_must_not_be_empty() {
        let mut notes = AppNotes::default();
        notes.add("  Mail ", "  Be brief ").unwrap();
        assert_eq!(notes.apps[0], NotesForApp { app: "Mail".into(), notes: vec!["Be brief".into()] });
        assert_eq!(notes.add(" ", "x").unwrap_err(), "Name the app the note is for.");
        assert_eq!(notes.add("Mail", "  ").unwrap_err(), "Write the note first.");
    }

    #[test]
    fn refuses_an_eleventh_app() {
        let mut notes = AppNotes::default();
        for n in 0..MAX_APPS {
            notes.add(&format!("App {n}"), "x").unwrap();
        }
        assert_eq!(
            notes.add("Mail", "x").unwrap_err(),
            "You can keep notes for 10 apps. Remove an app's notes to add another app."
        );
        notes.add("App 0", "still fine").unwrap();
    }

    #[test]
    fn refuses_a_sixth_note_for_one_app() {
        let mut notes = AppNotes::default();
        for n in 0..MAX_NOTES {
            notes.add("Mail", &format!("note {n}")).unwrap();
        }
        assert_eq!(
            notes.add("Mail", "x").unwrap_err(),
            "Mail has 5 notes, the most one app can have. Remove one to add another."
        );
    }

    #[test]
    fn refuses_a_note_longer_than_200_characters_counting_letters_not_bytes() {
        let mut notes = AppNotes::default();
        notes.add("Mail", &"é".repeat(MAX_CHARS)).unwrap();
        assert_eq!(
            notes.add("Mail", &"x".repeat(MAX_CHARS + 1)).unwrap_err(),
            "A note can be 200 characters long. This one has 201."
        );
    }

    #[test]
    fn removing_the_last_note_of_an_app_removes_the_app() {
        let mut notes = mail();
        notes.add("Slack", "Use a thread").unwrap();
        notes.remove("MAIL", 0).unwrap();
        assert_eq!(notes.apps.iter().map(|a| a.app.as_str()).collect::<Vec<_>>(), ["Slack"]);
    }

    #[test]
    fn removing_a_note_that_is_not_there_says_so() {
        let mut notes = mail();
        assert_eq!(notes.remove("Mail", 1).unwrap_err(), "That note is already gone.");
        assert_eq!(notes.remove("Slack", 0).unwrap_err(), "That note is already gone.");
    }

    #[test]
    fn a_start_line_gets_the_notes_and_the_app_in_front_as_the_fixture_shows() {
        let fixture = FIXTURES.lines().find(|line| line.contains("\"notes\"")).unwrap();
        let start = START.replace("\"t1\"", "\"t2\"");
        assert_eq!(parsed(&with_notes(&start, &mail(), Some("Mail"))), parsed(fixture));
    }

    #[test]
    fn a_follow_up_gets_the_notes_too() {
        let line = r#"{"dir":"command","type":"follow_up","task":"t1","text":"Now send it"}"#;
        assert_eq!(parsed(&with_notes(line, &mail(), None))["notes"]["Mail"][0], "Sign emails with 'Best, Sam'");
    }

    #[test]
    fn a_request_keeps_what_the_overlay_shows_as_it_gets_the_notes() {
        for line in [
            r#"{"dir":"command","type":"start","task":"t1","text":"Export","mode":"act","ui":["confirm_picture"]}"#,
            r#"{"dir":"command","type":"follow_up","task":"t1","text":"Now send it","ui":["confirm_picture"]}"#,
        ] {
            assert_eq!(parsed(&with_notes(line, &mail(), Some("Mail")))["ui"], serde_json::json!(["confirm_picture"]));
            assert_eq!(with_notes(line, &AppNotes::default(), Some("Mail")), line);
        }
    }

    #[test]
    fn without_an_app_in_front_the_line_says_none() {
        assert!(parsed(&with_notes(START, &mail(), None)).get("front_app").is_none());
    }

    #[test]
    fn other_lines_are_unchanged() {
        let stop = r#"{"dir":"command","type":"stop","task":"t1"}"#;
        assert_eq!(with_notes(stop, &mail(), Some("Mail")), stop);
        assert_eq!(with_notes("not json", &mail(), Some("Mail")), "not json");
    }

    #[test]
    fn no_note_goes_while_sending_is_off_or_there_are_none() {
        let off = AppNotes { never_send: true, ..mail() };
        assert_eq!(with_notes(START, &off, Some("Mail")), START);
        assert_eq!(with_notes(START, &AppNotes::default(), Some("Mail")), START);
    }

    #[test]
    fn a_missing_file_is_no_notes() {
        let (_dir, file) = file();
        assert_eq!(file.load().unwrap(), AppNotes::default());
    }

    #[test]
    fn what_is_saved_is_loaded_back() {
        let (_dir, file) = file();
        let notes = AppNotes { never_send: true, ..mail() };
        file.save(&notes).unwrap();
        assert_eq!(file.load().unwrap(), notes);
    }

    #[test]
    fn a_change_is_saved_and_a_refused_one_saves_nothing() {
        let (_dir, file) = file();
        let changed = file.change(|notes| notes.add("Mail", "Be brief")).unwrap();
        assert_eq!(file.load().unwrap(), changed);
        assert!(file.change(|notes| notes.add("Mail", " ")).is_err());
        assert_eq!(file.load().unwrap(), changed);
    }

    #[test]
    fn a_file_that_breaks_a_rule_is_an_error_and_is_left_as_it_is() {
        let (_dir, file) = file();
        file.save(&mail()).unwrap();
        let blank = r#"{"apps":[{"app":"  ","notes":["Sent with every task"]}]}"#;
        fs::write(&file.path, blank).unwrap();
        assert_eq!(
            file.load().unwrap_err(),
            "Your app notes break a rule: Name the app the note is for."
        );
        assert_eq!(fs::read_to_string(&file.path).unwrap(), blank);
        let six = format!(r#"{{"apps":[{{"app":"Mail","notes":{}}}]}}"#, json!(vec!["x"; 6]));
        fs::write(&file.path, six).unwrap();
        assert!(file.load().unwrap_err().contains("the most one app can have"));
    }

    #[test]
    fn a_file_written_by_hand_loads_trimmed_and_merged_by_app() {
        let (_dir, file) = file();
        file.save(&mail()).unwrap();
        let text = r#"{"neverSend":true,"apps":[{"app":" Mail","notes":["a"]},{"app":"mail","notes":["b"]},{"app":"Slack","notes":[]}]}"#;
        fs::write(&file.path, text).unwrap();
        let loaded = file.load().unwrap();
        assert!(loaded.never_send);
        assert_eq!(loaded.apps, [NotesForApp { app: "Mail".into(), notes: vec!["a".into(), "b".into()] }]);
    }

    #[test]
    fn only_start_and_follow_up_lines_are_requests() {
        assert!(is_request(START));
        assert!(is_request(r#"{"dir":"command","type":"follow_up","task":"t1","text":"x"}"#));
        assert!(!is_request(r#"{"dir":"command","type":"stop","task":"t1"}"#));
        assert!(!is_request(r#"{"dir":"command","type":"drive","task":"t1","text":"x","mode":"act"}"#));
        assert!(!is_request("not json"));
    }

    #[test]
    fn a_request_goes_to_the_worker_with_the_stored_notes() {
        let (_dir, file) = file();
        file.save(&mail()).unwrap();
        let line = line_for_worker(START, &file, || Some("Mail".into())).unwrap();
        assert_eq!(parsed(&line)["front_app"], "Mail");
        assert_eq!(parsed(&line)["notes"]["Mail"][0], "Sign emails with 'Best, Sam'");
    }

    #[test]
    fn a_task_for_one_app_gets_the_notes_of_that_app_alone() {
        let (_dir, file) = file();
        let mut notes = mail();
        notes.add("Slack", "Answer in threads").unwrap();
        file.save(&notes).unwrap();
        let line = parsed(&line_for_app(START, &file, "slack").unwrap());
        assert_eq!(line["notes"], json!({"Slack":["Answer in threads"]}));
        assert_eq!(line["front_app"], "Slack");
        assert_eq!(line_for_app(START, &file, "Notepad").unwrap(), START);
        notes.never_send = true;
        file.save(&notes).unwrap();
        assert_eq!(line_for_app(START, &file, "Slack").unwrap(), START);
        fs::write(&file.path, "{ not json").unwrap();
        assert!(line_for_app(START, &file, "Slack").is_err());
        let stop = r#"{"dir":"command","type":"stop","task":"t1"}"#;
        assert_eq!(line_for_app(stop, &file, "Slack").unwrap(), stop);
    }

    #[test]
    fn a_request_with_an_unreadable_file_is_an_error() {
        let (_dir, file) = file();
        file.save(&mail()).unwrap();
        fs::write(&file.path, "{ not json").unwrap();
        assert!(line_for_worker(START, &file, || None).is_err());
    }

    #[test]
    fn another_line_reads_neither_the_file_nor_the_app_in_front() {
        let (_dir, file) = file();
        file.save(&mail()).unwrap();
        fs::write(&file.path, "{ not json").unwrap();
        let stop = r#"{"dir":"command","type":"stop","task":"t1"}"#;
        assert_eq!(line_for_worker(stop, &file, || panic!("asked for the app in front")).unwrap(), stop);
    }

    #[test]
    fn a_request_without_notes_to_send_does_not_ask_for_the_app_in_front() {
        let (_dir, file) = file();
        for never_send in [false, true] {
            let notes = AppNotes { never_send, ..if never_send { mail() } else { AppNotes::default() } };
            file.save(&notes).unwrap();
            assert_eq!(line_for_worker(START, &file, || panic!("asked for the app in front")).unwrap(), START);
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_is_an_error_and_is_left_as_it_is() {
        let (_dir, file) = file();
        file.save(&mail()).unwrap();
        fs::write(&file.path, "{ not json").unwrap();
        assert!(file.load().unwrap_err().starts_with("Your app notes could not be read"));
        assert_eq!(fs::read_to_string(&file.path).unwrap(), "{ not json");
    }
}
