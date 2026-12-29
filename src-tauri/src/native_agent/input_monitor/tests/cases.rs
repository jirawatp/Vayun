//! The table that bridge/tests/test_shared_cases.py runs against hands_off.py.
//!
//! The bridge knows only how long ago the desktop's last input was, so it must
//! guess whose it was. This worker compares the counter itself, before every
//! step and right before every input. Only for what follows on from a start it
//! asks for the time, by the same rule. So it may find a person where the
//! bridge does not, and never the other way round.
use super::*;

const TABLE: &str = include_str!("../../../../../qa/windows-runtime/hands-off-cases.json");

const LATCH: &str = "a touch pauses the task until the person lets it go on, however long ago it was";
const OWN: &str = "only input between the start and the end of a click is its own";
const BLIND: &str = "a counter that cannot be read is a pause";

/// Where this worker pauses and the bridge goes on, and why.
const STRICTER: [(&str, &str); 3] = [
    ("input older than the window", LATCH),
    ("close to the agent's click", OWN),
    ("a desktop that cannot tell", BLIND),
];

/// Every answer to "active" in the order of the timeline.
fn answers(timeline: &[Value]) -> Vec<(bool, bool)> {
    const ZERO: u32 = 1_000_000;
    free::switch(true);
    arm(false);
    INPUT.set(Some(ZERO));
    POSITION.set(Some([1, 2]));
    let mut answers = Vec::new();
    for row in timeline {
        CLOCK.set(ZERO + (row[0].as_f64().unwrap() * 1000.0).round() as u32);
        match row[1].as_str().unwrap() {
            "input" => INPUT.set(Some(CLOCK.get())),
            "silent" => INPUT.set(None),
            // Each lets go of a pause or a question, during which nobody
            // watches. The watch starts again from the counter of then.
            what @ ("start" | "resume" | "answer" | "spoken_resume") => {
                arm(false);
                arm(true);
                if what != "spoken_resume" {
                    grace::begin();
                }
            }
            "look" => drop(interrupted()),
            "step" => drop(dispatch_sent(true)),
            "step_over" => after_dispatch(true),
            "active" => {
                let active = interrupted();
                assert_eq!(before_dispatch().is_err(), active);
                answers.push((row[2].as_bool().unwrap(), active));
            }
            other => panic!("{other} is new in the table"),
        }
    }
    arm(false);
    answers
}

#[test]
fn the_persons_input_is_found_in_every_case_of_the_shared_table() {
    let table: Value = serde_json::from_str(TABLE).unwrap();
    assert_eq!(
        [&table["seconds"]["grace"], &table["seconds"]["chain"]],
        [grace::GRACE, grace::CHAIN]
            .map(|ms| json!(f64::from(ms) / 1000.0))
            .each_ref()
    );
    let cases = table["cases"].as_array().unwrap();
    let mut stricter = Vec::new();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let answers = answers(case["timeline"].as_array().unwrap());
        assert!(!answers.is_empty(), "{name}");
        for (person, found) in &answers {
            assert!(!person || *found, "{name}: the person was not noticed");
        }
        if answers.iter().any(|(person, found)| person != found) {
            stricter.push(name);
        }
    }
    // The same order as in the table, and no reason for a case that is gone.
    assert_eq!(stricter, STRICTER.map(|(name, _)| name));
}
