//! What a person can say while a task runs, with the outcome that `bridge/openskydive_bridge/live_voice.py` gives it.
use super::*;

const CALENDAR: &str = "read the calendar";

impl House {
    /// The task is between two questions, and does something by itself.
    fn at_work(stage: Stage) -> Self {
        let (mut house, question) = Self::asking(stage, DEMO);
        house.answer(&question, true);
        house.event("step");
        house
    }

    /// The word "stop", heard on this computer.
    fn stops(&mut self) {
        self.hears(&[START, STOP, END]);
        self.until(|e| e["type"] == "paused" && e["reason"] == "Paused by voice");
    }

    /// The service says something of its own after a call.
    fn replies(&self, times: usize, words: &str) {
        self.stage.sent("response.create", times);
        let id = format!("aloud{times}");
        self.stage.serve([
            json!({"type": "response.created", "response": {"id": id}}),
            json!({"type": "response.output_audio.delta", "response_id": id, "delta": STANDARD.encode([1; 9_600])}),
            json!({"type": "response.output_audio_transcript.delta", "response_id": id, "delta": words}),
            json!({"type": "response.done", "response": {"id": id, "usage": small_cost()}}),
        ]);
    }

    /// Allows every question from here on, until the task ends so.
    fn finishes(&mut self, task: &str, how: &str) {
        loop {
            let event = self.until(|e| e["task"] == task && (e["type"] == "confirm" || e["type"] == how));
            if event["type"] == how {
                return;
            }
            self.tell(json!({"type": "answer", "task": task, "id": event["id"], "allow": true}));
        }
    }
}

#[test]
fn a_spoken_stop_pauses_and_a_spoken_continue_goes_on() {
    let mut house = House::at_work(Stage::default());
    house.stops();
    house.says("continue", json!({"kind": "resume"}));
    house.event("resumed");
    house.question();
    // The task and the conversation tell theirs from two threads.
    house.quiet(Duration::from_millis(100));
    let went_on = |e: &Value| e["type"] == "voice_intent" && e["intent"] == "resume" && e["done"] == true;
    assert!(house.seen.iter().any(went_on));
}

#[test]
fn an_exit_said_to_a_paused_task_ends_it_and_one_said_to_a_running_task_pauses_it() {
    let mut house = House::at_work(Stage::default());
    house.says("exit", json!({"kind": "stop"}));
    house.until(|e| e["type"] == "paused" && e["reason"] == "Paused by voice");
    none_of(
        &house.quiet(Duration::from_millis(300)),
        &["stopped", "step", "resumed"],
    );
    house.says("exit", json!({"kind": "stop"}));
    house.event("stopped");
    assert!(!house.agent.is_busy());
}

#[test]
fn a_request_said_during_a_task_starts_after_it_and_not_after_a_stop() {
    for stops in [false, true] {
        let (mut house, question) = House::asking(Stage::default(), DEMO);
        house.says(CALENDAR, json!({"kind": "request"}));
        let queue = house.event("voice_queue");
        assert_eq!((&queue["count"], &queue["text"]), (&json!(1), &json!(CALENDAR)));
        none_of(&house.quiet(Duration::from_millis(100)), &["voice_request"]);
        if stops {
            house.tell(json!({"type": "stop", "task": "t1"}));
            house.event("stopped");
        } else {
            house.answer(&question, true);
            house.finishes("t1", "done");
        }
        let empty = house.event("voice_queue");
        assert_eq!(empty["count"], 0);
        house.quiet(Duration::from_millis(1_800));
        let asked: Vec<_> = house.seen.iter().filter(|e| e["type"] == "voice_request").collect();
        if stops {
            assert!(asked.is_empty(), "{asked:?}");
        } else {
            assert_eq!((asked.len(), &asked[0]["submit"]), (1, &json!(true)));
            assert!(asked[0]["text"].as_str().unwrap().contains(CALENDAR));
        }
    }
}

#[test]
fn a_waiting_request_is_dropped_by_the_button_and_by_voice() {
    for aloud in [false, true] {
        let (mut house, question) = House::asking(Stage::default(), DEMO);
        house.says(CALENDAR, json!({"kind": "request"}));
        house.event("voice_queue");
        if aloud {
            house.says("forget the calendar", json!({"kind": "cancel_queued"}));
        } else {
            house.tell(json!({"type": "voice_queue_cancel"}));
        }
        assert_eq!(house.event("voice_queue")["count"], 0, "{aloud}");
        house.quiet(Duration::from_millis(200));
        // The question may have been asked again: speaking held the task.
        house.answer(&question, true);
        house.finishes("t1", "done");
        house.quiet(Duration::from_millis(1_800));
        assert_eq!(house.count("voice_request"), 0, "{aloud}");
    }
}

#[test]
fn small_talk_and_an_acknowledgement_do_what_the_bridge_does_with_them() {
    let mut house = House::at_work(Stage::default());
    house.says("okay", json!({"kind": "ack"}));
    house.question();
    assert_eq!(house.count("stopped"), 0);

    // A question holds the task until the person goes on.
    let mut house = House::at_work(Stage::default());
    house.says("what is that", json!({"kind": "question"}));
    house.until(|e| e["type"] == "paused" && e["reason"] != "Holding…");
    none_of(
        &house.quiet(Duration::from_millis(1_200)),
        &["step", "confirm", "resumed"],
    );
    house.says("continue", json!({"kind": "resume"}));
    house.event("resumed");
    house.question();
}

#[test]
fn a_change_that_does_not_say_which_one_is_asked_about_before_it_is_made() {
    let mut house = House::at_work(Stage::default());
    house.says("change that one", json!({"kind": "change", "needs_which": true}));
    assert_eq!(house.intent("steer")["note"], strings::CLARIFY_EN);
    house.replies(2, "Which one do you mean?");
    assert!(house.told().contains("Ask the user aloud"));
    assert_eq!(house.intent("pause")["note"], strings::CLARIFY_HELD);
    none_of(&house.quiet(Duration::from_millis(100)), &["voice_steer", "resumed"]);
    assert!(house.seen.iter().any(|e| e["reason"] == "Paused by voice"));

    // With a question open nothing runs, so nothing is paused either.
    let (mut house, _) = House::asking(Stage::default(), PLANNER);
    house.says("change that one", json!({"kind": "change", "needs_which": true}));
    house.replies(2, "Which one do you mean?");
    none_of(&house.quiet(Duration::from_millis(200)), &["voice_steer", "paused"]);
    house.says("the blue one", json!({"kind": "change"}));
    let change = house.event("voice_steer");
    assert_eq!(
        (&change["task"], &change["text"]),
        (&json!("t1"), &json!("change that one, the blue one"))
    );
    house.change("t1", change["text"].as_str().unwrap());
    house.until(|e| e["type"] == "steer" && e["state"] == "taken");
}

#[test]
fn a_request_split_by_a_breath_is_one_request() {
    // The second half began before the first was answered.
    let mut house = House::listening(Stage::default(), SILENT, DEMO);
    house.hears(&[START, SPEECH, END, START, SPEECH]);
    let first = house.spoke();
    house.makes_of(
        first,
        "open the notes and",
        json!({"kind": "request", "complete": false}),
    );
    none_of(&house.quiet(Duration::from_millis(200)), &["voice_request"]);
    house.hears(&[END]);
    let second = house.spoke();
    house.makes_of(second, "then read the calendar", json!({"kind": "unclear"}));
    assert_eq!(
        house.event("voice_request")["text"],
        "open the notes and then read the calendar"
    );
    house.quiet(Duration::from_millis(1_800));
    assert_eq!(house.count("voice_request"), 1);

    // It was said once the task had begun, or was about to.
    for begun in [true, false] {
        let mut house = House::listening(Stage::default(), SILENT, PLANNER);
        house.says("open the notes and", json!({"kind": "request", "complete": false}));
        assert_eq!(house.event("voice_request")["text"], "open the notes and");
        if begun {
            house.start("t1", "open the notes and");
            house.question();
        }
        house.says("then read the calendar", json!({"kind": "change"}));
        if !begun {
            eventually("the second half was not taken", || {
                house.told().matches("function_call_output").count() == 2
            });
            house.start("t1", "open the notes and");
        }
        let change = house.event("voice_steer");
        assert_eq!(
            (&change["task"], &change["text"]),
            (&json!("t1"), &json!("open the notes and then read the calendar")),
            "{begun}"
        );
        house.change("t1", change["text"].as_str().unwrap());
        house.until(|e| e["type"] == "steer" && e["state"] == "taken");
    }
}

#[test]
fn numbers_that_were_heard_differently_start_nothing() {
    let mut house = House::listening(Stage::default(), SILENT, DEMO);
    house.says(
        "send 50 dollars to the shop",
        json!({"kind": "request", "evidence": "send 15 dollars to the shop"}),
    );
    let told = house.until(|e| e["type"] == "voice_intent");
    assert_eq!(told["done"], false, "{told}");
    none_of(&house.quiet(Duration::from_millis(1_800)), &["voice_request"]);
}

#[test]
fn what_was_said_as_the_task_ended_is_a_new_request_after_it() {
    let (mut house, question) = House::asking(Stage::default(), DEMO);
    house.answer(&question, true);
    house.event("step");
    let last = house.question();
    // Nobody holds a task that waits at a question, and after this one it only finishes.
    house.hears(&[START, SPEECH]);
    house.until(|e| e["type"] == "voice_activity" && e["state"] == "hearing");
    house.answer(&last, true);
    house.event("done");
    house.hears(&[END]);
    let n = house.spoke();
    house.makes_of(n, "now read the calendar", json!({"kind": "change"}));
    let request = house.event("voice_request");
    let text = request["text"].as_str().unwrap();
    assert!(
        text.contains(REQUEST) && text.ends_with("now read the calendar"),
        "{text}"
    );
}

#[test]
fn a_connection_lost_in_a_sentence_leaves_the_task_to_the_person() {
    let mut house = House::at_work(Stage::default());
    house.hears(&[START, LONG, SPEECH]);
    house.event("paused");
    house.stage.sent("input_audio_buffer.append", 1);
    house.stage.server.lock().unwrap().gone = true;
    house.until(|e| e["type"] == "live_voice" && e["connected"] == false);
    house.stage.server.lock().unwrap().gone = false;
    house.hears(&[SPEECH, END]);
    house.until(|e| e["type"] == "paused" && e["reason"] == "Paused by voice");
    none_of(
        &house.quiet(Duration::from_millis(1_500)),
        &["step", "confirm", "resumed"],
    );
    // What was lost may have been a change, so only the button or the sentence said again goes on.
    house.says("continue", json!({"kind": "resume"}));
    let told = house.intent("resume");
    assert_eq!(
        (&told["done"], &told["note"]),
        (&json!(false), &json!(strings::UNDELIVERED_EN))
    );
    none_of(
        &house.quiet(Duration::from_millis(200)),
        &["step", "confirm", "resumed"],
    );
    house.tell(json!({"type": "resume", "task": "t1"}));
    house.question();
}

#[test]
fn no_answer_is_paid_for_with_the_sound_off() {
    for sound in [true, false] {
        let mut house = House::listening(Stage::default(), SILENT, DEMO);
        house.tell(json!({"type": "voice_sound", "on": sound}));
        house.says("what is a spreadsheet", json!({"kind": "question"}));
        if sound {
            house.replies(2, "A table that counts.");
        }
        house.quiet(Duration::from_millis(400));
        let asked = house.told().matches("response.create").count();
        assert_eq!(asked, if sound { 2 } else { 1 });
    }
}

#[test]
fn a_stop_said_before_a_request_begins_holds_that_task_and_no_other() {
    for own in [true, false] {
        let mut house = House::listening(Stage::default(), SILENT, DEMO);
        house.says(REQUEST, json!({"kind": "request"}));
        house.event("voice_request");
        house.hears(&[START, STOP, END]);
        house.intent("pause");
        house.start("t1", if own { REQUEST } else { "typed by hand" });
        if own {
            house.until(|e| e["type"] == "paused" && e["reason"] == "Paused by voice");
            none_of(
                &house.quiet(Duration::from_millis(300)),
                &["step", "confirm", "resumed"],
            );
            let last = house
                .seen
                .iter()
                .rev()
                .find(|e| e["type"] == "thinking" || e["type"] == "paused");
            assert_eq!(last.unwrap()["type"], "paused", "the page shows the pause");
            house.says("continue", json!({"kind": "resume"}));
        }
        house.question();
    }
}

#[test]
fn a_change_that_was_lost_at_a_question_pauses_the_task_whatever_the_answer_was() {
    let mut house = House::listening(Stage::default(), Shares::default(), DEMO);
    house.start("t1", REQUEST);
    let question = house.question();
    house.hears(&[START, LONG, SPEECH, END]);
    let n = house.spoke();
    house.makes_of(n, "", json!({"kind": "change", "evidence": "save it as a draft"}));
    house.until(|e| e["type"] == "paused" && e["reason"] == "Paused by voice");
    house.answer(&question, true);
    none_of(
        &house.quiet(Duration::from_millis(300)),
        &["step", "confirm", "resumed"],
    );
    house.tell(json!({"type": "resume", "task": "t1"}));
    house.question();
}

#[test]
fn nothing_that_waited_for_a_stopped_task_starts_behind_a_typed_one() {
    let (mut house, _) = House::asking(Stage::default(), DEMO);
    house.says(CALENDAR, json!({"kind": "request"}));
    house.event("voice_queue");
    house.tell(json!({"type": "stop", "task": "t1"}));
    house.event("stopped");
    house.start("t2", "typed by hand");
    house.finishes("t2", "done");
    let queue = house.seen.iter().rev().find(|e| e["type"] == "voice_queue");
    assert_eq!(queue.unwrap()["count"], 0);
    house.quiet(Duration::from_millis(1_800));
    assert_eq!(house.count("voice_request"), 0);
}
