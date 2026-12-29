use super::*;
use crate::native_agent::fake_model::{says, serve};
use std::ffi::OsStr;

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

fn talk(origin: &str, base: &str, actions: &str) -> Result<Talk, &'static str> {
    let launch = Invocation {
        program: Default::default(),
        cwd: Default::default(),
        args: ["--native-agent", "--task-policy", "Notes"].map(Into::into).into(),
        env: vec![
            ("VAYUN_PROVIDER".into(), "custom".into()),
            ("VAYUN_MODEL".into(), "own".into()),
            ("VAYUN_API_BASE".into(), base.into()),
        ],
    };
    let raw = json!({"app":"Notes","actions":serde_json::from_str::<Value>(actions).unwrap(),"model_origin":origin});
    let policy = policy_worker::bind(&launch, OsStr::new(&raw.to_string()))?;
    Talk::new(&launch, &policy)
}

fn call(view: &str) -> Value {
    json!({"action":{"version":1,"kind":"read","app":"Notes","view":view}})
}

fn input(body: &Value) -> Value {
    let text = body["messages"][1]["content"][0]["text"].as_str().unwrap();
    serde_json::from_str(text).unwrap()
}

#[test]
fn one_conversation_keeps_its_turns_and_the_newest_read_of_each_kind_and_sends_no_key() {
    input_monitor::arm_for_test();
    let done = json!({"done":"Two notes."});
    let (port, server) = serve(vec![
        says("custom", &call("tree")),
        says("custom", &call("image")),
        says("custom", &done),
        says("custom", &json!({"done":"The same."})),
    ]);
    let origin = format!("http://127.0.0.1:{port}");
    let mut talk = talk(&origin, &format!("{origin}/v1"), r#"["image","tree"]"#).unwrap();
    let run = AtomicBool::new(false);
    let list = |rows| WindowList::fixture("Notes", rows);
    talk.ask(
        "What is open?",
        "act",
        Some(json!({"Notes":["Titles are red."]}).into()),
    );
    assert!(!talk.continues() && talk.holds() == [false, false]);
    assert_eq!(talk.next(&run), Ok(Reply::Read(call("tree")["action"].clone())));
    talk.see_text(list("1 text Old [1,2,3,4]")).unwrap();
    talk.see_text(list("1 text Draft [1,2,3,4]")).unwrap();
    assert!(talk
        .see_text(WindowList::fixture("Mail", "1 text X [1,2,3,4]"))
        .is_err());
    talk.next(&run).unwrap();
    talk.see_picture(WindowImage::fixture("Notes", PNG.into()).unwrap())
        .unwrap();
    talk.refused("Not this one.");
    let Ok(Reply::Done(answer)) = talk.next(&run) else {
        panic!()
    };
    talk.close(Some(&answer));
    talk.ask("And now?", "guide", None);
    assert!(talk.continues() && talk.holds() == [true, true]);
    assert_eq!(talk.next(&run), Ok(Reply::Done("The same.".into())));

    let sent = server.join().unwrap();
    assert_eq!(sent.len(), 4);
    for one in &sent {
        let head = one.head.to_lowercase();
        assert!(head.starts_with("post /v1/chat/completions "), "{head}");
        assert!(!head.contains("authorization") && !head.contains("key"), "{head}");
        let rules = one.body["messages"][0]["content"].as_str().unwrap();
        let calls = [call("tree"), call("image")].map(|call| call.to_string()).join(" or ");
        assert!(
            rules.contains(&format!("The only permitted calls are {calls}.")),
            "{rules}"
        );
    }
    let [first, second, third, last] = [0, 1, 2, 3].map(|at| input(&sent[at].body));
    assert_eq!(
        first,
        json!({"goal":"What is open?","app":"Notes","steps":[],"app_notes":{"Notes":["Titles are red."]}})
    );
    // Only the newest text goes along.
    assert_eq!(second["window_text"], "1 text Draft [1,2,3,4]");
    assert!(!sent[1].body.to_string().contains("Old") && !sent[1].body.to_string().contains("image_url"));
    assert_eq!(
        third["steps"],
        json!(["read tree", "read tree", "read image", "Not this one."])
    );
    let picture = |at: usize| sent[at].body["messages"][1]["content"][1]["image_url"]["url"].clone();
    assert_eq!(picture(2), json!(format!("data:image/png;base64,{PNG}")));
    assert!(third.get("from_earlier_turn").is_none());
    // The follow-up has the first request, its answer and what was read for it, and no notes of its own.
    assert_eq!(
        last["earlier_turns"],
        json!([{"request":"What is open?","answer":"Two notes."}])
    );
    assert_eq!(last["from_earlier_turn"], json!(["window_text", "picture"]));
    assert_eq!(
        (&last["window_text"], &last["steps"]),
        (&second["window_text"], &json!([]))
    );
    assert!(last.get("app_notes").is_none() && picture(3) == picture(2));
    let rules = |at: usize| sent[at].body["messages"][0]["content"].as_str().unwrap().to_owned();
    assert!(rules(3).contains(GUIDE) && !rules(0).contains(GUIDE));
}

#[test]
fn the_server_is_the_one_the_policy_names_and_the_views_are_the_listed_ones() {
    let one = talk("http://localhost:9", "http://localhost:9/v1", r#"["tree"]"#).unwrap();
    assert_eq!(one.url.as_str(), "http://localhost:9/v1/chat/completions");
    assert_eq!(one.calls, call("tree").to_string());
    for base in [
        "http://localhost:8/v1",
        "http://127.0.0.1:9/v1",
        "http://localhost:9/v1/x",
    ] {
        assert!(talk("http://localhost:9", base, r#"["tree"]"#).is_err(), "{base}");
    }
}

#[test]
fn an_answer_is_one_call_or_one_text_and_nothing_else() {
    let text = "a".repeat(ANSWER);
    assert_eq!(
        answer(r#"{"done":" Fine.\nBye. "}"#),
        Some(Reply::Done("Fine.\nBye.".into()))
    );
    assert_eq!(answer(&json!({"done":text}).to_string()), Some(Reply::Done(text)));
    // Also a call that the policy will refuse. It reads the model's own words.
    let odd = json!({"kind":"click","app":"Mail"});
    assert_eq!(answer(&json!({"action":odd}).to_string()), Some(Reply::Read(odd)));
    let long = json!({"done":"a".repeat(ANSWER + 1)}).to_string();
    for bad in [
        "",
        "Fine.",
        "[]",
        "{}",
        r#"{"done":""}"#,
        r#"{"done":1}"#,
        r#"{"done":"a\u0000b"}"#,
        r#"{"done":"a","action":{}}"#,
        r#"{"done":"a","done":"b"}"#,
        r#"{"action":"computer.app(\"Notes\").read(view=\"image\")"}"#,
        r#"{"action":[]}"#,
        r#"{"steps":[]}"#,
        &long,
    ] {
        assert_eq!(answer(bad), None, "{bad}");
    }
}

#[test]
fn turns_time_and_words_have_bounds() {
    input_monitor::arm_for_test();
    let mut talk = talk("http://localhost:9", "http://localhost:9/v1", r#"["tree"]"#).unwrap();
    let run = AtomicBool::new(false);
    assert_eq!(talk.next(&run), Err(LIMIT), "nothing was asked");
    talk.ask("Goal", "act", None);
    assert!(talk.change("Only the red ones") && talk.goal.ends_with("\n\nChanged while it ran: Only the red ones"));
    let goal = talk.goal.clone();
    assert!(!talk.change(&"a".repeat(GOAL)) && talk.goal == goal);
    assert_eq!(talk.next(&AtomicBool::new(true)), Err(STOPPED));
    assert_eq!(talk.left, MAX_TURNS, "nothing was sent");
    talk.left = 0;
    assert_eq!(talk.next(&run), Err(LIMIT));
    // A stopped request stays in the conversation without an answer, and old turns make room.
    talk.ask("Next", "act", None);
    assert_eq!(
        input(&talk.body())["earlier_turns"],
        json!([{"request":goal,"answer":null}])
    );
    for at in 0..HISTORY * 2 {
        talk.close(Some(&"b".repeat(ANSWER)));
        talk.ask(&format!("Turn {at}"), "act", None);
    }
    let size: usize = talk.earlier.iter().map(|turn| turn.request.len() + ANSWER).sum();
    assert!(talk.earlier.len() <= HISTORY && size <= HISTORY_BYTES && !talk.earlier.is_empty());
    assert_eq!(
        talk.earlier.back().unwrap().request,
        format!("Turn {}", HISTORY * 2 - 2)
    );
}
