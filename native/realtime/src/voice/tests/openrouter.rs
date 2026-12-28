//! The OpenRouter session as a reducer, and the request that writes a sentence down.

use super::*;

const PROMPT: &str = "The speaker speaks Thai.";

fn with_prompt() -> Setup {
    Setup {
        language_prompt: Some(PROMPT.into()),
        ..setup(None)
    }
}

fn open_router(setup: Setup) -> Session {
    let (mut session, _) = Session::open_openrouter(on(), setup).unwrap();
    assert_eq!(session.setup(&json!({"type": "session.updated"})), Ok(true));
    session
}

fn router() -> Session {
    open_router(setup(None))
}

fn sentences(steps: &[Step]) -> Vec<(TurnId, &words::Sentence)> {
    steps
        .iter()
        .filter_map(|step| match step {
            Step::WriteDown { turn, sentence } => Some((*turn, sentence)),
            _ => None,
        })
        .collect()
}

fn body(sentence: &words::Sentence) -> Value {
    serde_json::from_slice(&sentence.body()).unwrap()
}

fn wav(sentence: &words::Sentence) -> Vec<u8> {
    let body = body(sentence);
    STANDARD
        .decode(body["input_audio"]["data"].as_str().unwrap())
        .unwrap()
}

fn say_samples(session: &mut Session, samples: &[i16]) -> Vec<Step> {
    let mut steps = session.speech_start().unwrap();
    steps.extend(session.audio(&pcm(samples)).unwrap());
    steps.extend(session.speech_end().unwrap());
    steps
}

fn heard(events: &[LiveEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match event {
            LiveEvent::Heard { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn has_call(events: &[LiveEvent]) -> bool {
    events.iter().any(|e| matches!(e, LiveEvent::Call(_)))
}

/// The results the session gives to calls by itself.
fn refused(steps: &[Step]) -> Vec<String> {
    let outputs = sent(steps).into_iter().map(|v| v["item"].clone());
    outputs
        .filter(|item| item["type"] == "function_call_output")
        .map(|item| {
            assert!(item["output"].as_str().unwrap().starts_with("ignored: "));
            item["call_id"].as_str().unwrap().to_owned()
        })
        .collect()
}

/// A sentence whose reply has called: the call waits.
fn called() -> Session {
    let mut session = router();
    say(&mut session);
    committed(&mut session, "item1");
    created(&mut session, "r1");
    assert!(receive(&mut session, intent("r1", "c1")).is_empty());
    session
}

#[test]
fn the_setup_asks_for_no_transcription_and_no_server_turns() {
    let (_, wire) = Session::open_openrouter(on(), with_prompt()).unwrap();
    let update: Value = serde_json::from_str(wire.as_str()).unwrap();
    assert_eq!(update["type"], "session.update");
    let settings = &update["session"];
    assert_eq!(settings["type"], "realtime");
    assert_eq!(settings["instructions"], "BASE");
    assert_eq!(settings["output_modalities"], json!(["audio"]));
    assert_eq!(settings["tools"][0]["name"], "intent");
    let format = json!({"type": "audio/pcm", "rate": 24000});
    assert_eq!(
        settings["audio"],
        json!({"input": {"format": format, "turn_detection": null, "transcription": null},
               "output": {"format": format, "voice": "marin"}})
    );
    assert!(!wire.as_str().contains(PROMPT));
    assert!(!wire.as_str().contains("Bearer"));
    assert!(!wire.as_str().contains(OPENROUTER_KEY_VARIABLE));
}

#[test]
fn consent_is_needed_and_a_picture_goes_only_with_the_screen_shared_too() {
    let open = |consent, task| Session::open_openrouter(consent, setup(task)).err();
    assert_eq!(open(Consent::default(), None), Some(Fault::NoConsent));
    let screen_alone = Consent {
        cloud_voice: false,
        screen: true,
    };
    assert_eq!(open(screen_alone, None), Some(Fault::NoConsent));
    for screen in [false, true] {
        let consent = Consent {
            cloud_voice: true,
            screen,
        };
        let (mut session, _) = Session::open_openrouter(consent, setup(None)).unwrap();
        session.setup(&json!({"type": "session.updated"})).unwrap();
        session.speech_start().unwrap();
        session.audio(&pcm(&[1, 2])).unwrap();
        let picture = session.frame(&[0xFF, 0xD8, 0xFF, 0xE0]).unwrap();
        assert_eq!(!picture.is_empty(), screen);
    }
}

#[test]
fn openrouter_is_told_the_task_and_what_came_before_as_openai_is() {
    let running = TaskView {
        running: true,
        ..TaskView::default()
    };
    let steps = |mut session: Session| {
        let mut steps = session.context("Earlier: opened Notes").unwrap();
        session.set_task(Some(TaskView {
            question: Some("Allow paste?".into()),
            ..running.clone()
        }));
        steps.extend(session.speech_start().unwrap());
        steps.extend(session.note("Task started").unwrap());
        steps.extend(session.keep_alive().unwrap());
        steps
    };
    let relayed = steps(open_router(setup(Some(running.clone()))));
    assert_eq!(relayed, steps(ready_with(on(), Some(running.clone()))));
    assert_eq!(relayed.len(), 5);
}

#[test]
fn a_setting_left_out_is_harmless_unless_it_is_the_turn_setting() {
    let ignored = |param: Value, message: &str| {
        json!({"type": "error", "error": {"type": "invalid_request_error",
               "code": "session_option_ignored", "param": param, "message": message}})
    };
    let harmless = [
        ignored(json!("session.audio.input.transcription"), "left out"),
        ignored(Value::Null, "an option was left out"),
        json!({"type": "error", "error": {"code": "response_cancel_not_active"}}),
    ];
    for event in &harmless {
        let (mut session, _) = Session::open_openrouter(on(), setup(None)).unwrap();
        assert_eq!(session.setup(event), Ok(false), "{event}");
        assert_eq!(session.setup(&json!({"type": "session.updated"})), Ok(true));
        assert!(session.receive(event).unwrap().is_empty(), "{event}");
    }

    let mut no_param = ignored(Value::Null, "turn_detection was ignored");
    no_param["error"].as_object_mut().unwrap().remove("param");
    let fatal = [
        ignored(json!("session.audio.input.turn_detection"), "left out"),
        ignored(json!(["session", ["audio", "turn_detection"]]), "left out"),
        no_param,
    ];
    for event in &fatal {
        let (mut session, _) = Session::open_openrouter(on(), setup(None)).unwrap();
        assert!(session.setup(event).is_err(), "{event}");
        let mut session = router();
        assert_eq!(
            session.receive(event).err(),
            Some(Fault::Provider),
            "{event}"
        );
        assert_eq!(session.speech_start().err(), Some(Fault::Closed));
    }
}

#[test]
fn each_sentence_is_written_down_from_its_own_16_khz_sound() {
    let mut session = router();
    let first = say_samples(&mut session, &[1, 2, 3, 4]);
    let second = say_samples(&mut session, &[-5, 600, 7, 8]);
    assert_eq!(
        types(&first),
        [
            "input_audio_buffer.append",
            "input_audio_buffer.commit",
            "response.create"
        ]
    );
    let (first, second) = (sentences(&first), sentences(&second));
    assert_eq!((first.len(), second.len()), (1, 1));
    assert_eq!((first[0].0, second[0].0), (TurnId(1), TurnId(2)));
    assert_eq!(wav(first[0].1)[44..], pcm(&[1, 2, 3, 4])[..]);
    assert_eq!(wav(second[0].1)[44..], pcm(&[-5, 600, 7, 8])[..]);
}

#[test]
fn a_sentence_past_its_bound_sends_nothing_more() {
    let mut session = router();
    session.speech_start().unwrap();
    let block = vec![0; MAX_AUDIO_BYTES];
    for _ in 0..words::MAX_PCM / MAX_AUDIO_BYTES {
        assert_eq!(
            types(&session.audio(&block).unwrap()),
            ["input_audio_buffer.append"]
        );
    }
    assert_eq!(session.audio(&block).err(), Some(Fault::TooLarge));
}

#[test]
fn the_request_is_a_mono_16_khz_wave_file_for_openai_only() {
    let sound = pcm(&[1, -2, 300, i16::MIN]);
    let sentence = words::Sentence::new(sound.clone(), None);
    let wav = wav(&sentence);
    let u16_at = |at: usize| u16::from_le_bytes([wav[at], wav[at + 1]]);
    let u32_at = |at: usize| u32::from_le_bytes([wav[at], wav[at + 1], wav[at + 2], wav[at + 3]]);
    assert_eq!(wav.len(), 44 + sound.len());
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(u32_at(4) as usize, 36 + sound.len());
    assert_eq!(&wav[8..16], b"WAVEfmt ");
    assert_eq!(u32_at(16), 16, "the size of the format block");
    assert_eq!(u16_at(20), 1, "PCM");
    assert_eq!(u16_at(22), 1, "mono");
    assert_eq!(u32_at(24), 16_000);
    assert_eq!(u32_at(28), 32_000, "bytes a second");
    assert_eq!(u16_at(32), 2, "bytes a sample");
    assert_eq!(u16_at(34), 16, "bits a sample");
    assert_eq!(&wav[36..40], b"data");
    assert_eq!(u32_at(40) as usize, sound.len());
    assert_eq!(wav[44..], sound[..]);
    assert_eq!(
        body(&sentence),
        json!({"model": "openai/gpt-4o-mini-transcribe", "provider": {"only": ["openai"]},
               "input_audio": {"data": STANDARD.encode(&wav), "format": "wav"}})
    );
    let twenty_seconds = words::Sentence::new(vec![0; 640_000], None);
    assert!((twenty_seconds.estimate() - 0.001).abs() < 1e-12);
}

#[test]
fn the_picked_language_goes_with_each_sentence_and_only_when_picked() {
    let mut session = open_router(with_prompt());
    for _ in 0..2 {
        let steps = say(&mut session);
        assert_eq!(body(sentences(&steps)[0].1)["prompt"], PROMPT);
        for wire in sent(&steps) {
            assert!(!wire.to_string().contains(PROMPT));
        }
    }
    let steps = say(&mut router());
    assert!(body(sentences(&steps)[0].1).get("prompt").is_none());
}

#[test]
fn an_answer_is_read_strictly() {
    let words = |text: &str, usd| {
        Some(words::Words {
            text: text.into(),
            usd,
        })
    };
    assert_eq!(words::read(br#"{"text":"hi"}"#), words("hi", None));
    assert_eq!(words::read(br#"{"text":"","usage":{}}"#), words("", None));
    assert_eq!(
        words::read(br#"{"text":"hi","usage":{"cost":null}}"#),
        words("hi", None)
    );
    assert_eq!(
        words::read(br#"{"text":"hi","usage":{"cost":0.25},"more":1}"#),
        words("hi", Some(0.25))
    );
    assert_eq!(
        words::read(br#"{"text":"hi","usage":{"cost":0}}"#),
        words("hi", Some(0.0))
    );
    for bad in [
        "",
        "no",
        "[]",
        r#""hi""#,
        "{}",
        r#"{"text":null}"#,
        r#"{"text":5}"#,
        r#"{"text":["hi"]}"#,
        r#"{"text":"a","text":"b"}"#,
        r#"{"text":"hi","usage":{"cost":1,"cost":0}}"#,
        r#"{"text":"hi","usage":{"cost":-0.1}}"#,
        r#"{"text":"hi","usage":{"cost":"0.1"}}"#,
        r#"{"text":"hi","usage":{"cost":true}}"#,
        r#"{"text":"hi","usage":{"cost":1e999}}"#,
        r#"{"text":"hi"} x"#,
    ] {
        assert!(words::read(bad.as_bytes()).is_none(), "{bad}");
    }
    let longest = "a".repeat(64 * 1024);
    let answer = |text: &str| json!({"text": text}).to_string().into_bytes();
    assert_eq!(words::read(&answer(&longest)), words(&longest, None));
    assert!(words::read(&answer(&format!("{longest}a"))).is_none());
}

#[test]
fn debug_forms_show_no_sound_words_or_prompt() {
    let sentence = words::Sentence::new(vec![77; 640], Some(PROMPT.into()));
    let shown = format!("{sentence:?}");
    assert!(!shown.contains("77, 77") && !shown.contains("Thai"));
    let step = format!(
        "{:?}",
        Step::WriteDown {
            turn: TurnId(1),
            sentence
        }
    );
    assert!(!step.contains("77, 77") && !step.contains("Thai"));
    let heard = words::Words {
        text: "private words".into(),
        usd: Some(0.001),
    };
    assert!(!format!("{heard:?}").contains("private"));
}

#[test]
fn the_words_are_billed_then_heard_then_release_the_call() {
    let mut session = called();
    let text = Some("open notes".to_owned());
    let steps = session.written_down(TurnId(1), text, 0.001).unwrap();
    let got = events(&steps);
    assert_eq!(got.len(), 3, "{got:?}");
    assert_eq!(got[0], usage(0.001, None, None, true));
    assert_eq!(heard(&got[1..2]), ["open notes"]);
    let args = json!({"kind": "request", "evidence": "open notes"});
    assert_eq!(got[2], the_call("c1", "intent", args));
    assert!(refused(&steps).is_empty());
    let ended = events(&done(
        &mut session,
        "r1",
        json!({"input_tokens": 1000, "output_tokens": 0}),
    ));
    assert_eq!(ended.len(), 2);
    let LiveEvent::Usage(billed) = &ended[0] else {
        panic!("{ended:?}")
    };
    assert!((billed.usd - 0.004).abs() < 1e-12 && !billed.transcription);
    assert_eq!(ended[1], LiveEvent::TurnDone);
}

#[test]
fn a_call_without_words_is_answered_here_and_never_passed_on() {
    for (text, silent) in [
        (None, false),
        (Some(String::new()), true),
        (Some(" ".into()), true),
    ] {
        let mut session = called();
        let mut steps = session.written_down(TurnId(1), text, 0.001).unwrap();
        steps.extend(done(&mut session, "r1", json!({"input_tokens": 1})));
        let got = events(&steps);
        assert!(!has_call(&got) && heard(&got).is_empty());
        assert_eq!(refused(&steps), ["c1"]);
        let no_speech = LiveEvent::Progress(Progress::NoSpeech);
        assert_eq!(got.contains(&no_speech), silent);
        assert_eq!(got.last(), Some(&LiveEvent::TurnDone));
    }
}

#[test]
fn an_ended_reply_waits_for_words_only_so_long() {
    let mut session = called();
    let waits = Step::WaitForWords {
        turn: TurnId(1),
        after: OPENROUTER_WORDS_WAIT,
    };
    assert_eq!(
        done(&mut session, "r1", json!({"input_tokens": 1})),
        [waits]
    );
    let steps = session.words_timed_out(TurnId(1)).unwrap();
    let got = events(&steps);
    assert!(!has_call(&got));
    assert_eq!(refused(&steps), ["c1"]);
    assert_eq!(got.last(), Some(&LiveEvent::TurnDone));
}

#[test]
fn a_commit_or_a_reply_nobody_asked_for_closes_the_session() {
    for event in [
        json!({"type": "response.created", "response": {"id": "r9"}}),
        json!({"type": "input_audio_buffer.committed", "item_id": "item9"}),
    ] {
        let mut session = router();
        assert_eq!(session.receive(&event).err(), Some(Fault::Malformed));
        assert_eq!(session.speech_start().err(), Some(Fault::Closed));

        let mut session = called();
        assert_eq!(session.receive(&event).err(), Some(Fault::Malformed));
    }
    let mut session = called();
    assert!(committed(&mut session, "item1").is_empty(), "a repeated id");
    assert!(created(&mut session, "r1").is_empty(), "a repeated id");
}

#[test]
fn a_call_in_the_reply_that_asks_back_is_refused() {
    let mut session = called();
    let text = Some("open notes".to_owned());
    session.written_down(TurnId(1), text, 0.001).unwrap();
    session.respond("c1", "Which one?").unwrap();
    let steps = done(&mut session, "r1", json!({"input_tokens": 1}));
    assert_eq!(types(&steps), ["response.create"]);
    assert!(sentences(&steps).is_empty(), "nothing was said");
    created(&mut session, "r2");
    let mut steps = receive(&mut session, intent("r2", "c2"));
    steps.extend(done(&mut session, "r2", json!({"input_tokens": 1})));
    assert!(!has_call(&events(&steps)));
    assert_eq!(refused(&steps), ["c2"]);
    assert_eq!(events(&steps).last(), Some(&LiveEvent::TurnDone));
}

#[test]
fn a_sentence_spoken_over_still_gets_its_own_words() {
    let mut session = called();
    assert_eq!(types(&session.speech_start().unwrap()), ["response.cancel"]);
    let text = Some("stop".to_owned());
    let got = events(&session.written_down(TurnId(1), text, 0.001).unwrap());
    assert_eq!(heard(&got), ["stop"]);
    assert!(has_call(&got), "the caller decides what of it still counts");
}
