//! The table that bridge/tests/test_shared_cases.py runs against arbiter.py,
//! here against the record alone. session/hold/tests/cases.rs runs it through a
//! whole task.
use super::*;
use serde_json::{json, Value};

const TABLE: &str = include_str!("../../../../../qa/windows-runtime/hold-cases.json");

fn table() -> Value {
    serde_json::from_str(TABLE).unwrap()
}

impl Holder {
    /// As the table calls it.
    pub(in crate::native_agent) fn in_the_table(self) -> &'static str {
        match self {
            Self::VoiceSoft => "speaking",
            Self::Voice => "voice_pause",
            Self::Button => "pause_button",
            Self::Hands => "user_input",
        }
    }
}

/// One run after the other in one arbiter, with a clock of its own. Every hold
/// comes at a later moment than the one before.
struct Run {
    arbiter: Arbiter,
    asking: bool,
    now: Instant,
}

impl Run {
    fn new() -> Self {
        Self {
            arbiter: started(),
            asking: false,
            now: Instant::now(),
        }
    }

    /// Whether it did anything. None: the table does not say.
    fn does(&mut self, what: &str) -> Option<bool> {
        let before = self.now;
        self.now = after(before, 10);
        let now = self.now;
        let (arbiter, asking) = (&mut self.arbiter, self.asking);
        Some(match what {
            "begin" => {
                arbiter.begin();
                self.asking = false;
                return None;
            }
            // The session forgets the hold of a run that ended. This is the
            // moment between the two.
            "ended" => {
                arbiter.running = false;
                return None;
            }
            "question" | "answered" => {
                self.asking = what == "question";
                return None;
            }
            "speaking" => arbiter.pause(Holder::VoiceSoft, asking, now),
            "voice_pause" => arbiter.pause(Holder::Voice, asking, now),
            "pause_button" => arbiter.pause(Holder::Button, asking, now),
            "user_input" => arbiter.pause(Holder::Hands, asking, now),
            "speech_over" => arbiter.let_go_of_speaking(),
            "resume_button" => arbiter.resume(Release::Button),
            // Python has two kinds of spoken resume. Here the moment decides
            // when the person began to say it: before their hands took over,
            // or after.
            "voice_resume" => arbiter.resume(Release::Sentence(arbiter.hold.map_or(before, |hold| hold.since))),
            "voice_resume_after_hands" => arbiter.resume(Release::Sentence(now)),
            "stop" => arbiter.stop(),
            // The arbiter holds no instruction. The session takes one only
            // while a run goes on, and leaves the hold alone.
            "instruction" => arbiter.running && !arbiter.stopped,
            other => panic!("{other} is new in the table"),
        })
    }

    fn cut(&self) -> bool {
        let hold = self.arbiter.hold.map(|hold| hold.by);
        self.arbiter.stopped || hold.is_some_and(|by| by != Holder::VoiceSoft)
    }
}

#[test]
fn every_case_of_the_shared_table_ends_as_in_the_bridge() {
    let table = table();
    let cases = table["cases"].as_array().unwrap();
    assert!(cases.len() >= 23, "the table lost cases");
    for case in cases {
        let mut run = Run::new();
        for (number, row) in case["steps"].as_array().unwrap().iter().enumerate() {
            let what = row[0].as_str().unwrap();
            let held = run.arbiter.hold.map(|hold| hold.by);
            let changed = run.does(what);
            let hold = run.arbiter.hold.map(|hold| hold.by);
            let seen = json!([
                what,
                changed,
                hold.map(Holder::in_the_table),
                run.arbiter.free(),
                run.cut(),
                run.arbiter.epoch
            ]);
            // What it says to the app and the grace belong to the session.
            let expected = json!(row.as_array().unwrap()[..6]);
            assert_eq!(seen, expected, "{}, step {}", case["name"], number + 1);
            // The rows for both spoken resumes together never let one undo the
            // pause button, which Python leaves to the sender.
            assert!(!what.starts_with("voice_resume") || changed == Some(false) || held != Some(Holder::Button));
        }
    }
}

#[test]
fn a_resume_is_as_strong_as_in_the_shared_table() {
    let strength = |what: &str| table()["priorities"][what].as_u64().unwrap();
    let holds = ["speaking", "voice_pause", "pause_button", "user_input"];
    let resumes = ["resume_button", "voice_resume", "voice_resume_after_hands"];
    for hold in holds {
        for resume in resumes {
            let mut run = Run::new();
            assert_eq!(run.does(hold), Some(true));
            let voices = ["speaking", "voice_pause"].contains(&hold);
            let released = match resume {
                "voice_resume" => voices,
                // Strong enough for the button, which the sender must refuse in
                // Python. Here the record itself does.
                "voice_resume_after_hands" if hold == "pause_button" => false,
                _ => strength(resume) >= strength(hold),
            };
            assert_eq!(run.does(resume), Some(released), "{hold} and then {resume}");
            assert!(strength("stop") > strength(resume) && strength("instruction") < strength(hold));
        }
        // Nothing is as strong as a stop.
        let mut run = Run::new();
        run.does(hold);
        run.does("stop");
        assert!(resumes.iter().all(|resume| run.does(resume) == Some(false)));
    }
}

/// What the person's words do when they ask to go on, whoever holds the task.
#[test]
fn a_spoken_resume_lets_go_of_the_holds_in_the_shared_table() {
    let table = table();
    let rows = table["spoken_resume"].as_array().unwrap();
    assert_eq!(rows.len(), 5);
    for row in rows {
        let mut run = Run::new();
        if let Some(holder) = row[0].as_str() {
            assert_eq!(run.does(holder), Some(true));
        }
        let changed = run.does("voice_resume_after_hands");
        assert_eq!(changed, row[1].as_bool(), "{row}");
        let left = run.arbiter.hold.map(|hold| json!(hold.by.in_the_table()));
        assert_eq!(
            left,
            if changed == Some(true) {
                None
            } else {
                row[0].as_str().map(|by| json!(by))
            }
        );
    }
}
