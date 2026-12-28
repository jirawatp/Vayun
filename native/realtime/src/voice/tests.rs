use super::*;
use crate::port::intent_tool;
use crate::rules::TaskView;

fn on() -> Consent {
    Consent {
        cloud_voice: true,
        screen: false,
    }
}

fn setup(task: Option<TaskView>) -> Setup {
    Setup {
        instructions: "BASE".into(),
        tools: vec![intent_tool()],
        language_prompt: None,
        task,
    }
}

fn ready_with(consent: Consent, task: Option<TaskView>) -> Session {
    let (mut session, _) = Session::open(consent, setup(task)).unwrap();
    assert_eq!(session.setup(&json!({"type": "session.updated"})), Ok(true));
    session
}

fn ready() -> Session {
    ready_with(on(), None)
}

fn sent(steps: &[Step]) -> Vec<Value> {
    steps
        .iter()
        .filter_map(|s| match s {
            Step::Send(wire) => Some(serde_json::from_str(wire.as_str()).unwrap()),
            _ => None,
        })
        .collect()
}

fn types(steps: &[Step]) -> Vec<String> {
    sent(steps)
        .iter()
        .map(|v| v["type"].as_str().unwrap().to_owned())
        .collect()
}

fn events(steps: &[Step]) -> Vec<LiveEvent> {
    steps
        .iter()
        .filter_map(|s| match s {
            Step::Emit(event) => Some(event.clone()),
            _ => None,
        })
        .collect()
}

fn pcm(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

fn say(session: &mut Session) -> Vec<Step> {
    let mut steps = session.speech_start().unwrap();
    steps.extend(session.audio(&pcm(&[1, 2, 3, 4])).unwrap());
    steps.extend(session.speech_end().unwrap());
    steps
}

fn receive(session: &mut Session, event: Value) -> Vec<Step> {
    session.receive(&event).unwrap()
}

fn committed(session: &mut Session, item: &str) -> Vec<Step> {
    receive(
        session,
        json!({"type": "input_audio_buffer.committed", "item_id": item}),
    )
}

fn created(session: &mut Session, response: &str) -> Vec<Step> {
    receive(
        session,
        json!({"type": "response.created", "response": {"id": response}}),
    )
}

fn done(session: &mut Session, response: &str, usage: Value) -> Vec<Step> {
    receive(
        session,
        json!({"type": "response.done", "response": {"id": response, "usage": usage}}),
    )
}

fn words(session: &mut Session, item: &str, transcript: &str, usage: Value) -> Vec<Step> {
    let event = json!({"type": "conversation.item.input_audio_transcription.completed", "item_id": item,
                       "transcript": transcript, "usage": usage});
    receive(session, event)
}

fn call(response: &str, call_id: &str, name: &str, args: Value) -> Value {
    json!({"type": "response.function_call_arguments.done", "response_id": response, "call_id": call_id,
           "name": name, "arguments": args.to_string()})
}

fn intent(response: &str, call_id: &str) -> Value {
    call(
        response,
        call_id,
        "intent",
        json!({"kind": "request", "evidence": "open notes"}),
    )
}

fn the_call(call_id: &str, name: &str, args: Value) -> LiveEvent {
    LiveEvent::Call(Call {
        call_id: call_id.into(),
        name: name.into(),
        args: args.as_object().cloned().unwrap(),
    })
}

fn usage(usd: f64, input: Option<u64>, output: Option<u64>, transcription: bool) -> LiveEvent {
    LiveEvent::Usage(Usage {
        usd,
        input_tokens: input,
        output_tokens: output,
        transcription,
    })
}

#[test]
fn consent_is_needed_and_setup_turns_off_server_turns() {
    assert_eq!(
        Session::open(Consent::default(), setup(None)).err(),
        Some(Fault::NoConsent)
    );
    let (mut session, wire) = Session::open(on(), setup(None)).unwrap();
    let update: Value = serde_json::from_str(wire.as_str()).unwrap();
    assert_eq!(update["type"], "session.update");
    let input = &update["session"]["audio"]["input"];
    assert!(
        input["turn_detection"].is_null(),
        "manual turns only: silence is never sent"
    );
    assert_eq!(input["format"], json!({"type": "audio/pcm", "rate": 24000}));
    assert_eq!(input["transcription"], json!({"model": TRANSCRIBE_MODEL}));
    assert_eq!(update["session"]["output_modalities"], json!(["audio"]));
    assert_eq!(update["session"]["instructions"], "BASE");
    assert_eq!(update["session"]["tools"][0]["type"], "function");
    assert_eq!(update["session"]["tools"][0]["name"], "intent");
    assert!(!wire.as_str().contains("Bearer") && !wire.as_str().contains(KEY_VARIABLE));
    assert_eq!(session.speech_start().err(), Some(Fault::NotReady));
    let harmless = json!({"type": "error", "error": {"code": "response_cancel_not_active"}});
    assert_eq!(session.setup(&harmless), Ok(false));
    assert_eq!(session.setup(&json!({"type": "session.created"})), Ok(false));
    assert_eq!(session.setup(&json!({"type": "session.updated"})), Ok(true));
    assert_eq!(
        session.setup(&json!({"type": "session.updated"})),
        Err(SetupFault::Failed),
        "once only"
    );

    let spoken = Setup {
        language_prompt: Some("The speaker speaks Thai.".into()),
        ..setup(None)
    };
    let (_, wire) = Session::open(on(), spoken).unwrap();
    let update: Value = serde_json::from_str(wire.as_str()).unwrap();
    assert_eq!(
        update["session"]["audio"]["input"]["transcription"]["prompt"],
        "The speaker speaks Thai."
    );
}

#[test]
fn refused_settings_are_told_apart_and_close_the_session() {
    let (mut session, _) = Session::open(on(), setup(None)).unwrap();
    let refused = json!({"type": "error", "error": {"type": "invalid_request_error", "message": "bad language"}});
    assert_eq!(session.setup(&refused), Err(SetupFault::Refused));
    assert_eq!(
        session.receive(&json!({"type": "session.updated"})).err(),
        Some(Fault::Closed)
    );
    let (mut session, _) = Session::open(on(), setup(None)).unwrap();
    assert_eq!(
        session.setup(&json!({"type": "error", "error": {"type": "server_error"}})),
        Err(SetupFault::Failed)
    );
}

#[test]
fn audio_goes_up_only_inside_a_sentence_at_24_khz() {
    let mut session = ready();
    assert!(
        session.audio(&pcm(&[1, 2])).unwrap().is_empty(),
        "no audio before speech starts"
    );
    assert_eq!(session.speech_end().err(), Some(Fault::NoSpeech));
    session.speech_start().unwrap();
    assert!(session.audio(&[]).unwrap().is_empty());
    assert!(session.audio(&[9]).unwrap().is_empty(), "a lone byte is no speech");
    assert_eq!(
        session.audio(&vec![0; MAX_AUDIO_BYTES + 1]).err(),
        Some(Fault::TooLarge)
    );
    let appended = sent(&session.audio(&pcm(&[0, 300, 600, 900])).unwrap());
    let audio = STANDARD.decode(appended[0]["audio"].as_str().unwrap()).unwrap();
    assert_eq!(audio.len(), 12, "four 16 kHz samples are six at 24 kHz");
    assert_eq!(
        types(&session.speech_end().unwrap()),
        ["input_audio_buffer.commit", "response.create"]
    );
    assert!(
        session.audio(&pcm(&[1, 2])).unwrap().is_empty(),
        "nothing after the sentence ended"
    );
    assert_eq!(session.speech_end().err(), Some(Fault::NoSpeech));
}

#[test]
fn a_call_waits_for_the_transcript_that_decides_it() {
    let mut session = ready();
    say(&mut session);
    assert_eq!(
        events(&committed(&mut session, "item1")),
        [LiveEvent::Progress(Progress::Committed)]
    );
    created(&mut session, "r1");
    assert!(
        receive(&mut session, intent("r1", "c1")).is_empty(),
        "held until the words come"
    );
    let steps = done(&mut session, "r1", json!({"input_tokens": 1000, "output_tokens": 0}));
    assert_eq!(
        steps,
        [Step::WaitForWords {
            turn: TurnId(1),
            after: WORDS_WAIT
        }]
    );
    let steps = words(
        &mut session,
        "item1",
        "open notes",
        json!({"type": "duration", "seconds": 60}),
    );
    let expected = [
        LiveEvent::Heard {
            text: "open notes".into(),
            one_hearing: false,
        },
        the_call("c1", "intent", json!({"kind": "request", "evidence": "open notes"})),
        usage(0.004 + 0.003, Some(1000), Some(0), false),
        LiveEvent::TurnDone,
    ];
    let got = events(&steps);
    assert_eq!(got[..2], expected[..2]);
    let LiveEvent::Usage(billed) = &got[2] else {
        panic!("{got:?}")
    };
    assert!((billed.usd - 0.007).abs() < 1e-12 && billed.input_tokens == Some(1000) && !billed.transcription);
    assert_eq!(got[3..], expected[3..]);
    assert!(
        session.words_timed_out(TurnId(1)).unwrap().is_empty(),
        "a late timer changes nothing"
    );
}

#[test]
fn without_words_in_time_the_call_goes_on_unheard_and_late_words_only_bill() {
    let mut session = ready();
    say(&mut session);
    committed(&mut session, "item1");
    created(&mut session, "r1");
    receive(&mut session, intent("r1", "c1"));
    done(&mut session, "r1", json!({}));
    let steps = session.words_timed_out(TurnId(1)).unwrap();
    let call = the_call("c1", "intent", json!({"kind": "request", "evidence": "open notes"}));
    assert_eq!(
        events(&steps),
        [call, LiveEvent::TurnDone],
        "no Heard: the caller refuses it as unheard"
    );
    let late = words(
        &mut session,
        "item1",
        "open notes",
        json!({"type": "duration", "seconds": 60}),
    );
    assert_eq!(events(&late).len(), 1);
    assert!(matches!(
        &events(&late)[0],
        LiveEvent::Usage(Usage {
            transcription: true,
            ..
        })
    ));
    assert!(session.words_timed_out(TurnId(1)).unwrap().is_empty());
}

#[test]
fn one_call_a_sentence_and_no_second_result_for_a_repeated_call() {
    let mut session = ready();
    say(&mut session);
    committed(&mut session, "item1");
    created(&mut session, "r1");
    assert!(receive(&mut session, intent("r1", "c1")).is_empty());
    assert!(receive(&mut session, intent("r1", "c1")).is_empty(), "a retransmission");
    let second = sent(&receive(&mut session, intent("r1", "c2")));
    assert_eq!(
        second,
        [json!({"type": "conversation.item.create", "item": {
        "type": "function_call_output", "call_id": "c2", "output": "ignored: one call per sentence"}})]
    );
    let mut unreadable = intent("r1", "c3");
    unreadable["arguments"] = json!("[1, 2]");
    assert_eq!(
        sent(&receive(&mut session, unreadable))[0]["item"]["output"],
        "ignored: unreadable arguments"
    );
    let mut huge = intent("r1", "c4");
    huge["arguments"] = json!(format!("{{\"evidence\": \"{}\"}}", "a".repeat(MAX_ARGUMENTS)));
    assert_eq!(
        sent(&receive(&mut session, huge))[0]["item"]["output"],
        "ignored: unreadable arguments"
    );
    let free = receive(&mut session, call("r1", "c5", "lookup", json!({})));
    assert!(sent(&free)[0]["item"]["output"] == "ignored: one call per sentence");
}

#[test]
fn a_call_that_needs_no_words_goes_on_at_once() {
    let mut session = ready();
    say(&mut session);
    created(&mut session, "r1");
    let steps = receive(&mut session, call("r1", "c1", "lookup", json!({"q": 1})));
    assert_eq!(events(&steps), [the_call("c1", "lookup", json!({"q": 1}))]);
}

#[test]
fn unknown_and_stale_events_change_nothing() {
    let mut session = ready();
    assert!(receive(&mut session, json!({"type": "rate_limits.updated"})).is_empty());
    assert!(receive(&mut session, json!({"no": "type"})).is_empty());
    assert!(created(&mut session, "r0").is_empty(), "no sentence is waiting");
    say(&mut session);
    created(&mut session, "r1");
    let old = json!({"type": "response.output_text.delta", "response_id": "r0", "delta": "old"});
    assert!(receive(&mut session, old).is_empty());
    assert!(done(&mut session, "r0", json!({"input_tokens": 9})).is_empty());
    assert!(receive(&mut session, json!({"type": "response.done", "response": {}})).is_empty());
    let said = json!({"type": "response.output_text.delta", "response_id": "r1", "delta": "ok"});
    assert_eq!(events(&receive(&mut session, said)), [LiveEvent::Said("ok".into())]);
    let unknown = words(&mut session, "nobody", "hello", json!({}));
    assert!(unknown.is_empty(), "words of no sentence decide nothing");
}

#[test]
fn provider_errors_close_the_session_without_their_text() {
    let mut session = ready();
    say(&mut session);
    let harmless = json!({"type": "error", "error": {"code": "response_cancel_not_active", "message": "x"}});
    assert!(receive(&mut session, harmless).is_empty());
    let error = json!({"type": "error", "error": {"code": "server_error", "message": "secret provider message"}});
    let fault = session.receive(&error).unwrap_err();
    assert_eq!((fault, fault.reason()), (Fault::Provider, CloseReason::Provider));
    assert!(!format!("{fault:?}").contains("secret"));
    assert_eq!(session.speech_start().err(), Some(Fault::Closed));
    assert_eq!(
        session.receive(&json!({"type": "response.done"})).err(),
        Some(Fault::Closed)
    );
}

#[test]
fn only_an_owed_reply_is_played_and_speech_onset_stops_it() {
    let mut session = ready();
    say(&mut session);
    committed(&mut session, "item1");
    created(&mut session, "r1");
    let beside_a_call = json!({"type": "response.output_audio.delta", "response_id": "r1", "delta": "AQI="});
    assert!(
        receive(&mut session, beside_a_call).is_empty(),
        "speech next to calls is never played"
    );
    assert_eq!(events(&done(&mut session, "r1", json!({}))), [LiveEvent::TurnDone]);

    let steps = session.respond("c1", "Which one?").unwrap();
    assert_eq!(types(&steps), ["conversation.item.create", "response.create"]);
    created(&mut session, "r2");
    let audio = json!({"type": "response.output_audio.delta", "response_id": "r2", "delta": "AQI="});
    assert_eq!(
        events(&receive(&mut session, audio.clone())),
        [LiveEvent::Audio(vec![1, 2])]
    );
    assert_eq!(types(&session.interrupt_playback().unwrap()), ["response.cancel"]);
    assert!(session.interrupt_playback().unwrap().is_empty(), "cancelled once");
    assert!(receive(&mut session, audio).is_empty(), "late audio is dropped at once");
    let restart = session.speech_start().unwrap();
    assert!(!types(&restart).contains(&"response.cancel".to_owned()));
    assert_eq!(events(&done(&mut session, "r2", json!({}))), [LiveEvent::TurnDone]);
}

#[test]
fn speech_over_a_running_reply_cancels_it_and_unreadable_audio_closes() {
    let mut session = ready();
    say(&mut session);
    created(&mut session, "r1");
    assert_eq!(types(&session.speech_start().unwrap()), ["response.cancel"]);
    session.speech_end().unwrap_err();

    let mut session = ready();
    session.respond("c1", "Which one?").unwrap();
    created(&mut session, "r1");
    let bad = json!({"type": "response.output_audio.delta", "response_id": "r1", "delta": "not base64!"});
    assert_eq!(session.receive(&bad).err(), Some(Fault::Malformed));
    assert_eq!(Fault::Malformed.reason(), CloseReason::Malformed);
}

#[test]
fn the_reply_asked_for_after_a_call_follows_its_turn() {
    let mut session = ready();
    say(&mut session);
    committed(&mut session, "item1");
    created(&mut session, "r1");
    receive(&mut session, call("r1", "c1", "lookup", json!({})));
    assert_eq!(
        types(&session.respond("c1", "Which one?").unwrap()),
        ["conversation.item.create"]
    );
    let steps = done(&mut session, "r1", json!({}));
    assert_eq!(events(&steps), [LiveEvent::TurnDone]);
    assert_eq!(types(&steps), ["response.create"]);
}

#[test]
fn no_speech_is_said_before_the_turn_ends() {
    let mut session = ready();
    say(&mut session);
    committed(&mut session, "item1");
    created(&mut session, "r1");
    assert_eq!(
        events(&words(&mut session, "item1", "  ", json!({}))),
        [LiveEvent::Progress(Progress::NoSpeech)]
    );
    assert_eq!(events(&done(&mut session, "r1", json!({}))), [LiveEvent::TurnDone]);
    let failed = json!({"type": "conversation.item.input_audio_transcription.failed", "item_id": "x"});
    assert!(receive(&mut session, failed).is_empty());
}

#[test]
fn a_later_sentence_waits_for_the_one_before_it() {
    let mut session = ready();
    say(&mut session);
    committed(&mut session, "item1");
    created(&mut session, "r1");
    say(&mut session);
    committed(&mut session, "item2");
    created(&mut session, "r2");
    assert!(receive(&mut session, call("r2", "c2", "lookup", json!({}))).is_empty());
    assert!(words(&mut session, "item2", "the blue one", json!({})).is_empty());
    assert!(done(&mut session, "r2", json!({})).is_empty());
    let steps = done(&mut session, "r1", json!({}));
    let expected = [
        LiveEvent::TurnDone,
        LiveEvent::Heard {
            text: "the blue one".into(),
            one_hearing: false,
        },
        the_call("c2", "lookup", json!({})),
        LiveEvent::TurnDone,
    ];
    assert_eq!(events(&steps), expected);
}

#[test]
fn the_task_state_and_status_are_told_before_a_sentence_once() {
    let running = TaskView {
        running: true,
        ..TaskView::default()
    };
    let mut session = ready_with(on(), Some(running.clone()));
    assert!(
        session.speech_start().unwrap().is_empty(),
        "configured for this state already"
    );
    let paused = TaskView {
        paused: true,
        progress: Some("Step 2 of 3".into()),
        ..running
    };
    session.set_task(Some(paused.clone()));
    let steps = sent(&session.speech_start().unwrap());
    assert_eq!(steps[0]["type"], "session.update");
    let told = steps[0]["session"]["instructions"].as_str().unwrap();
    assert!(
        told.starts_with("BASE") && told.contains("Current task state: paused"),
        "{told}"
    );
    assert_eq!(
        steps[1]["item"]["content"][0]["text"],
        format!("{PROGRESS_NOTE}Step 2 of 3")
    );
    assert!(session.speech_start().unwrap().is_empty(), "told once");
    session.set_task(Some(TaskView {
        question: Some("Allow paste?".into()),
        ..paused
    }));
    let steps = sent(&session.speech_start().unwrap());
    assert!(steps[0]["session"]["instructions"]
        .as_str()
        .unwrap()
        .contains("kind answer with answer allow"));
    assert_eq!(
        steps[1]["item"]["content"][0]["text"],
        format!("{QUESTION_NOTE}Allow paste?")
    );
    assert_eq!(steps.len(), 2, "no progress line while a question is asked");
    let alive = sent(&session.keep_alive().unwrap());
    assert_eq!(alive[0]["type"], "session.update");
}

#[test]
fn one_picture_a_sentence_and_only_with_screen_consent() {
    let jpeg: [u8; 6] = [0xFF, 0xD8, 0xFF, 0xE0, 1, 2];
    let mut session = ready();
    session.speech_start().unwrap();
    session.audio(&pcm(&[1, 2])).unwrap();
    assert!(session.frame(&jpeg).unwrap().is_empty(), "the screen was not shared");

    let mut session = ready_with(
        Consent {
            cloud_voice: true,
            screen: true,
        },
        None,
    );
    session.speech_start().unwrap();
    assert!(session.frame(&jpeg).unwrap().is_empty(), "only alongside speech");
    session.audio(&pcm(&[1, 2])).unwrap();
    assert!(session.frame(b"not a jpeg").unwrap().is_empty());
    let mut big = vec![0; MAX_FRAME_BYTES + 1];
    big[..3].copy_from_slice(&[0xFF, 0xD8, 0xFF]);
    assert!(session.frame(&big).unwrap().is_empty());
    let picture = sent(&session.frame(&jpeg).unwrap());
    let url = picture[0]["item"]["content"][0]["image_url"].as_str().unwrap();
    assert_eq!(url, format!("data:image/jpeg;base64,{}", STANDARD.encode(jpeg)));
    assert!(session.frame(&jpeg).unwrap().is_empty(), "one picture a sentence");
}

#[test]
fn context_is_marked_as_no_instruction_and_empty_context_sends_nothing() {
    let mut session = ready();
    assert!(session.context("").unwrap().is_empty());
    let steps = sent(&session.context("Earlier: opened Notes").unwrap());
    let text = steps[0]["item"]["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with(CONTEXT_HEAD) && text.ends_with("\nEarlier: opened Notes"));
    assert_eq!(
        sent(&session.note("Task started").unwrap())[0]["item"]["content"][0]["text"],
        "Task started"
    );
}

#[test]
fn closing_bills_replies_that_waited_for_words() {
    let mut session = ready();
    say(&mut session);
    committed(&mut session, "item1");
    created(&mut session, "r1");
    receive(&mut session, intent("r1", "c1"));
    done(&mut session, "r1", json!({"input_tokens": 1000}));
    let closed = events(&session.close());
    assert_eq!(closed.len(), 1);
    assert!(matches!(
        &closed[0],
        LiveEvent::Usage(Usage {
            input_tokens: Some(1000),
            ..
        })
    ));
    assert_eq!(session.speech_start().err(), Some(Fault::Closed));
    assert!(session.close().is_empty());
}

#[test]
fn transcription_alone_is_billed_as_an_unreported_reply() {
    let mut session = ready();
    say(&mut session);
    committed(&mut session, "item1");
    created(&mut session, "r1");
    words(&mut session, "item1", "hi", json!({"type": "duration", "seconds": 60}));
    let got = events(&done(&mut session, "r1", json!({})));
    let LiveEvent::Usage(billed) = &got[0] else {
        panic!("{got:?}")
    };
    assert!((billed.usd - (0.003 + UNREPORTED_REPLY_USD)).abs() < 1e-12);
    assert_eq!(got[1], LiveEvent::TurnDone);
}

#[test]
fn too_many_sentences_without_a_reply_fail_closed() {
    let mut session = ready();
    for _ in 0..MAX_PENDING {
        say(&mut session);
    }
    session.speech_start().unwrap();
    session.audio(&pcm(&[1, 2])).unwrap();
    assert_eq!(session.speech_end().err(), Some(Fault::Backlog));
    assert_eq!(session.speech_start().err(), Some(Fault::Closed));
}
