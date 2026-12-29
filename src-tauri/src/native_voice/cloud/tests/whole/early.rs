//! A task that gets ready on a sentence's first words (`test_early_start.py`), with the rule of this app on top: its
//! model and its questions wait for the whole sentence.
use super::*;

const EARLY: Shares = Shares { early: true, ..SILENT };
const WHOLE: &str = "open the notes and read the calendar";

impl House {
    /// The person still speaks, and the page did what voice asked it to.
    fn begins(task: &'static [&'static str]) -> Self {
        let mut house = Self::listening(Stage::default(), EARLY, task);
        house.hears(&[START, NOTES_WORDS, SPEECH]);
        let request = house.event("voice_request");
        assert_eq!((&request["text"], &request["early"]), (&json!(REQUEST), &json!(true)));
        house.tell(
            json!({"type": "start", "task": "t1", "mode": "act", "text": REQUEST, "early": true,
                          "ui": ["confirm_picture"]}),
        );
        house
    }

    /// The service has the whole sentence, and makes this of it.
    fn ends(&mut self, words: &str, call: Value) {
        self.hears(&[END]);
        let n = self.spoke();
        self.makes_of(n, words, call);
    }
}

#[test]
fn a_task_is_ready_while_the_person_speaks_and_asks_only_about_the_whole_sentence() {
    let mut house = House::begins(PLANNER);
    house.event("thinking");
    none_of(
        &house.quiet(Duration::from_millis(300)),
        &["confirm", "step", "stopped", "failed"],
    );
    assert!(house.agent.is_busy() && house.agent.voiced());
    house.ends(WHOLE, json!({"kind": "request"}));
    let rest = house.event("voice_steer");
    assert_eq!((&rest["task"], &rest["text"]), (&json!("t1"), &json!(WHOLE)));
    none_of(&house.seen, &["confirm", "step"]);
    house.change("t1", WHOLE);
    let taken = house.event("steer");
    assert_eq!((&taken["state"], &taken["whole"]), (&json!("taken"), &json!(true)));
    // The page shows the whole sentence as the request by now.
    house.question();
    none_of(
        &house.quiet(Duration::from_millis(1_200)),
        &["confirm", "step", "voice_request"],
    );
    assert_eq!(house.count("voice_request"), 1, "the sentence is one request");
}

#[test]
fn a_sentence_that_was_no_request_leaves_nothing_behind() {
    let mut house = House::begins(PLANNER);
    house.event("thinking");
    house.ends("open the notes were his last words", json!({"kind": "unclear"}));
    let ended = house.event("stopped");
    assert_eq!((&ended["task"], &ended["withdrawn"]), (&json!("t1"), &json!(true)));
    none_of(&house.quiet(Duration::from_millis(300)), &["voice_steer"]);
    none_of(&house.seen, &["confirm", "step", "failed"]);
    assert!(!house.agent.is_busy());
    // The next sentence is heard as any other.
    house.says("read the calendar", json!({"kind": "request"}));
    house.until(|e| e["type"] == "voice_request" && e["text"] == "read the calendar" && e.get("early").is_none());
}

#[test]
fn a_task_nobody_finished_asking_for_ends_with_the_voice_that_heard_it() {
    let mut house = House::begins(PLANNER);
    house.event("thinking");
    house.off();
    let ended = house.event("stopped");
    assert_eq!(ended["withdrawn"], true);
    none_of(&house.quiet(Duration::from_millis(300)), &["confirm", "step", "failed"]);
    assert!(!house.agent.is_busy());
}

#[test]
fn a_task_with_nothing_to_get_ready_begins_with_the_whole_sentence() {
    let mut house = House::begins(DEMO);
    assert_eq!(house.event("stopped")["withdrawn"], true);
    assert!(!house.agent.is_busy());
    house.ends(WHOLE, json!({"kind": "request"}));
    let request = house.until(|e| e["type"] == "voice_request" && e["text"] == WHOLE);
    assert!(request.get("early").is_none());
    none_of(&house.seen, &["confirm", "step", "voice_steer"]);
    house.start("t2", WHOLE);
    house.question();
}

#[test]
fn a_task_begins_early_only_where_the_person_turned_it_on() {
    let mut house = House::listening(Stage::default(), SILENT, PLANNER);
    house.hears(&[START, NOTES_WORDS, SPEECH]);
    none_of(&house.quiet(Duration::from_millis(400)), &["voice_request"]);
    house.ends(WHOLE, json!({"kind": "request"}));
    assert!(house.event("voice_request").get("early").is_none());
}
