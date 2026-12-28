//! Cross-turn regression tests with no network, devices or wall-clock sleeps.
use super::*;

fn ready() -> Session {
    let (mut session, _) = Session::open(
        Consent {
            cloud_voice: true,
            screen: false,
        },
        Setup {
            instructions: String::new(),
            tools: vec![super::super::port::intent_tool()],
            language_prompt: None,
            task: None,
        },
    )
    .unwrap();
    assert!(session.setup(&json!({"type":"session.updated"})).unwrap());
    session
}

fn submit(s: &mut Session) {
    s.speech_start().unwrap();
    s.audio(&[1, 0, 0, 0]).unwrap();
    s.speech_end().unwrap();
}

#[test]
fn stale_card_text_never_accompanies_an_idle_turn() {
    let mut s = ready();
    s.set_task(Some(TaskView {
        question: Some("stale card".into()),
        progress: Some("stale task".into()),
        ..Default::default()
    }));
    for step in s.speech_start().unwrap() {
        if let Step::Send(event) = step {
            assert!(!event.as_str().contains("stale"));
        }
    }
}

#[test]
fn replayed_ids_cannot_bind_a_fresh_turn_or_bill_it_again() {
    let mut s = ready();
    let item = json!({"type":"input_audio_buffer.committed","item_id":"mic1"});
    let response = json!({"type":"response.created","response":{"id":"r1"}});
    let words = json!({"type":"conversation.item.input_audio_transcription.completed","item_id":"mic1",
        "transcript":"hello","usage":{"type":"duration","seconds":2}});
    let done = json!({"type":"response.done","response":{"id":"r1","usage":{"input_tokens":1}}});
    submit(&mut s);
    s.receive(&item).unwrap();
    s.receive(&response).unwrap();
    assert!(matches!(
        s.receive(&words).unwrap().as_slice(),
        [Step::Emit(LiveEvent::Heard { .. })]
    ));
    assert!(s.receive(&words).unwrap().is_empty());
    let first = s.receive(&done).unwrap();
    assert!(matches!(
        first.as_slice(),
        [Step::Emit(LiveEvent::Usage(_)), Step::Emit(LiveEvent::TurnDone)]
    ));
    submit(&mut s);
    for event in [item, response, words, done] {
        assert!(s.receive(&event).unwrap().is_empty());
    }
    let turn = s.pending.front().unwrap();
    assert!(turn.response.is_none() && turn.item.is_none() && !turn.done);
    assert!(turn.transcript.is_none() && turn.usd == 0.0);
}

#[test]
fn repeated_calls_after_words_and_duplicate_keys_have_no_authority() {
    let mut s = ready();
    submit(&mut s);
    for event in [
        json!({"type":"input_audio_buffer.committed","item_id":"mic"}),
        json!({"type":"response.created","response":{"id":"r"}}),
        json!({"type":"conversation.item.input_audio_transcription.completed","item_id":"mic","transcript":"hello"}),
    ] {
        s.receive(&event).unwrap();
    }
    let call = |id: &str, args: &str| {
        json!({"type":"response.function_call_arguments.done",
        "response_id":"r","name":"intent","call_id":id,"arguments":args})
    };
    let invalid = call("bad", r#"{"kind":"chat","kind":"request"}"#);
    assert!(matches!(s.receive(&invalid).unwrap().as_slice(), [Step::Send(_)]));
    let one = call("c1", r#"{"kind":"chat","evidence":"hello"}"#);
    assert!(matches!(
        s.receive(&one).unwrap().as_slice(),
        [Step::Emit(LiveEvent::Call(_))]
    ));
    assert!(s.receive(&one).unwrap().is_empty());
    let next = call("c2", r#"{"kind":"request","evidence":"hello"}"#);
    assert!(matches!(s.receive(&next).unwrap().as_slice(), [Step::Send(_)]));
}

#[test]
fn response_done_and_word_timer_are_single_use() {
    let mut s = ready();
    submit(&mut s);
    let id = s.pending.front().unwrap().id;
    assert!(s.words_timed_out(id).unwrap().is_empty());
    assert_eq!(s.pending.len(), 1);
    s.receive(&json!({"type":"response.created","response":{"id":"r"}}))
        .unwrap();
    s.receive(
        &json!({"type":"response.function_call_arguments.done","response_id":"r",
        "name":"intent","call_id":"call","arguments":"{}"}),
    )
    .unwrap();
    let done = json!({"type":"response.done","response":{"id":"r"}});
    assert!(matches!(
        s.receive(&done).unwrap().as_slice(),
        [Step::WaitForWords { .. }]
    ));
    assert!(s.receive(&done).unwrap().is_empty());
    assert!(!s.words_timed_out(id).unwrap().is_empty());
    assert!(s.words_timed_out(id).unwrap().is_empty());
    assert!(s.pending.is_empty());
}
