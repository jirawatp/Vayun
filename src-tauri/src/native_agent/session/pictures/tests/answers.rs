//! What a task does with an answer that proposes nothing. The bridge gave its models the reason and let them go on
//! (`NO_TARGET`, `NOT_AN_APP` and their like in live_brain.py), so a single slip never ended a long task. A step that is
//! not allowed ends it here all the same.
use super::{
    lists::{case, click, finish, read_notes, CHAT, FORM, LOCAL},
    *,
};
use crate::native_agent::hosted::{CONTROLS, REALTIME_HANDOFF};

const SLIP: &str = "The last step did not run: The model did not return one supported action or a final answer. ";

fn wires(case: &Case) -> Vec<Value> {
    let sent = &case.engine.scripted.as_ref().unwrap().sent;
    let user = |wire: &str| {
        let body: Value = serde_json::from_str(wire).unwrap();
        let text = body["messages"].as_array().unwrap().last().unwrap()["content"].clone();
        serde_json::from_str(text.as_str().unwrap()).unwrap()
    };
    sent.iter().map(|sent| user(&sent.wire)).collect()
}

#[test]
fn the_model_hears_of_a_wrong_answer_and_the_person_agrees_to_the_next_look() {
    let wrong = [
        json!({"text":"I will save it now"}),
        json!({"thought":"Now I save","action":{"version":1,"kind":"read","app":"Notes"}}),
        json!("I will save it now"),
        json!([1]),
        json!({}),
    ];
    for (args, model) in [
        (&["--local-act"][..], LOCAL),
        (&["--cloud-bar", CONTROLS], CHAT),
        (&[REALTIME_HANDOFF, CONTROLS], "qwen-omni"),
    ] {
        for answer in &wrong {
            let answers = vec![read_notes(), answer.clone(), click(1), finish()];
            let mut case = case(
                args,
                model,
                None,
                answers,
                vec![Ok(FORM), Ok(FORM), Ok("Clicked"), Ok(FORM)],
            );
            let ask = case.start("act").0;
            let ask = asked(&case.yes(&ask)).0;
            // The answer to the first look cannot be used. A second look is offered, and says why.
            let (ask, question) = asked(&case.yes(&ask));
            assert!(
                question.starts_with("The last step did not run: "),
                "{answer} {question}"
            );
            assert!(
                question.contains("Read the ") && case.calls() == ["list", "read"],
                "{question}"
            );
            // After its yes the model gets the new list and a word on its answer, and the task goes on to its end.
            let (ask, question) = asked(&case.yes(&ask));
            assert!(question.contains("Save"), "{question}");
            let sent = wires(&case);
            assert_eq!(sent.len(), 3);
            assert!(sent[1].get("last_answer").is_none());
            assert!(sent[2]["last_answer"]
                .as_str()
                .unwrap()
                .starts_with("Not used, and nothing was done."));
            assert_eq!(sent[2]["window"], FORM);
            let ask = asked(&case.yes(&ask)).0;
            let end = case.yes(&ask);
            assert_eq!(end.last().unwrap()["type"], "done", "{end:?}");
            assert!(wires(&case)[3].get("last_answer").is_none());
        }
    }
}

#[test]
fn before_any_look_the_person_is_asked_again_and_hears_that_the_request_counts() {
    let answers = vec![json!({"text":"Hello"}), json!({"done":"Four"})];
    let mut case = case(&["--cloud-bar", CONTROLS], CHAT, None, answers, vec![]);
    let (ask, first) = case.start("act");
    let (ask, again) = asked(&case.yes(&ask));
    let note = "Vayun could not use the model's last answer. It counts, so 39 of 40 requests are left. ";
    assert_eq!(again, format!("{note}{first}"));
    assert_eq!(case.yes(&ask).last().unwrap()["type"], "done");
}

#[test]
fn a_step_that_is_not_allowed_still_ends_the_task() {
    let read = |app: &str| json!({"action":{"version":1,"kind":"read","app":app}});
    for (only, answer) in [
        (None, json!({"action":{"version":1,"kind":"press","app":"Notes"}})),
        // An input in an app that nobody has read, and a tool that it does not have.
        (
            None,
            json!({"action":{"version":1,"kind":"key","app":"Paint","text":"Escape"}}),
        ),
        (None, json!({"locate":{"app":"Notes","description":"Save"}})),
        (Some("Notes"), read("Mail")),
    ] {
        let answers = vec![read("Notes"), answer.clone()];
        let mut case = case(&["--cloud-bar", CONTROLS], CHAT, only, answers, vec![Ok(FORM)]);
        let ask = case.start("act").0;
        let ask = asked(&case.yes(&ask)).0;
        let end = case.yes(&ask);
        assert_eq!(end.last().unwrap()["type"], "failed", "{answer} {end:?}");
        assert_eq!(wires(&case).len(), 2);
    }
}

#[test]
fn a_model_that_keeps_answering_wrongly_ends_the_task_with_the_reason() {
    let answers = std::iter::once(read_notes())
        .chain(std::iter::repeat_n(json!({}), 4))
        .collect();
    let mut case = case(&["--local-act"], LOCAL, None, answers, vec![Ok(FORM); 4]);
    let mut ask = case.start("act").0;
    ask = asked(&case.yes(&ask)).0;
    for _ in 0..3 {
        let (next, question) = asked(&case.yes(&ask));
        assert!(question.starts_with(SLIP), "{question}");
        ask = next;
    }
    let end = case.yes(&ask);
    assert_eq!(end.last().unwrap()["type"], "failed", "{end:?}");
    assert_eq!(
        end.last().unwrap()["reason"],
        SLIP["The last step did not run: ".len()..].trim()
    );
}

#[test]
fn a_guide_looks_again_by_itself_within_the_yes_for_its_looks() {
    let read = json!({"action":{"version":1,"kind":"read","app":"Notes"}});
    let answers = vec![read, json!({"guide":1}), finish()];
    let mut case = case(&["--local-preview"], LOCAL, None, answers, vec![Ok(FORM), Ok(FORM)]);
    let ask = case.start("guide").0;
    let ask = asked(&case.yes(&ask)).0;
    let end = case.yes(&ask);
    assert_eq!(end.last().unwrap()["type"], "done", "{end:?}");
    assert!(wires(&case)[2]["last_answer"].is_string());
}

#[test]
fn a_final_answer_has_room_in_every_language() {
    // About 1300 Thai letters, as for a summary of a page.
    let long = "สรุป".repeat(330);
    for (args, model) in [(&["--local-act"][..], LOCAL), (&["--cloud-bar", CONTROLS], CHAT)] {
        let mut case = case(args, model, None, vec![json!({"done":long})], vec![]);
        let ask = case.start("act").0;
        let end = case.yes(&ask);
        assert_eq!(end.last().unwrap()["summary"], long.as_str(), "{end:?}");
    }
}

#[test]
fn a_text_that_no_question_can_show_goes_back_to_the_model_that_wrote_it() {
    // 1500 Thai letters are within the limit of one action and beyond that of one question.
    let paste =
        |letters: usize| json!({"action":{"version":1,"kind":"paste","app":"Notes","text":"ก".repeat(letters)}});
    let answers = vec![read_notes(), paste(1500), paste(700), finish()];
    let acts = vec![Ok(FORM), Ok(FORM), Ok("Pasted"), Ok(FORM)];
    let mut case = case(&["--cloud-bar", CONTROLS], CHAT, None, answers, acts);
    let ask = case.start("act").0;
    let ask = asked(&case.yes(&ask)).0;
    let (ask, question) = asked(&case.yes(&ask));
    assert!(question.contains("Send it in shorter parts."), "{question}");
    let (_, question) = asked(&case.yes(&ask));
    assert!(question.contains(&"ก".repeat(700)), "{question}");
    let told = wires(&case)[2]["recent_steps"].to_string();
    assert!(told.contains("Send it in shorter parts."), "{told}");
}
