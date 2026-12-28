//! The table of bridge/tests/test_shared_cases.py through a whole task: the
//! commands of the app, the watch on the person's hands and the control that a
//! voice worker holds. holds/tests/cases.rs runs it against the record alone.
use super::*;
use crate::native_agent::input_monitor::{act, Monitor};

const TABLE: &str = include_str!("../../../../../../qa/windows-runtime/hold-cases.json");

struct Desk {
    check: Check,
    drive: bool,
    monitor: Monitor,
    asked: Option<Value>,
    /// Full holds before this run. The record of a run counts its own.
    before: u64,
}

impl Desk {
    /// A task that an MCP client drives, or one with a planner, which alone
    /// takes a change. Every input of both asks.
    fn new(drive: bool) -> Self {
        let check = Check::new(if drive { &[] } else { &["--local-visual"] });
        let monitor = Monitor::new(&check.engine.invocation);
        let mut desk = Self {
            check,
            drive,
            monitor,
            asked: None,
            before: 0,
        };
        desk.does("begin");
        desk
    }

    fn command(&mut self, mut command: Value) {
        command["dir"] = json!("command");
        command["task"] = json!("one");
        let cancelled = self.check.engine.controls.token().clone();
        self.monitor
            .accept(&mut self.check.engine, Message { command, cancelled });
    }

    /// The wakes of the voice worker, then a look at the person's hands.
    fn look(&mut self) {
        while let Ok(message) = self.check.mailbox.try_recv() {
            self.monitor.accept(&mut self.check.engine, message);
        }
        self.monitor.timeout(&self.check.engine);
        self.monitor.poll(&mut self.check.engine);
        self.monitor.timeout(&self.check.engine);
    }

    fn touch(&self) {
        act([5, 5], None);
    }

    fn does(&mut self, what: &str) {
        let voice = self.check.voice.clone();
        match what {
            "begin" => {
                self.command(json!({"type":"stop"}));
                if self.drive {
                    self.command(json!({"type":"drive","mode":"act","text":"demo"}));
                } else {
                    self.check.propose();
                }
            }
            // It failed. A client cannot finish a task while it is paused.
            "ended" => {
                let mut task = self.check.engine.task.take().unwrap();
                self.check.engine.end(&mut task, "The model failed.");
                self.command(json!({"type":"stop"}));
            }
            "question" => self.command(json!({"type":"step","id":"a","code":"computer.read()"})),
            "answered" => {
                let id = self.asked.clone().expect("a question came first");
                self.command(json!({"type":"answer","id":id,"allow":false}));
            }
            // The press is an input like any other, and comes just before.
            "pause_button" => {
                self.touch();
                self.command(json!({"type":"pause"}));
            }
            "resume_button" => {
                // The app shows this button only while something holds the task.
                if voice.holder().is_some() {
                    self.touch();
                }
                self.command(json!({"type":"resume"}));
            }
            "stop" => self.command(json!({"type":"stop"})),
            "user_input" => self.touch(),
            "speaking" => drop(voice.soft_hold()),
            "speech_over" => drop(voice.release_soft_hold()),
            "voice_pause" => drop(voice.pause(Holder::Voice)),
            "voice_resume" => {
                let since = voice.held().map_or_else(Instant::now, |(_, since)| since);
                voice.resume(Holder::Voice, since);
            }
            "voice_resume_after_hands" => drop(voice.resume(Holder::Voice, soon())),
            "instruction" => {
                self.command(json!({"type":"follow_up","text":"Use 9","steer":true,"ui":["confirm_picture"]}));
            }
            other => panic!("{other} is new in the table"),
        }
        self.look();
    }

    /// The step, and what the app was told of it.
    fn says(&mut self, what: &str) -> Vec<Value> {
        self.does(what);
        let events = self.check.take();
        if let Some(event) = events.iter().rfind(|event| event["type"] == "confirm") {
            self.asked = Some(event["id"].clone());
        }
        events
    }
}

fn holds_said(events: &[Value]) -> Vec<&str> {
    let told = |kind: &&str| ["paused", "resumed"].contains(kind);
    kinds(events).into_iter().filter(told).collect()
}

#[test]
fn a_task_follows_every_case_of_the_shared_table() {
    let table: Value = serde_json::from_str(TABLE).unwrap();
    for case in table["cases"].as_array().unwrap() {
        let steps = case["steps"].as_array().unwrap();
        let mut desk = Desk::new(!steps.iter().any(|row| row[0] == "instruction"));
        for (number, row) in steps.iter().enumerate() {
            let at = format!("{}, step {}: {}", case["name"], number + 1, row[0]);
            let (what, epoch) = (row[0].as_str().unwrap(), row[5].as_u64().unwrap());
            let events = desk.says(what);
            let says: Vec<_> = row[6].as_str().into_iter().collect();
            assert_eq!(holds_said(&events), says, "{at}");
            if what == "instruction" {
                let taken = events.iter().find(|event| event["type"] == "steer").unwrap();
                let expected = if row[1] == true { "taken" } else { "not_taken" };
                assert_eq!(taken["state"], expected, "{at}");
            }
            if what == "begin" {
                desk.before = epoch;
            }
            let voice = &desk.check.voice;
            if voice.task().is_none() {
                // The run is over. The bridge keeps what held it until the
                // next one begins, and here it goes with the run: there is
                // nothing left that it could hold.
                assert!(desk.check.engine.task.is_none() && voice.holder().is_none(), "{at}");
                continue;
            }
            assert_eq!(voice.holder().map(Holder::in_the_table), row[2].as_str(), "{at}");
            assert_eq!(json!(desk.check.engine.controls.free()), row[3], "{at}");
            assert_eq!(
                desk.check.engine.controls.standing("one").epoch + desk.before,
                epoch,
                "{at}"
            );
        }
    }
}

/// `grace` is about input after the words. The bridge knows only how long ago
/// the last one was, so after the button it forgives two seconds. Here the
/// counter tells the press itself from the next input, which always counts.
#[test]
fn a_spoken_resume_is_that_of_the_shared_table_and_the_next_touch_counts() {
    let table: Value = serde_json::from_str(TABLE).unwrap();
    for row in table["spoken_resume"].as_array().unwrap() {
        let mut desk = Desk::new(true);
        desk.check.take();
        if let Some(holder) = row[0].as_str() {
            assert_eq!(holds_said(&desk.says(holder)), ["paused"], "{row}");
            assert_eq!(desk.check.voice.holder().map(Holder::in_the_table), Some(holder));
        }
        assert_eq!(json!(desk.check.voice.resume(Holder::Voice, soon())), row[1], "{row}");
        desk.look();
        let resumed: &[&str] = if row[1] == true { &["resumed"] } else { &[] };
        assert_eq!(holds_said(&desk.check.take()), resumed, "{row}");
        let held = desk.check.voice.holder();
        assert_eq!(row[2], false, "the bridge gives no grace after it either");
        desk.touch();
        desk.look();
        let after = if held == Some(Holder::Button) {
            held
        } else {
            Some(Holder::Hands)
        };
        assert_eq!(desk.check.voice.holder(), after, "{row}");
    }
}

/// A press on Pause moves the counter too. It is still the button's pause: a
/// spoken "go on" must not undo it.
#[test]
fn the_press_that_pauses_is_no_touch_and_voice_cannot_undo_it() {
    let mut desk = Desk::new(true);
    assert_eq!(holds_said(&desk.says("pause_button")), ["paused"]);
    assert_eq!(desk.check.voice.holder(), Some(Holder::Button));
    assert!(!desk.check.voice.resume(Holder::Voice, soon()));
    desk.says("resume_button");
    // One for a task that is gone hides no touch.
    desk.touch();
    let cancelled = desk.check.engine.controls.token().clone();
    let command = json!({"dir":"command","type":"pause","task":"another"});
    desk.monitor
        .accept(&mut desk.check.engine, Message { command, cancelled });
    assert_eq!(desk.check.voice.holder(), Some(Holder::Hands));
}
