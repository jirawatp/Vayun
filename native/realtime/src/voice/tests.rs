use super::*;
use crate::port::intent_tool;
use crate::rules::TaskView;

mod openrouter;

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

/// With what the task shows, too.
fn shared() -> Consent {
    Consent {
        screen: true,
        ..on()
    }
}

fn running() -> TaskView {
    TaskView {
        running: true,
        ..TaskView::default()
    }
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
    assert_eq!(
        session.setup(&json!({"type": "session.created"})),
        Ok(false)
    );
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
    assert!(
        session.audio(&[9]).unwrap().is_empty(),
        "a lone byte is no speech"
    );
    assert_eq!(
        session.audio(&vec![0; MAX_AUDIO_BYTES + 1]).err(),
        Some(Fault::TooLarge)
    );
    let appended = sent(&session.audio(&pcm(&[0, 300, 600, 900])).unwrap());
    let audio = STANDARD
        .decode(appended[0]["audio"].as_str().unwrap())
        .unwrap();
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
    let steps = done(
        &mut session,
        "r1",
        json!({"input_tokens": 1000, "output_tokens": 0}),
    );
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
        the_call(
            "c1",
            "intent",
            json!({"kind": "request", "evidence": "open notes"}),
        ),
        usage(0.004 + 0.003, Some(1000), Some(0), false),
        LiveEvent::TurnDone,
    ];
    let got = events(&steps);
    assert_eq!(got[..2], expected[..2]);
    let LiveEvent::Usage(billed) = &got[2] else {
        panic!("{got:?}")
    };
    assert!(
        (billed.usd - 0.007).abs() < 1e-12
            && billed.input_tokens == Some(1000)
            && !billed.transcription
    );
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
    let call = the_call(
        "c1",
        "intent",
        json!({"kind": "request", "evidence": "open notes"}),
    );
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
    assert!(
        receive(&mut session, intent("r1", "c1")).is_empty(),
        "a retransmission"
    );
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
    huge["arguments"] = json!(format!(
        "{{\"evidence\": \"{}\"}}",
        "a".repeat(MAX_ARGUMENTS)
    ));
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
    assert!(
        created(&mut session, "r0").is_empty(),
        "no sentence is waiting"
    );
    say(&mut session);
    created(&mut session, "r1");
    let old = json!({"type": "response.output_text.delta", "response_id": "r0", "delta": "old"});
    assert!(receive(&mut session, old).is_empty());
    assert!(done(&mut session, "r0", json!({"input_tokens": 9})).is_empty());
    assert!(receive(
        &mut session,
        json!({"type": "response.done", "response": {}})
    )
    .is_empty());
    let said = json!({"type": "response.output_text.delta", "response_id": "r1", "delta": "ok"});
    assert_eq!(
        events(&receive(&mut session, said)),
        [LiveEvent::Said("ok".into())]
    );
    let unknown = words(&mut session, "nobody", "hello", json!({}));
    assert!(unknown.is_empty(), "words of no sentence decide nothing");
}

#[test]
fn provider_errors_close_the_session_without_their_text() {
    let mut session = ready();
    say(&mut session);
    let harmless =
        json!({"type": "error", "error": {"code": "response_cancel_not_active", "message": "x"}});
    assert!(receive(&mut session, harmless).is_empty());
    let error = json!({"type": "error", "error": {"code": "server_error", "message": "secret provider message"}});
    let fault = session.receive(&error).unwrap_err();
    assert_eq!(
        (fault, fault.reason()),
        (Fault::Provider, CloseReason::Provider)
    );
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
    let beside_a_call =
        json!({"type": "response.output_audio.delta", "response_id": "r1", "delta": "AQI="});
    assert!(
        receive(&mut session, beside_a_call).is_empty(),
        "speech next to calls is never played"
    );
    assert_eq!(
        events(&done(&mut session, "r1", json!({}))),
        [LiveEvent::TurnDone]
    );

    let steps = session.respond("c1", "Which one?").unwrap();
    assert_eq!(
        types(&steps),
        ["conversation.item.create", "response.create"]
    );
    created(&mut session, "r2");
    let audio =
        json!({"type": "response.output_audio.delta", "response_id": "r2", "delta": "AQI="});
    assert_eq!(
        events(&receive(&mut session, audio.clone())),
        [LiveEvent::Audio(vec![1, 2])]
    );
    assert_eq!(
        types(&session.interrupt_playback().unwrap()),
        ["response.cancel"]
    );
    assert!(
        session.interrupt_playback().unwrap().is_empty(),
        "cancelled once"
    );
    assert!(
        receive(&mut session, audio).is_empty(),
        "late audio is dropped at once"
    );
    let restart = session.speech_start().unwrap();
    assert!(!types(&restart).contains(&"response.cancel".to_owned()));
    assert_eq!(
        events(&done(&mut session, "r2", json!({}))),
        [LiveEvent::TurnDone]
    );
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
    let bad =
        json!({"type": "response.output_audio.delta", "response_id": "r1", "delta": "not base64!"});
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
    assert_eq!(
        events(&done(&mut session, "r1", json!({}))),
        [LiveEvent::TurnDone]
    );
    let failed =
        json!({"type": "conversation.item.input_audio_transcription.failed", "item_id": "x"});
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
    let running = running();
    let mut session = ready_with(shared(), Some(running.clone()));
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
    for (consent, task) in [(on(), Some(running())), (shared(), None)] {
        let mut session = ready_with(consent, task);
        session.speech_start().unwrap();
        session.audio(&pcm(&[1, 2])).unwrap();
        assert!(
            session.frame(&jpeg).unwrap().is_empty(),
            "the screen was not shared, or there is no task to show"
        );
    }

    let mut session = ready_with(shared(), Some(running()));
    session.speech_start().unwrap();
    assert!(
        session.frame(&jpeg).unwrap().is_empty(),
        "only alongside speech"
    );
    session.audio(&pcm(&[1, 2])).unwrap();
    assert!(session.frame(b"not a jpeg").unwrap().is_empty());
    let mut big = vec![0; MAX_FRAME_BYTES + 1];
    big[..3].copy_from_slice(&[0xFF, 0xD8, 0xFF]);
    assert!(session.frame(&big).unwrap().is_empty());
    let picture = sent(&session.frame(&jpeg).unwrap());
    let url = picture[0]["item"]["content"][0]["image_url"]
        .as_str()
        .unwrap();
    assert_eq!(
        url,
        format!("data:image/jpeg;base64,{}", STANDARD.encode(jpeg))
    );
    assert!(
        session.frame(&jpeg).unwrap().is_empty(),
        "one picture a sentence"
    );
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
    words(
        &mut session,
        "item1",
        "hi",
        json!({"type": "duration", "seconds": 60}),
    );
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

#[test]
fn tool_results_are_silent() {
    let mut session = ready();
    let steps = session.tool_result("c1", "done").unwrap();
    assert_eq!(types(&steps), ["conversation.item.create"]);
}

fn failed(session: &mut Session, item: &str) -> Vec<Step> {
    let kind = "conversation.item.input_audio_transcription.failed";
    receive(session, json!({"type": kind, "item_id": item}))
}

#[test]
fn a_failed_transcription_ends_the_wait_at_once_and_is_no_word_of_no_speech() {
    let mut session = ready();
    say(&mut session);
    committed(&mut session, "item1");
    created(&mut session, "r1");
    receive(&mut session, intent("r1", "c1"));
    assert_eq!(done(&mut session, "r1", json!({})).len(), 1, "the wait");
    let got = events(&failed(&mut session, "item1"));
    let args = json!({"kind": "request", "evidence": "open notes"});
    assert_eq!(
        got,
        [the_call("c1", "intent", args), LiveEvent::TurnDone],
        "with no words: the caller refuses it"
    );
}

#[test]
fn a_call_on_an_empty_transcript_goes_after_the_word_of_no_speech() {
    let mut session = ready();
    say(&mut session);
    committed(&mut session, "item1");
    created(&mut session, "r1");
    receive(&mut session, intent("r1", "c1"));
    let got = events(&words(&mut session, "item1", "", json!({})));
    assert_eq!(got.len(), 2);
    assert_eq!(got[0], LiveEvent::Progress(Progress::NoSpeech));
    assert!(matches!(got[1], LiveEvent::Call(_)));
}

#[test]
fn a_sentence_spoken_over_drops_its_audio_and_its_request_waits_for_its_words() {
    let mut session = ready();
    say(&mut session);
    committed(&mut session, "item1");
    created(&mut session, "r1");
    session.speech_start().unwrap();
    for kind in [
        "response.output_audio.delta",
        "response.output_audio_transcript.delta",
    ] {
        assert!(receive(&mut session, delta(kind, "r1", "AQI=")).is_empty());
    }
    assert!(receive(&mut session, intent("r1", "c1")).is_empty());
    let got = events(&words(&mut session, "item1", "open notes", json!({})));
    assert!(matches!(
        got[..],
        [LiveEvent::Heard { .. }, LiveEvent::Call(_)]
    ));
}

// --- Qwen ------------------------------------------------------------------------------------------------------------

fn qwen_in(region: Region, task: Option<TaskView>) -> Session {
    qwen_with(region, on(), task)
}

fn qwen_with(region: Region, consent: Consent, task: Option<TaskView>) -> Session {
    let (mut session, _) = Session::open_qwen(region, consent, setup(task)).unwrap();
    assert_eq!(
        session.setup(&json!({"type": "session.created"})),
        Ok(false)
    );
    assert_eq!(session.setup(&json!({"type": "session.updated"})), Ok(true));
    session
}

fn qwen() -> Session {
    qwen_in(Region::CnBeijing, None)
}

fn delta(kind: &str, response: &str, delta: &str) -> Value {
    json!({"type": kind, "response_id": response, "delta": delta})
}

#[test]
fn qwen_is_set_up_for_manual_turns_of_16_khz_speech_with_no_language_hint() {
    let spoken = Setup {
        language_prompt: Some("The speaker speaks Thai.".into()),
        ..setup(None)
    };
    let (mut session, wire) = Session::open_qwen(Region::CnBeijing, on(), spoken).unwrap();
    let tool = intent_tool();
    let expected = json!({"type": "session.update", "session": {
        "instructions": "BASE",
        "turn_detection": null,
        "tools": [{"type": "function", "function": {
            "name": tool.name, "description": tool.description, "parameters": tool.parameters}}],
        "modalities": ["text", "audio"],
        "input_audio_transcription": {"model": "qwen3-asr-flash-realtime"},
        "audio": {
            "input": {"format": {"type": "pcm", "sample_rate": 16000, "channels": 1, "sample_format": "s16le",
                                 "packing": "interleaved", "channel_layout": "mono"}},
            "output": {"voice": "Tina", "format": {"type": "pcm", "sample_rate": 24000}},
        },
    }});
    assert_eq!(
        serde_json::from_str::<Value>(wire.as_str()).unwrap(),
        expected
    );
    assert_eq!(session.speech_start().err(), Some(Fault::NotReady));

    let refused =
        json!({"type": "error", "error": {"type": "invalid_request_error", "message": "private"}});
    assert_eq!(session.setup(&refused), Err(SetupFault::Refused));
    assert_eq!(session.speech_start().err(), Some(Fault::Closed));
}

#[test]
fn qwen_with_no_task_refuses_a_shared_screen_and_never_sends_a_picture() {
    let consent = |cloud_voice, screen| Consent {
        cloud_voice,
        screen,
    };
    let open = |consent| Session::open_qwen(Region::CnBeijing, consent, setup(None)).err();
    assert_eq!(open(consent(true, true)), Some(Fault::AudioOnly));
    assert_eq!(open(consent(false, true)), Some(Fault::NoConsent));
    assert_eq!(open(consent(false, false)), Some(Fault::NoConsent));

    let mut session = qwen();
    session.speech_start().unwrap();
    session.audio(&pcm(&[1, 2])).unwrap();
    assert!(!session.accepts_frame());
    assert!(session.frame(&[0xFF, 0xD8, 0xFF, 0xE0]).unwrap().is_empty());
}

#[test]
fn qwen_is_sent_the_devices_own_samples_only_inside_a_sentence() {
    let mut session = qwen();
    let samples = pcm(&[0, 300, -600, 900]);
    assert!(
        session.audio(&samples).unwrap().is_empty(),
        "no audio before speech starts"
    );
    session.speech_start().unwrap();
    assert!(
        session.audio(&[9]).unwrap().is_empty(),
        "a lone byte is no speech"
    );
    assert_eq!(session.speech_end().err(), Some(Fault::NoSpeech));

    session.speech_start().unwrap();
    assert_eq!(
        session.audio(&vec![0; MAX_AUDIO_BYTES + 1]).err(),
        Some(Fault::TooLarge)
    );
    let mut odd = samples.clone();
    odd.push(7);
    assert_eq!(
        sent(&session.audio(&odd).unwrap()),
        [json!({"type": "input_audio_buffer.append", "audio": STANDARD.encode(&samples)})],
        "not resampled, and whole samples only"
    );
    assert_eq!(
        types(&session.speech_end().unwrap()),
        ["input_audio_buffer.commit", "response.create"]
    );
    assert!(
        session.audio(&samples).unwrap().is_empty(),
        "nothing after the sentence"
    );
}

#[test]
fn a_qwen_call_follows_its_words_and_only_the_answer_to_its_result_is_played() {
    let mut session = qwen();
    say(&mut session);
    assert_eq!(
        events(&committed(&mut session, "item1")),
        [LiveEvent::Progress(Progress::Committed)]
    );
    created(&mut session, "r1");
    assert!(
        receive(&mut session, delta("response.audio.delta", "r1", "AQI=")).is_empty(),
        "speech next to calls is never played"
    );
    assert!(
        receive(&mut session, intent("r1", "c1")).is_empty(),
        "held until the words come"
    );
    let openai_priced = json!({"type": "duration", "seconds": 60});
    assert_eq!(
        events(&words(&mut session, "item1", "open notes", openai_priced)),
        [
            LiveEvent::Heard {
                text: "open notes".into(),
                one_hearing: false,
            },
            the_call(
                "c1",
                "intent",
                json!({"kind": "request", "evidence": "open notes"})
            ),
        ]
    );
    assert_eq!(
        types(&session.respond("c1", "Not done. Say so.").unwrap()),
        ["conversation.item.create"],
        "the reply with the call has not ended"
    );
    let counts = json!({"input_tokens": 1000, "output_tokens": 100});
    let price = qwen_price(&counts, Region::CnBeijing).unwrap();
    let steps = done(&mut session, "r1", counts);
    assert_eq!(
        events(&steps),
        [
            usage(price, Some(1000), Some(100), false),
            LiveEvent::TurnDone
        ],
        "OpenAI's transcription prices are not Qwen's"
    );
    assert_eq!(types(&steps), ["response.create"]);

    created(&mut session, "r2");
    for kind in ["response.audio_transcript.delta", "response.text.delta"] {
        assert_eq!(
            events(&receive(&mut session, delta(kind, "r2", "ok"))),
            [LiveEvent::Said("ok".into())]
        );
    }
    assert_eq!(
        events(&receive(
            &mut session,
            delta("response.audio.delta", "r2", "AQI=")
        )),
        [LiveEvent::Audio(vec![1, 2])]
    );
    let bad = delta("response.audio.delta", "r2", "not base64!");
    assert_eq!(session.receive(&bad).err(), Some(Fault::Malformed));
}

#[test]
fn each_provider_is_read_by_its_own_event_names_only() {
    let qwens = [
        "response.audio.delta",
        "response.audio_transcript.delta",
        "response.text.delta",
    ];
    let openais = [
        "response.output_audio.delta",
        "response.output_audio_transcript.delta",
        "response.output_text.delta",
    ];
    for (mut session, others) in [(qwen(), openais), (ready(), qwens)] {
        session.respond("c1", "Say hello.").unwrap();
        created(&mut session, "r1");
        for kind in others {
            assert!(
                receive(&mut session, delta(kind, "r1", "AQI=")).is_empty(),
                "{kind}"
            );
        }
    }
}

#[test]
fn qwen_is_billed_at_its_regions_prices() {
    let counts = json!({"input_tokens": 100, "input_tokens_details": {"audio_tokens": 40},
                        "output_tokens": 10, "output_tokens_details": {"audio_tokens": 4}});
    for (region, micros) in [
        (
            Region::CnBeijing,
            60.0 * 0.212 + 40.0 * 0.848 + 6.0 * 0.636 + 4.0 * 1.696,
        ),
        (
            Region::ApSoutheast1,
            60.0 * 0.23 + 40.0 * 0.93 + 6.0 * 0.7 + 4.0 * 1.87,
        ),
    ] {
        let mut session = qwen_in(region, None);
        say(&mut session);
        created(&mut session, "r1");
        let got = events(&done(&mut session, "r1", counts.clone()));
        let LiveEvent::Usage(billed) = &got[0] else {
            panic!("{got:?}")
        };
        assert!(
            (billed.usd - micros / 1e6).abs() < 1e-12,
            "{region:?}: {}",
            billed.usd
        );
        assert_eq!(
            (billed.input_tokens, billed.output_tokens),
            (Some(100), Some(10))
        );
        assert_eq!(got[1..], [LiveEvent::TurnDone]);
    }
}

#[test]
fn a_qwen_reply_that_does_not_say_what_it_cost_is_never_free() {
    for missing in [
        Value::Null,
        json!({}),
        json!({"input_tokens": 1000}),
        json!({"output_tokens": 1000}),
        json!("many"),
    ] {
        let mut session = qwen();
        say(&mut session);
        created(&mut session, "r1");
        let got = events(&done(&mut session, "r1", missing.clone()));
        let expected = [
            usage(UNREPORTED_REPLY_USD, None, None, false),
            LiveEvent::TurnDone,
        ];
        assert_eq!(got, expected, "{missing}");
    }
    for unclear in [
        json!({"input_tokens": 10, "output_tokens": 5, "output_tokens_details": {"audio_tokens": 6}}),
        json!({"input_tokens": -1, "output_tokens": 5}),
        json!({"input_tokens": 1.5, "output_tokens": 5}),
        json!({"input_tokens": "10", "output_tokens": 5}),
        json!({"input_tokens": 10, "output_tokens": null}),
    ] {
        let mut session = qwen();
        say(&mut session);
        created(&mut session, "r1");
        let end = json!({"type": "response.done", "response": {"id": "r1", "usage": unclear}});
        assert_eq!(
            session.receive(&end).err(),
            Some(Fault::Malformed),
            "{unclear}"
        );
        assert_eq!(
            events(&session.close()),
            [usage(UNREPORTED_REPLY_USD, None, None, false)],
            "closed, and still charged"
        );
        assert!(session.close().is_empty(), "once");
        assert_eq!(session.speech_start().err(), Some(Fault::Closed));
    }
}

#[test]
fn speech_cuts_a_qwen_reply_at_once_and_it_is_still_billed() {
    let mut session = qwen();
    session.respond("c1", "Say hello.").unwrap();
    created(&mut session, "r1");
    let audio = delta("response.audio.delta", "r1", "AQI=");
    receive(&mut session, audio.clone());
    assert_eq!(
        types(&session.interrupt_playback().unwrap()),
        ["response.cancel"]
    );
    assert!(
        receive(&mut session, audio).is_empty(),
        "late audio is dropped"
    );
    assert!(session.speech_start().unwrap().is_empty(), "cancelled once");
    assert_eq!(
        events(&done(&mut session, "r1", Value::Null)),
        [
            usage(UNREPORTED_REPLY_USD, None, None, false),
            LiveEvent::TurnDone
        ]
    );

    let mut session = qwen();
    say(&mut session);
    committed(&mut session, "item1");
    created(&mut session, "r1");
    assert!(receive(&mut session, intent("r1", "c1")).is_empty());
    session.respond("c0", "An older answer.").unwrap();
    assert_eq!(types(&session.speech_start().unwrap()), ["response.cancel"]);
    let counts = json!({"input_tokens": 10, "output_tokens": 1});
    let price = qwen_price(&counts, Region::CnBeijing).unwrap();
    assert_eq!(
        done(&mut session, "r1", counts),
        [Step::WaitForWords {
            turn: TurnId(1),
            after: WORDS_WAIT
        }]
    );
    let steps = session.words_timed_out(TurnId(1)).unwrap();
    assert_eq!(
        events(&steps),
        [
            the_call(
                "c1",
                "intent",
                json!({"kind": "request", "evidence": "open notes"})
            ),
            usage(price, Some(10), Some(1), false),
            LiveEvent::TurnDone,
        ],
        "with no words, for the caller to refuse"
    );
    assert!(sent(&steps).is_empty(), "nothing is said over the person");
}

#[test]
fn qwen_closes_on_an_error_or_a_reply_nobody_asked_for() {
    let error =
        json!({"type": "error", "error": {"code": "private_code", "message": "private words"}});
    let nothing_to_cancel =
        json!({"type": "error", "error": {"code": "response_cancel_not_active"}});
    let mut session = qwen();
    assert!(receive(&mut session, nothing_to_cancel).is_empty());
    let fault = session.receive(&error).unwrap_err();
    assert_eq!(fault, Fault::Provider);
    assert!(!format!("{fault:?}").contains("private"));
    assert_eq!(session.speech_start().err(), Some(Fault::Closed));

    let unasked =
        |response: &str| json!({"type": "response.created", "response": {"id": response}});
    assert_eq!(qwen().receive(&unasked("r1")).err(), Some(Fault::Malformed));
    let mut session = qwen();
    say(&mut session);
    created(&mut session, "r1");
    assert!(
        created(&mut session, "r1").is_empty(),
        "a repeated event changes nothing"
    );
    assert_eq!(
        session.receive(&unasked("r2")).err(),
        Some(Fault::Malformed)
    );
}

#[test]
fn qwen_is_told_the_task_as_status_and_nothing_of_the_history() {
    let running = TaskView {
        running: true,
        progress: Some("Step 2 of 3".into()),
        ..TaskView::default()
    };
    let mut session = qwen_with(Region::CnBeijing, shared(), Some(running.clone()));
    let status = sent(&session.speech_start().unwrap());
    assert_eq!(status.len(), 1, "configured for this state already");
    assert_eq!(
        status[0]["item"]["content"][0]["text"],
        format!("{PROGRESS_NOTE}Step 2 of 3")
    );
    session.set_task(Some(TaskView {
        paused: true,
        ..running
    }));
    let changed = sent(&session.speech_start().unwrap());
    let alive = sent(&session.keep_alive().unwrap());
    assert_eq!((changed.len(), alive.len()), (1, 1));
    assert_eq!(changed, alive);
    assert_eq!(alive[0]["type"], "session.update");
    let update = alive[0]["session"].as_object().unwrap();
    assert_eq!(update.len(), 3, "instructions, manual turns and tools");
    assert_eq!(update.get("turn_detection"), Some(&Value::Null));
    assert_eq!(update["tools"][0]["function"]["name"], "intent");
    let told = update["instructions"].as_str().unwrap();
    assert!(
        told.starts_with("BASE") && told.contains("Current task state: paused"),
        "{told}"
    );
    assert!(session.context("Earlier: opened Notes").unwrap().is_empty());
    assert!(session.note("Task started").unwrap().is_empty());
}

#[test]
fn continuation_after_done_and_no_cached_frame() {
    let jpeg = [0xFF, 0xD8, 0xFF, 0xE0];
    let mut session = qwen_with(Region::CnBeijing, shared(), Some(running()));
    session.speech_start().unwrap();
    assert!(session.frame(&jpeg).unwrap().is_empty());
    session.audio(&pcm(&[1, 2])).unwrap();
    let steps = session.speech_end().unwrap();
    let ends = ["input_audio_buffer.commit", "response.create"];
    assert_eq!(types(&steps), ends, "a picture refused is not kept");
    created(&mut session, "r1");
    let steps = session.respond("c1", "finished").unwrap();
    assert_eq!(types(&steps), ["conversation.item.create"]);
    assert_eq!(
        types(&done(&mut session, "r1", json!({}))),
        ["response.create"]
    );
    assert!(session.frame(&jpeg).unwrap().is_empty());
}

#[test]
fn no_deferred_picture_survives_close() {
    let jpeg = [0xFF, 0xD8, 0xFF, 0xE0];
    let mut session = qwen_with(Region::CnBeijing, shared(), Some(running()));
    session.speech_start().unwrap();
    session.audio(&pcm(&[1, 2])).unwrap();
    session.close();
    assert!(!session.accepts_frame());
    assert_eq!(session.frame(&jpeg).err(), Some(Fault::Closed));
}
