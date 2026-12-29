//! The reducer against hand-written server messages: no network, device, model or key.

use serde_json::{json, Value};

use super::*;
use crate::port::intent_tool;
use crate::rules::TaskView;

const ON: Consent = Consent {
    cloud_voice: true,
    screen: false,
};

fn settings() -> Setup {
    Setup {
        instructions: "PROMPT".into(),
        tools: vec![intent_tool()],
        language_prompt: Some("The speaker mostly talks in English.".into()),
        task: None,
    }
}

fn ready() -> Session {
    let (mut session, _) = Session::open(ON, settings()).unwrap();
    assert_eq!(session.speech_start(), Err(Fault::NotReady));
    assert_eq!(session.setup(&json!({"other": {}})), Ok(false));
    assert_eq!(session.setup(&json!({"setupComplete": {}})), Ok(true));
    session
}

fn sent(steps: &[Step]) -> Vec<Value> {
    let wires = steps.iter().filter_map(|step| match step {
        Step::Send(wire) => Some(wire.as_str()),
        _ => None,
    });
    wires.map(|w| serde_json::from_str(w).unwrap()).collect()
}

fn told(steps: &[Step]) -> Vec<&'static str> {
    let events = steps.iter().filter_map(|step| match step {
        Step::Emit(event) => Some(event),
        _ => None,
    });
    events
        .map(|event| match event {
            LiveEvent::Heard { .. } => "heard",
            LiveEvent::Said(_) => "said",
            LiveEvent::Audio(_) => "audio",
            LiveEvent::Call(_) => "call",
            LiveEvent::TurnDone => "done",
            LiveEvent::Usage(_) => "usage",
            LiveEvent::GoingAway => "going",
            LiveEvent::Closed(_) => "closed",
            LiveEvent::Progress(Progress::Hearing) => "hearing",
            LiveEvent::Progress(Progress::Committed) => "committed",
            LiveEvent::Progress(Progress::NoSpeech) => "no_speech",
        })
        .collect()
}

/// The one wait asked for.
fn wait(steps: &[Step]) -> (TurnId, Duration) {
    let mut waits = steps.iter().filter_map(|step| match step {
        Step::WaitForWords { turn, after } => Some((*turn, *after)),
        _ => None,
    });
    let wait = waits.next().expect("a wait");
    assert!(waits.next().is_none());
    wait
}

/// One sentence, with or without speech in it for the server.
fn say(session: &mut Session, voiced: bool) -> Vec<Step> {
    let mut steps = session.speech_start().unwrap();
    steps.extend(session.audio(&[1; 640]).unwrap());
    if voiced {
        let found = json!({"voiceActivity": {"type": "ACTIVITY_START"}});
        assert!(session.receive(&found).unwrap().is_empty());
    }
    steps.extend(session.speech_end().unwrap());
    steps
}

fn words(text: &str) -> Value {
    json!({"serverContent": {"inputTranscription": {"text": text}}})
}

fn call(id: &str, kind: &str) -> Value {
    json!({"toolCall": {"functionCalls": [{"id": id, "name": "intent", "args": {"kind": kind, "evidence": "x"}}]}})
}

fn spoken(kind: &str, data: &str) -> Value {
    json!({"serverContent": {"modelTurn": {"parts": [{"inlineData": {"mimeType": kind, "data": data}}]}}})
}

fn speaks() -> Value {
    spoken("audio/pcm;rate=24000", &STANDARD.encode([1, 0, 2, 0]))
}

fn done() -> Value {
    json!({"serverContent": {"turnComplete": true},
           "usageMetadata": {"promptTokenCount": 10, "responseTokenCount": 2}})
}

/// A question answered up to the reply the model owes, with that reply's wait.
fn owed() -> (Session, TurnId) {
    let mut session = ready();
    say(&mut session, true);
    assert!(session.receive(&call("c1", "question")).unwrap().is_empty());
    let steps = session.receive(&words("why")).unwrap();
    assert_eq!(told(&steps), ["hearing", "heard", "call"]);
    let steps = session.respond("c1", "answer it").unwrap();
    let response = &sent(&steps)[0]["toolResponse"]["functionResponses"][0];
    assert_eq!(
        response,
        &json!({"id": "c1", "name": "intent", "response": {"result": "answer it"}, "scheduling": "WHEN_IDLE"})
    );
    let beside = session.receive(&speaks()).unwrap();
    assert!(beside.is_empty(), "speech next to a call is never played");
    let steps = session.receive(&done()).unwrap();
    assert_eq!(told(&steps), ["usage", "done"]);
    let (id, after) = wait(&steps);
    assert_eq!(after, REPLY_WAIT);
    (session, id)
}

#[test]
fn the_setup_is_the_measured_one_with_manual_activity_and_audio_only() {
    let (_, first) = Session::open(ON, settings()).unwrap();
    let message: Value = serde_json::from_str(first.as_str()).unwrap();
    let tool = intent_tool();
    assert_eq!(
        message,
        json!({"setup": {
            "model": "models/gemini-4-live",
            "generationConfig": {"responseModalities": ["AUDIO"], "mediaResolution": "MEDIA_RESOLUTION_LOW",
                                 "thinkingConfig": {"thinkingLevel": "minimal"}},
            "systemInstruction": {"parts": [{"text": "PROMPT"}]},
            "tools": [{"functionDeclarations": [{"name": tool.name, "description": tool.description,
                                                 "parametersJsonSchema": tool.parameters}]}],
            "realtimeInputConfig": {"automaticActivityDetection": {"disabled": true}},
            "contextWindowCompression": {"triggerTokens": 8000, "slidingWindow": {"targetTokens": 5000}},
            "inputAudioTranscription": {},
            "outputAudioTranscription": {},
        }})
    );
}

#[test]
fn the_picked_language_goes_as_a_code_and_never_as_a_description() {
    let told = |hint: Option<&str>| {
        let setup = Setup {
            language_prompt: hint.map(str::to_owned),
            ..settings()
        };
        let (_, first) = Session::open(ON, setup).unwrap();
        let message: Value = serde_json::from_str(first.as_str()).unwrap();
        message["setup"]["inputAudioTranscription"].clone()
    };
    for code in ["en-US", "th-TH", "cmn-Hans-CN", "ja-JP"] {
        assert_eq!(told(Some(code)), json!({"languageCodes": [code]}));
    }
    assert_eq!(told(None), json!({}), "automatic is set up as before");
    for other in [
        "The speaker mostly talks in English.",
        "",
        "th",
        "th-",
        "th_TH",
        "ไทย-ไทย",
    ] {
        assert_eq!(told(Some(other)), json!({}), "{other}");
    }
}

#[test]
fn no_consent_or_a_shared_screen_without_a_task_opens_nothing() {
    let off = Consent::default();
    let shares = Consent { screen: true, ..ON };
    assert_eq!(Session::open(off, settings()).err(), Some(Fault::NoConsent));
    assert_eq!(
        Session::open(shares, settings()).err(),
        Some(Fault::AudioOnly)
    );
    let task = Setup {
        task: Some(TaskView::default()),
        ..settings()
    };
    assert_eq!(Session::open(off, task).err(), Some(Fault::NoConsent));
    let (mut session, _) = Session::open(ON, settings()).unwrap();
    let refused = session.setup(&json!({"error": {"message": "private detail"}}));
    assert_eq!(refused, Err(SetupFault::Failed));
    assert_eq!(session.speech_start(), Err(Fault::Closed));
}

#[test]
fn only_the_model_with_known_prices_is_ever_used() {
    for wanted in [
        None,
        Some(""),
        Some("  "),
        Some(MODEL),
        Some(" gemini-4-live "),
    ] {
        assert_eq!(model(wanted), Some(MODEL));
    }
    for wanted in [
        "gemini-4-live-preview",
        "GEMINI-4-LIVE",
        "models/gemini-4-live",
        "x",
    ] {
        assert_eq!(model(Some(wanted)), None);
    }
}

#[test]
fn speech_goes_as_whole_16_khz_samples_inside_one_manual_activity() {
    let mut session = ready();
    assert!(session.audio(&[1; 4]).unwrap().is_empty(), "outside one");
    let start = json!({"realtimeInput": {"activityStart": {}}});
    assert_eq!(sent(&session.speech_start().unwrap()), [start]);
    let audio = sent(&session.audio(&[1, 2, 3]).unwrap());
    let data = json!({"data": STANDARD.encode([1, 2]), "mimeType": "audio/pcm;rate=16000"});
    assert_eq!(audio, [json!({"realtimeInput": {"audio": data}})]);
    assert_eq!(session.audio(&[0; 32_002]), Err(Fault::TooLarge));
    let end = json!({"realtimeInput": {"activityEnd": {}}});
    assert_eq!(sent(&session.speech_end().unwrap()), [end]);
    assert!(session.audio(&[1; 4]).unwrap().is_empty());
}

#[test]
fn a_sentence_with_no_audio_sends_no_end_and_the_next_one_no_second_start() {
    let mut session = ready();
    session.speech_start().unwrap();
    assert_eq!(session.speech_end(), Err(Fault::NoSpeech));
    assert!(session.speech_start().unwrap().is_empty());
    session.audio(&[1; 4]).unwrap();
    assert_eq!(sent(&session.speech_end().unwrap()).len(), 1);
    assert_eq!(sent(&session.speech_start().unwrap()).len(), 1);
}

#[test]
fn only_the_reply_owed_after_a_result_is_played_and_then_the_turn_is_over() {
    let (mut session, id) = owed();
    let steps = session.receive(&speaks()).unwrap();
    assert_eq!(steps, [Step::Emit(LiveEvent::Audio(vec![1, 0, 2, 0]))]);
    assert!(session.words_timed_out(id).unwrap().is_empty());
    let steps = session.receive(&done()).unwrap();
    assert_eq!(told(&steps), ["usage", "done"]);
    assert_eq!(steps.len(), 2, "nothing more is owed");
}

#[test]
fn a_reply_that_never_begins_ends_after_its_wait_or_at_the_next_sentence() {
    let (mut session, id) = owed();
    let steps = session.words_timed_out(id).unwrap();
    assert_eq!(told(&steps), ["usage", "done"], "counted as unreported");
    assert!(session.words_timed_out(id).unwrap().is_empty());

    let (mut session, _) = owed();
    let steps = session.speech_start().unwrap();
    assert_eq!(told(&steps), ["usage", "done"]);
    assert_eq!(sent(&steps).len(), 1);
}

#[test]
fn speech_cuts_the_reply_and_its_late_audio_is_dropped() {
    let (mut session, _) = owed();
    assert_eq!(told(&session.receive(&speaks()).unwrap()), ["audio"]);
    session.speech_start().unwrap();
    assert!(session.receive(&speaks()).unwrap().is_empty());
    let cut = json!({"serverContent": {"interrupted": true}});
    assert!(session.receive(&cut).unwrap().is_empty());
    assert_eq!(told(&session.receive(&done()).unwrap()), ["usage", "done"]);

    let (mut session, _) = owed();
    session.receive(&speaks()).unwrap();
    assert!(session.interrupt_playback().unwrap().is_empty());
    assert!(session.receive(&speaks()).unwrap().is_empty());
}

#[test]
fn an_answer_a_resume_or_a_stop_waits_until_its_words_stop_coming() {
    for kind in ["answer", "resume", "stop"] {
        let mut session = ready();
        say(&mut session, true);
        assert!(session.receive(&call("c1", kind)).unwrap().is_empty());
        let steps = session.receive(&words("stop")).unwrap();
        assert_eq!(told(&steps), ["hearing", "heard"], "{kind}");
        let steps = session.receive(&done()).unwrap();
        assert_eq!(told(&steps), ["usage"]);
        let (first, after) = wait(&steps);
        assert_eq!(after, WORDS_SETTLE);
        let steps = session.receive(&words(" not yet")).unwrap();
        assert_eq!(told(&steps), ["hearing", "heard"]);
        assert_eq!(steps.len(), 2, "one timer at a time");
        let steps = session.words_timed_out(first).unwrap();
        assert!(told(&steps).is_empty());
        let (second, _) = wait(&steps);
        let steps = session.words_timed_out(second).unwrap();
        assert_eq!(told(&steps), ["call", "done"]);
    }
}

#[test]
fn a_call_whose_words_never_come_goes_on_without_them_and_late_ones_are_dropped() {
    let mut session = ready();
    say(&mut session, true);
    session.receive(&call("c1", "request")).unwrap();
    let steps = session.receive(&done()).unwrap();
    let (id, after) = wait(&steps);
    assert_eq!((told(&steps), after), (vec!["usage"], WORDS_WAIT));
    assert_eq!(
        session.receive(&done()).map(|s| told(&s)),
        Ok(vec!["usage"])
    );
    let steps = session.words_timed_out(id).unwrap();
    assert_eq!(told(&steps), ["call", "done"]);
    assert_eq!(told(&session.receive(&words("late")).unwrap()), ["hearing"]);
}

#[test]
fn a_noise_ends_in_its_place_with_no_reply_and_real_speech_is_not_given_up() {
    let mut session = ready();
    let (id, after) = wait(&say(&mut session, false));
    assert_eq!(after, UNHEARD_WAIT);
    let steps = session.words_timed_out(id).unwrap();
    assert_eq!(told(&steps), ["no_speech", "usage", "done"]);

    let (id, _) = wait(&say(&mut session, false));
    let found = json!({"voiceActivity": {"type": "ACTIVITY_START"}});
    session.receive(&found).unwrap();
    assert!(session.words_timed_out(id).unwrap().is_empty());
    let committed = json!({"voiceActivity": {"type": "ACTIVITY_END"}});
    assert_eq!(told(&session.receive(&committed).unwrap()), ["committed"]);

    let (id, _) = wait(&say(&mut session, false));
    assert!(session.words_timed_out(id).unwrap().is_empty());
    let steps = session.receive(&done()).unwrap();
    let ended = ["usage", "done", "no_speech", "usage", "done"];
    assert_eq!(told(&steps), ended);
}

#[test]
fn a_reply_is_billed_by_modality_and_never_for_less_than_it_may_cost() {
    let usage = json!({
        "promptTokenCount": 1_000,
        "promptTokensDetails": [{"modality": "TEXT", "tokenCount": 600}, {"modality": "AUDIO", "tokenCount": 300}],
        "responseTokenCount": 100,
        "responseTokensDetails": [{"modality": "AUDIO", "tokenCount": 80}, {"modality": "TEXT", "tokenCount": 20}],
        "thoughtsTokenCount": 5,
    });
    let known = 600.0 * 0.75 + 300.0 * 3.0 + 80.0 * 12.0 + 20.0 * 4.5 + 5.0 * 4.5;
    let guessed = 100.0 * 3.0;
    assert!((cost_usd(&usage) - (known + guessed) / 1e6).abs() < 1e-12);
    let bare = json!({"promptTokenCount": 10, "responseTokenCount": 2});
    assert!((cost_usd(&bare) - (10.0 * 3.0 + 2.0 * 12.0) / 1e6).abs() < 1e-12);
    let odd = json!({"promptTokensDetails": [{"modality": "NEW", "tokenCount": 10}]});
    assert!((cost_usd(&odd) - 30.0 / 1e6).abs() < 1e-12);
    for none in [
        Value::Null,
        json!({}),
        json!({"promptTokenCount": -5, "responseTokenCount": "many"}),
    ] {
        assert_eq!(cost_usd(&none), 0.0);
    }
    let huge = json!({"promptTokenCount": u64::MAX, "responseTokenCount": u64::MAX});
    assert!(cost_usd(&huge).is_finite() && cost_usd(&huge) > 1.0);
}

#[test]
fn a_reply_with_no_usable_count_costs_the_fixed_charge() {
    for usage in [
        Value::Null,
        json!({}),
        json!({"promptTokenCount": 0}),
        json!("free"),
    ] {
        let mut session = ready();
        say(&mut session, true);
        let end = json!({"serverContent": {"turnComplete": true}, "usageMetadata": usage});
        let steps = session.receive(&end).unwrap();
        assert_eq!(told(&steps), ["usage", "done"]);
        let Step::Emit(LiveEvent::Usage(usage)) = &steps[0] else {
            unreachable!()
        };
        assert_eq!(usage.usd, UNREPORTED_REPLY_USD);
    }
}

#[test]
fn a_sentence_gets_one_call_and_a_call_one_result() {
    let mut session = ready();
    say(&mut session, true);
    session.receive(&words("why")).unwrap();
    let steps = session.receive(&call("c1", "chat")).unwrap();
    assert_eq!(told(&steps), ["call"]);
    let again = session.receive(&call("c1", "chat")).unwrap();
    assert!(again.is_empty(), "sent twice");
    let steps = session.receive(&call("c2", "request")).unwrap();
    assert!(told(&steps).is_empty());
    let response = &sent(&steps)[0]["toolResponse"]["functionResponses"][0];
    assert_eq!(response["response"]["result"], ONE_CALL);
    assert_eq!(response["scheduling"], "SILENT");
    assert_eq!(sent(&session.tool_result("c1", "noted").unwrap()).len(), 1);
    for id in ["c1", "c2", "never"] {
        assert!(session.tool_result(id, "again").unwrap().is_empty());
        assert!(session.respond(id, "again").unwrap().is_empty());
    }
}

#[test]
fn what_cannot_be_read_closes_the_session_and_keeps_no_text() {
    let nameless = json!({"toolCall": {"functionCalls": [{"id": "c9", "args": {}}]}});
    for (message, fault) in [
        (spoken("audio/pcm;rate=16000", "AAAA"), Fault::Malformed),
        (spoken("audio/mpeg", "AAAA"), Fault::Malformed),
        (
            spoken("audio/pcm;rate=24000", "not base64!"),
            Fault::Malformed,
        ),
        (nameless, Fault::Malformed),
        (words(&"a".repeat(MAX_ARGUMENTS + 1)), Fault::Malformed),
        (json!({"error": {"message": "private"}}), Fault::Provider),
    ] {
        let mut session = ready();
        say(&mut session, true);
        session.receive(&words("why")).unwrap();
        session.receive(&call("c1", "question")).unwrap();
        session.respond("c1", "answer it").unwrap();
        session.receive(&done()).unwrap();
        if message["serverContent"]["inputTranscription"].is_object() {
            say(&mut session, true);
        }
        assert_eq!(session.receive(&message), Err(fault));
        assert_eq!(session.speech_start(), Err(Fault::Closed));
        assert!(!format!("{fault:?}").contains("private"));
    }
}

#[test]
fn unknown_messages_change_nothing_and_bad_arguments_are_answered_as_unreadable() {
    let mut session = ready();
    say(&mut session, true);
    for message in [
        json!({}),
        json!({"serverContent": null}),
        json!({"serverContent": [1], "toolCall": "x", "voiceActivity": 7}),
        json!({"toolCallCancellation": {"ids": ["c1"]}}),
        json!({"type": "session.updated"}),
        json!({"serverContent": {"turnComplete": "true", "interrupted": 1}}),
    ] {
        assert!(session.receive(&message).unwrap().is_empty(), "{message}");
    }
    let bad =
        json!({"toolCall": {"functionCalls": [{"id": "c1", "name": "intent", "args": "stop"}]}});
    let steps = session.receive(&bad).unwrap();
    let response = &sent(&steps)[0]["toolResponse"]["functionResponses"][0];
    assert_eq!(response["response"]["result"], UNREADABLE);
}

#[test]
fn a_connection_the_server_will_close_is_renewed_and_an_idle_one_kept() {
    let mut session = ready();
    assert_eq!(session.renew_after(), RENEW_AFTER);
    let steps = session.receive(&json!({"goAway": {"timeLeft": "50s"}}));
    assert_eq!(told(&steps.unwrap()), ["going"]);
    assert_eq!(session.renew_after(), Duration::ZERO);
    let update = &sent(&session.keep_alive().unwrap())[0]["contextUpdate"];
    assert_eq!(update["systemInstruction"]["parts"][0]["text"], "PROMPT");
    let functions = &update["tools"]["tools"][0]["functionDeclarations"];
    assert_eq!(functions[0]["name"], "intent");
    assert!(session.keep_alive_after() < Duration::from_secs(120));
}

#[test]
fn too_many_sentences_without_a_reply_close_the_session() {
    let mut session = ready();
    for _ in 0..MAX_PENDING {
        say(&mut session, true);
    }
    session.speech_start().unwrap();
    session.audio(&[1; 4]).unwrap();
    assert_eq!(session.speech_end(), Err(Fault::Backlog));
    assert!(session.close().is_empty());
}

fn inputs(steps: &[Step]) -> Vec<Value> {
    sent(steps)
        .into_iter()
        .map(|m| m["realtimeInput"].clone())
        .collect()
}

#[test]
fn text_to_read_out_is_sent_as_a_turn_of_its_own_and_its_reply_is_played() {
    let mut session = ready();
    let steps = session.say("Tell the user: 130,543").unwrap();
    let text = json!({"text": "Tell the user: 130,543"});
    assert_eq!(
        inputs(&steps),
        [
            json!({"activityStart": {}}),
            text,
            json!({"activityEnd": {}})
        ]
    );
    assert_eq!(wait(&steps).1, REPLY_WAIT);
    assert_eq!(told(&session.receive(&speaks()).unwrap()), ["audio"]);
    assert_eq!(told(&session.receive(&done()).unwrap()), ["usage", "done"]);
    assert!(session.pending.is_empty());
}

#[test]
fn a_text_to_read_out_that_gets_no_reply_ends_unanswered() {
    let mut session = ready();
    let (id, _) = wait(&session.say("Read this").unwrap());
    let steps = session.words_timed_out(id).unwrap();
    assert_eq!(told(&steps), ["usage", "done"]);
}

#[test]
fn an_answer_said_before_the_text_is_read_out_keeps_its_own_reply() {
    let cut = json!({"serverContent": {"interrupted": true}});
    for ends in [vec![cut, done()], vec![done()], vec![]] {
        let mut session = ready();
        session.say("Read this question").unwrap();
        let steps = say(&mut session, true);
        assert_eq!(
            told(&steps),
            ["usage", "done"],
            "the text's reply never comes"
        );
        for late in &ends {
            let told = told(&session.receive(late).unwrap());
            assert!(!told.contains(&"done"), "that end is not the answer's");
        }
        assert!(session.pending.len() == 1 && !session.pending[0].interrupted);
        assert_eq!(
            told(&session.receive(&words("stop")).unwrap()),
            ["hearing", "heard"]
        );
        session.receive(&call("c1", "stop")).unwrap();
        let steps = session.receive(&done()).unwrap();
        let (id, _) = wait(&steps); // more of its words may still come
        assert_eq!(told(&steps), ["usage"]);
        let steps = session.words_timed_out(id).unwrap();
        assert_eq!(told(&steps), ["call", "done"]);
        assert!(session.pending.is_empty());
    }
}

#[test]
fn the_end_of_a_cut_text_that_comes_while_the_person_speaks_ends_nothing_later() {
    let mut session = ready();
    session.say("Read this question").unwrap();
    session.speech_start().unwrap();
    session.audio(&[1; 640]).unwrap();
    assert_eq!(told(&session.receive(&done()).unwrap()), ["usage"]);
    session.speech_end().unwrap();
    let steps = session.receive(&done()).unwrap();
    assert_eq!(
        told(&steps),
        ["usage", "done"],
        "the sentence's own silent reply"
    );
}

#[test]
fn nothing_is_read_out_while_the_person_speaks_or_a_reply_is_owed() {
    let mut session = ready();
    session.speech_start().unwrap();
    assert!(session.say("Read this").unwrap().is_empty());
    session.audio(&[1; 640]).unwrap();
    session.speech_end().unwrap();
    assert!(session.say("Read this").unwrap().is_empty());
    session.receive(&done()).unwrap();
    assert!(session.say("  ").unwrap().is_empty());
    assert_eq!(inputs(&session.say("Read this").unwrap()).len(), 3);
}

/// The calls answered here, with what they were told.
fn refused(steps: &[Step]) -> Vec<(String, String)> {
    let results = sent(steps)
        .into_iter()
        .map(|m| m["toolResponse"]["functionResponses"][0].clone());
    results
        .map(|r| {
            assert_eq!(r["scheduling"], "SILENT", "nothing is said about it");
            let text = |v: &Value| v.as_str().unwrap().to_owned();
            (text(&r["id"]), text(&r["response"]["result"]))
        })
        .collect()
}

fn one_call(id: &str) -> Vec<(String, String)> {
    vec![(id.to_owned(), ONE_CALL.to_owned())]
}

#[test]
fn a_text_that_is_read_out_can_call_nothing() {
    for kind in ["request", "answer", "question", "stop"] {
        let mut session = ready();
        session.say("Read this question").unwrap();
        let steps = session.receive(&call("c1", kind)).unwrap();
        assert_eq!((told(&steps), refused(&steps)), (vec![], one_call("c1")));
        let again = session.receive(&call("c1", kind)).unwrap();
        assert!(again.is_empty(), "sent twice, it gets one answer");
        assert_eq!(told(&session.receive(&speaks()).unwrap()), ["audio"]);
        session.speech_start().unwrap();
        let steps = session.receive(&call("c2", kind)).unwrap();
        assert_eq!((told(&steps), refused(&steps)), (vec![], one_call("c2")));
        assert_eq!(told(&session.receive(&done()).unwrap()), ["usage", "done"]);
    }
}

#[test]
fn what_is_left_of_a_cut_text_is_never_taken_for_the_answer_to_the_person() {
    let mut session = ready();
    session.say("Read this question").unwrap();
    session.speech_start().unwrap();
    let steps = session.receive(&call("c1", "answer")).unwrap();
    assert_eq!((told(&steps), refused(&steps)), (vec![], one_call("c1")));
    session.audio(&[1; 640]).unwrap();
    session.speech_end().unwrap();
    let steps = session.receive(&call("c2", "request")).unwrap();
    assert_eq!((told(&steps), refused(&steps)), (vec![], one_call("c2")));
    assert!(session.receive(&speaks()).unwrap().is_empty());
    let said = json!({"serverContent": {"outputTranscription": {"text": "Shall I"}}});
    assert!(session.receive(&said).unwrap().is_empty());
    assert!(!session.pending[0].started, "none of it was their reply");
    assert_eq!(told(&session.receive(&done()).unwrap()), ["usage"]);
    session.receive(&words("open notes")).unwrap();
    let steps = session.receive(&call("c3", "request")).unwrap();
    assert_eq!(told(&steps), ["call"]);
    assert_eq!(told(&session.receive(&done()).unwrap()), ["usage", "done"]);
}

#[test]
fn a_call_that_beats_its_words_is_the_persons_once_the_server_heard_them() {
    let mut session = ready();
    session.say("Read this question").unwrap();
    say(&mut session, true);
    assert!(session.receive(&call("c1", "request")).unwrap().is_empty());
    let steps = session.receive(&words("open notes")).unwrap();
    assert_eq!(told(&steps), ["hearing", "heard", "call"]);
    assert_eq!(told(&session.receive(&done()).unwrap()), ["usage", "done"]);
}

#[test]
fn a_cut_text_stays_cut_while_no_sentence_was_sent() {
    let mut session = ready();
    session.say("Read this question").unwrap();
    session.speech_start().unwrap();
    assert_eq!(session.speech_end(), Err(Fault::NoSpeech));
    session.speech_start().unwrap();
    let steps = session.receive(&call("c1", "answer")).unwrap();
    assert_eq!((told(&steps), refused(&steps)), (vec![], one_call("c1")));
    session.audio(&[1; 640]).unwrap();
    let steps = session.speech_end().unwrap();
    let (id, _) = wait(&steps);
    let steps = session.words_timed_out(id).unwrap();
    assert_eq!(told(&steps), ["no_speech", "usage", "done"]);
    say(&mut session, true);
    let ended = session.receive(&done()).unwrap();
    assert_eq!(told(&ended), ["usage", "done"], "a later sentence's own");
}

#[test]
fn a_text_read_out_too_late_is_nobodys_answer() {
    let mut session = ready();
    let (id, _) = wait(&session.say("Read this question").unwrap());
    session.words_timed_out(id).unwrap();
    session.speech_start().unwrap();
    session.audio(&[1; 640]).unwrap();
    session.speech_end().unwrap();
    let steps = session.receive(&call("c1", "answer")).unwrap();
    assert_eq!((told(&steps), refused(&steps)), (vec![], one_call("c1")));
    assert_eq!(told(&session.receive(&done()).unwrap()), ["usage"]);
    session.receive(&words("open notes")).unwrap();
    assert_eq!(told(&session.receive(&done()).unwrap()), ["usage", "done"]);
}

#[test]
fn a_text_the_server_never_answered_does_not_silence_the_next_one() {
    let cut = json!({"serverContent": {"interrupted": true}});
    for spoke in [false, true] {
        for ends in [vec![], vec![done()], vec![cut.clone(), done()]] {
            let mut session = ready();
            let (id, _) = wait(&session.say("Read this question").unwrap());
            if spoke {
                session.speech_start().unwrap();
                assert_eq!(session.speech_end(), Err(Fault::NoSpeech));
            } else {
                session.words_timed_out(id).unwrap();
            }
            // With what the server owed all here, another end would be the next one's own.
            for _ in 0..if ends.is_empty() { 2 } else { 1 } {
                session.say("Read this result").unwrap();
                for late in &ends {
                    let told = told(&session.receive(late).unwrap());
                    assert!(!told.contains(&"done"), "that end is the first text's");
                }
                assert_eq!(told(&session.receive(&speaks()).unwrap()), ["audio"]);
                let steps = session.receive(&call("c1", "answer")).unwrap();
                assert!(told(&steps).is_empty(), "it still can call nothing");
                assert_eq!(told(&session.receive(&done()).unwrap()), ["usage", "done"]);
            }
        }
    }
}

#[test]
fn an_end_that_never_comes_for_a_cut_text_is_not_looked_for_in_later_sentences() {
    let mut session = ready();
    session.say("Read this question").unwrap();
    say(&mut session, true);
    session.receive(&words("thanks")).unwrap();
    let silent = told(&session.receive(&done()).unwrap());
    assert_eq!(silent, ["usage", "done"], "the end of what was just heard");
    say(&mut session, true);
    let silent = told(&session.receive(&done()).unwrap());
    assert_eq!(silent, ["usage", "done"], "and of the one after it");

    let mut session = ready();
    session.say("Read this question").unwrap();
    say(&mut session, true);
    session.speech_start().unwrap();
    let silent = told(&session.receive(&done()).unwrap());
    assert_eq!(silent, ["usage", "done"], "spoken over in its turn");

    let (mut session, id) = owed();
    session.words_timed_out(id).unwrap();
    say(&mut session, true);
    let silent = told(&session.receive(&done()).unwrap());
    assert_eq!(silent, ["usage", "done"], "no text was read out at all");
}

#[test]
fn a_text_read_out_too_late_is_not_the_answer_to_a_question_either() {
    let mut session = ready();
    say(&mut session, true);
    session.receive(&words("why")).unwrap();
    session.receive(&call("c1", "question")).unwrap();
    session.receive(&done()).unwrap();
    let (id, _) = wait(&session.say("Read this result").unwrap());
    session.words_timed_out(id).unwrap();
    session.respond("c1", "answer it").unwrap();
    assert!(session.receive(&speaks()).unwrap().is_empty());
    assert_eq!(told(&session.receive(&done()).unwrap()), ["usage"]);
    assert_eq!(told(&session.receive(&speaks()).unwrap()), ["audio"]);
    assert_eq!(told(&session.receive(&done()).unwrap()), ["usage", "done"]);
}

#[test]
fn the_cost_of_a_cut_text_does_not_pay_for_the_persons_reply() {
    let mut session = ready();
    session.say("Read this question").unwrap();
    say(&mut session, true);
    assert_eq!(told(&session.receive(&done()).unwrap()), ["usage"]);
    session.receive(&words("thanks")).unwrap();
    let unpriced = json!({"serverContent": {"turnComplete": true}});
    let steps = session.receive(&unpriced).unwrap();
    let cost = LiveEvent::Usage(uncounted(UNREPORTED_REPLY_USD));
    assert_eq!(steps, [Step::Emit(cost), Step::Emit(LiveEvent::TurnDone)]);
}

fn heard(steps: &[Step]) -> Vec<&str> {
    let events = steps.iter().filter_map(|step| match step {
        Step::Emit(LiveEvent::Heard { text, .. }) => Some(text.as_str()),
        _ => None,
    });
    events.collect()
}

#[test]
fn a_sentence_spoken_over_still_passes_its_call_on_for_the_caller_to_judge() {
    let mut session = ready();
    say(&mut session, true);
    session.speech_start().unwrap();
    session.receive(&words("open notes")).unwrap();
    let steps = session.receive(&call("c1", "request")).unwrap();
    assert_eq!(told(&steps), ["call"]);

    let mut session = ready();
    say(&mut session, true);
    session.speech_start().unwrap();
    assert!(session.receive(&call("c1", "pause")).unwrap().is_empty());
    let steps = session.receive(&done()).unwrap();
    assert_eq!(told(&steps), ["usage", "call", "done"]);
}

#[test]
fn the_next_sentences_words_wait_until_the_one_before_is_answered() {
    let mut session = ready();
    say(&mut session, true);
    let steps = session.receive(&words("first")).unwrap();
    assert_eq!(heard(&steps), ["first"]);
    say(&mut session, true);
    assert!(heard(&session.receive(&words("second")).unwrap()).is_empty());
    assert_eq!(heard(&session.receive(&done()).unwrap()), ["second"]);
}

#[test]
fn words_that_belong_to_no_ended_sentence_never_join_the_next() {
    let mut session = ready();
    say(&mut session, true);
    session.receive(&call("c1", "request")).unwrap();
    let (id, _) = wait(&session.receive(&done()).unwrap());
    session.words_timed_out(id).unwrap();
    session.speech_start().unwrap();
    session.audio(&[1; 640]).unwrap();
    assert!(heard(&session.receive(&words("yes")).unwrap()).is_empty());
    session.speech_end().unwrap();
    let steps = session.receive(&words("open notes")).unwrap();
    assert_eq!(heard(&steps), ["open notes"]);
}

#[test]
fn calls_with_no_id_are_not_taken_for_one_sent_twice() {
    let mut session = ready();
    say(&mut session, true);
    session.receive(&words("wait")).unwrap();
    assert_eq!(
        told(&session.receive(&call("", "pause")).unwrap()),
        ["call"]
    );
    let steps = session.receive(&call("", "stop")).unwrap();
    assert_eq!(refused(&steps), one_call(""), "answered as the second one");
}

#[test]
fn the_server_cut_ends_the_reply_and_its_usage_is_counted() {
    let mut session = ready();
    say(&mut session, true);
    let cut = json!({"serverContent": {"interrupted": true}});
    assert!(session.receive(&cut).unwrap().is_empty());
    let steps = session.receive(&done()).unwrap();
    assert_eq!(told(&steps), ["usage", "done"]);
    assert!(session.pending.is_empty());
}

#[test]
fn a_pause_goes_at_its_first_words() {
    let mut session = ready();
    say(&mut session, true);
    assert!(session.receive(&call("c1", "pause")).unwrap().is_empty());
    let steps = session.receive(&words("wait")).unwrap();
    assert_eq!(told(&steps), ["hearing", "heard", "call"]);
}

#[test]
fn speech_with_no_words_is_not_no_speech() {
    let mut session = ready();
    say(&mut session, true);
    let steps = session.receive(&done()).unwrap();
    assert_eq!(told(&steps), ["usage", "done"]);
}

#[test]
fn a_text_read_out_ends_an_activity_left_open_and_the_next_sentence_has_its_own_picture() {
    let jpeg = [0xFF, 0xD8, 0xFF, 0xE0];
    let running = TaskView {
        running: true,
        ..TaskView::default()
    };
    let setup = Setup {
        task: Some(running),
        ..settings()
    };
    let shared = Consent { screen: true, ..ON };
    let (mut session, _) = Session::open(shared, setup).unwrap();
    session.setup(&json!({"setupComplete": {}})).unwrap();
    session.speech_start().unwrap();
    session.audio(&[1; 640]).unwrap();
    assert_eq!(session.frame(&jpeg).unwrap().len(), 1);
    session.speech_start().unwrap();
    assert_eq!(session.speech_end(), Err(Fault::NoSpeech));
    let steps = session.say("Read this result").unwrap();
    let input: Vec<_> = sent(&steps)
        .iter()
        .map(|v| v["realtimeInput"].clone())
        .collect();
    let expected = [
        json!({"text": "Read this result"}),
        json!({"activityEnd": {}}),
    ];
    assert_eq!(input, expected, "it is not begun again");
    session.receive(&speaks()).unwrap();
    session.receive(&done()).unwrap();
    session.speech_start().unwrap();
    session.audio(&[1; 640]).unwrap();
    assert_eq!(session.frame(&jpeg).unwrap().len(), 1);
    assert!(session.frame(&jpeg).unwrap().is_empty(), "and only one");
}

#[test]
fn one_picture_a_sentence_and_only_with_screen_consent() {
    let jpeg = [0xFF, 0xD8, 0xFF, 0xE0];
    for screen in [false, true] {
        let running = TaskView {
            running: true,
            ..TaskView::default()
        };
        let setup = Setup {
            task: Some(running),
            ..settings()
        };
        let (mut session, _) = Session::open(Consent { screen, ..ON }, setup).unwrap();
        session.setup(&json!({"setupComplete": {}})).unwrap();
        session.speech_start().unwrap();
        assert!(!session.accepts_frame(), "only alongside speech");
        session.audio(&[1; 640]).unwrap();
        assert_eq!(session.accepts_frame(), screen);
        assert_eq!(session.frame(&jpeg).unwrap().len(), usize::from(screen));
        assert!(!session.accepts_frame() && session.frame(&jpeg).unwrap().is_empty());
        session.close();
        assert_eq!(session.frame(&jpeg), Err(Fault::Closed));
    }
}
