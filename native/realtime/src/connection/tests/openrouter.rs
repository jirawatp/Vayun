//! The OpenRouter voice against an in-memory transport and a scripted scribe: no network, no device, no key.

use base64::{engine::general_purpose::STANDARD, Engine as _};

use super::*;
use crate::voice::words;

#[derive(Default)]
struct Log {
    started: Vec<(TurnId, Vec<u8>)>,
    answers: VecDeque<(TurnId, Result<Vec<u8>, TransportFault>)>,
    cancels: usize,
    refuse: bool,
}

/// What the test sees of the scribe the connection owns.
#[derive(Clone, Default)]
pub(super) struct Script(Arc<Mutex<Log>>);

struct MockScribe {
    url: &'static str,
    script: Script,
}

impl Scribe for MockScribe {
    fn url(&self) -> &str {
        self.url
    }

    fn start(
        &mut self,
        turn: TurnId,
        body: Vec<u8>,
        timeout: Duration,
    ) -> Result<(), TransportFault> {
        assert!(!timeout.is_zero() && timeout <= words::TIMEOUT);
        let mut log = self.script.0.lock().unwrap();
        if log.refuse {
            return Err(TransportFault::Failed);
        }
        log.started.push((turn, body));
        Ok(())
    }

    fn poll(&mut self) -> Option<(TurnId, Result<Vec<u8>, TransportFault>)> {
        self.script.0.lock().unwrap().answers.pop_front()
    }

    /// Leaves queued answers in place: the connection must not count on the scribe to drop them.
    fn cancel(&mut self) {
        self.script.0.lock().unwrap().cancels += 1;
    }
}

impl Script {
    fn started(&self) -> usize {
        self.0.lock().unwrap().started.len()
    }

    fn turn(&self, at: usize) -> TurnId {
        self.0.lock().unwrap().started[at].0
    }

    pub(super) fn body(&self, at: usize) -> Value {
        serde_json::from_slice(&self.0.lock().unwrap().started[at].1).unwrap()
    }

    /// The sound of a started request, without its WAV header.
    pub(super) fn sound(&self, at: usize) -> Vec<u8> {
        let body = self.body(at);
        let wav = STANDARD
            .decode(body["input_audio"]["data"].as_str().unwrap())
            .unwrap();
        wav[44..].to_vec()
    }

    fn cancels(&self) -> usize {
        self.0.lock().unwrap().cancels
    }

    fn push(&self, turn: TurnId, answer: Result<Vec<u8>, TransportFault>) {
        self.0.lock().unwrap().answers.push_back((turn, answer));
    }

    /// The words of the request started at `at`, at 0.001 USD.
    fn answer(&self, at: usize, text: &str) {
        self.push(self.turn(at), Ok(written(text, 0.001)));
    }
}

fn written(text: &str, usd: f64) -> Vec<u8> {
    json!({"text": text, "usage": {"cost": usd}})
        .to_string()
        .into_bytes()
}

pub(super) struct Opened {
    pub harness: Harness,
    pub script: Script,
    pub result: Result<VoiceConnection<Mock>, ConnFault>,
}

pub(super) fn open_with(
    reached: Endpoint,
    url: &'static str,
    consent: Consent,
    setup: Setup,
    budget: f64,
) -> Opened {
    let (harness, mock, options) = Harness::new(reached);
    harness.push(json!({"type": "session.created"}));
    harness.push(json!({"type": "session.updated"}));
    let script = Script::default();
    let scribe = Box::new(MockScribe {
        url,
        script: script.clone(),
    });
    let budget = Budget::new(budget);
    let result = VoiceConnection::open_openrouter(mock, scribe, consent, setup, budget, options);
    Opened {
        harness,
        script,
        result,
    }
}

fn router(budget: f64) -> (Harness, Script, VoiceConnection<Mock>) {
    let opened = open_with(
        Endpoint::openrouter(),
        words::URL,
        VOICE_ON,
        setup(),
        budget,
    );
    (opened.harness, opened.script, opened.result.unwrap())
}

/// Some pumps in a row: a request may start in one and its answer be taken in the next.
fn settle(connection: &mut VoiceConnection<Mock>) -> Vec<LiveEvent> {
    let mut events = Vec::new();
    for _ in 0..3 {
        events.extend(connection.pump().unwrap());
    }
    events
}

/// The fault that ends the connection within a few pumps.
fn fault(connection: &mut VoiceConnection<Mock>) -> Option<ConnFault> {
    (0..3).find_map(|_| connection.pump().err())
}

fn say_bytes(connection: &mut VoiceConnection<Mock>, byte: u8) {
    connection.speech_start().unwrap();
    connection.audio(&[byte; 640]).unwrap();
    connection.speech_end().unwrap();
}

/// Reply `n` begins to sentence `n`.
fn reply_begins(harness: &Harness, n: usize) {
    harness.push(json!({"type": "input_audio_buffer.committed", "item_id": format!("i{n}")}));
    harness.push(json!({"type": "response.created", "response": {"id": format!("r{n}")}}));
}

fn call_of(harness: &Harness, n: usize) {
    let mut call = call_event();
    call["response_id"] = json!(format!("r{n}"));
    call["call_id"] = json!(format!("c{n}"));
    harness.push(call);
}

fn done_of(harness: &Harness, n: usize) {
    let mut done = done_event();
    done["response"]["id"] = json!(format!("r{n}"));
    harness.push(done);
}

/// What [`done_event`]'s tokens cost.
const REPLY_USD: f64 = (10.0 * 4.0 + 2.0 * 24.0) / 1e6;

/// What one of these sentences costs when its price is not told: 640 bytes are 20 ms.
fn estimate() -> f64 {
    words::Sentence::new(vec![1; 640], None).estimate()
}

fn assert_spent(connection: &VoiceConnection<Mock>, expected: f64) {
    let spent = connection.budget().spent();
    assert!((spent - expected).abs() < 1e-12, "{spent} not {expected}");
}

/// The results the session gave to calls by itself.
fn refusals(harness: &Harness) -> Vec<(String, String)> {
    let state = harness.state.lock().unwrap();
    let sent = state
        .sent
        .iter()
        .map(|s| serde_json::from_str::<Value>(s).unwrap());
    sent.filter(|v| v["item"]["type"] == "function_call_output")
        .map(|v| {
            let text = |key: &str| v["item"][key].as_str().unwrap().to_owned();
            (text("call_id"), text("output"))
        })
        .collect()
}

fn assert_refused(harness: &Harness, call_id: &str) {
    let refused = refusals(harness);
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0].0, call_id);
    assert!(refused[0].1.starts_with("ignored: "), "{refused:?}");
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

fn assert_unheard(events: &[LiveEvent]) {
    let names = names(events);
    assert!(
        !names.contains(&"call") && !names.contains(&"heard"),
        "{names:?}"
    );
    let no_speech = LiveEvent::Progress(Progress::NoSpeech);
    assert!(
        !events.contains(&no_speech),
        "a failure is no word of silence"
    );
}

/// A sentence whose reply has called and whose request is under way.
fn called(budget: f64) -> (Harness, Script, VoiceConnection<Mock>) {
    let (harness, script, mut connection) = router(budget);
    say(&mut connection);
    reply_begins(&harness, 1);
    call_of(&harness, 1);
    assert_eq!(names(&settle(&mut connection)), ["progress"]);
    assert_eq!(script.started(), 1);
    (harness, script, connection)
}

#[test]
fn a_call_waits_for_the_words_of_its_own_sentence() {
    let (harness, script, mut connection) = called(1.0);
    assert_eq!(
        harness.kinds(),
        [
            "session.update",
            "input_audio_buffer.append",
            "input_audio_buffer.commit",
            "response.create"
        ]
    );
    assert_eq!(script.sound(0), [1u8; 640]);
    assert_spent(&connection, 0.0);

    script.answer(0, "stop");
    let events = settle(&mut connection);
    assert_eq!(names(&events), ["usage", "heard", "call"]);
    let LiveEvent::Usage(usage) = &events[0] else {
        unreachable!()
    };
    assert!(usage.transcription && usage.input_tokens.is_none() && usage.output_tokens.is_none());
    assert_eq!(heard(&events), ["stop"]);
    done_of(&harness, 1);
    assert_eq!(names(&settle(&mut connection)), ["usage", "done"]);
    assert_spent(&connection, 0.001 + REPLY_USD);
    assert!(refusals(&harness).is_empty());
    assert_eq!(script.started(), 1);
}

#[test]
fn a_reply_that_ended_first_ends_its_turn_after_the_words() {
    let (harness, script, mut connection) = called(1.0);
    done_of(&harness, 1);
    assert!(settle(&mut connection).is_empty());
    assert!(connection.next_deadline().is_some());
    script.answer(0, "stop");
    let events = settle(&mut connection);
    assert_eq!(names(&events), ["usage", "heard", "call", "usage", "done"]);
    assert_spent(&connection, 0.001 + REPLY_USD);
}

#[test]
fn words_before_the_reply_let_its_call_through_at_once() {
    let (harness, script, mut connection) = router(1.0);
    say(&mut connection);
    assert!(settle(&mut connection).is_empty());
    script.answer(0, "stop");
    assert_eq!(names(&settle(&mut connection)), ["usage", "heard"]);
    reply_begins(&harness, 1);
    call_of(&harness, 1);
    done_of(&harness, 1);
    assert_eq!(
        names(&settle(&mut connection)),
        ["progress", "call", "usage", "done"]
    );
    assert_spent(&connection, 0.001 + REPLY_USD);
}

#[test]
fn words_with_no_price_are_charged_by_their_length() {
    let (_, script, mut connection) = called(1.0);
    let answer = json!({"text": "stop"}).to_string().into_bytes();
    script.push(script.turn(0), Ok(answer));
    assert_eq!(names(&settle(&mut connection)), ["usage", "heard", "call"]);
    assert_spent(&connection, estimate());
}

#[test]
fn words_that_cannot_be_had_refuse_the_call_and_voice_goes_on() {
    for answer in [
        Err(TransportFault::Failed),
        Err(TransportFault::Refused),
        Err(TransportFault::TooLarge),
        Ok(b"not json".to_vec()),
        Ok(br#"{"text":"stop","text":"stop"}"#.to_vec()),
        Ok(written("stop", -1.0)),
        Ok(written(&"a".repeat(64 * 1024 + 1), 0.001)),
    ] {
        let (harness, script, mut connection) = called(1.0);
        script.push(script.turn(0), answer);
        let mut events = settle(&mut connection);
        done_of(&harness, 1);
        events.extend(settle(&mut connection));
        assert_unheard(&events);
        assert_eq!(names(&events).last(), Some(&"done"));
        assert_refused(&harness, "c1");
        assert_spent(&connection, estimate() + REPLY_USD);

        say(&mut connection);
        settle(&mut connection);
        script.answer(1, "why");
        assert_eq!(heard(&settle(&mut connection)), ["why"]);
    }
}

#[test]
fn words_later_than_the_wait_after_the_reply_decide_nothing() {
    let (harness, script, mut connection) = called(1.0);
    done_of(&harness, 1);
    assert!(settle(&mut connection).is_empty());
    harness.advance(voice::OPENROUTER_WORDS_WAIT);
    let events = settle(&mut connection);
    assert_unheard(&events);
    assert_eq!(names(&events).last(), Some(&"done"));
    assert_refused(&harness, "c1");
    assert!(script.cancels() >= 1 && connection.is_open());
    assert_spent(&connection, estimate() + REPLY_USD);

    script.answer(0, "stop");
    assert!(settle(&mut connection).is_empty());
    harness.advance(words::TIMEOUT);
    assert!(settle(&mut connection).is_empty());
    assert_spent(&connection, estimate() + REPLY_USD);
}

#[test]
fn a_request_past_its_own_time_limit_is_cancelled_and_charged_once() {
    let (harness, script, mut connection) = called(1.0);
    harness.advance(words::TIMEOUT);
    assert_unheard(&settle(&mut connection));
    assert!(script.cancels() >= 1 && connection.is_open());
    assert_spent(&connection, estimate());

    script.answer(0, "stop");
    done_of(&harness, 1);
    let events = settle(&mut connection);
    assert_unheard(&events);
    assert_eq!(names(&events), ["usage", "done"]);
    assert_refused(&harness, "c1");
    assert_spent(&connection, estimate() + REPLY_USD);
}

#[test]
fn a_sentence_without_a_call_waits_for_its_words_too() {
    let (harness, script, mut connection) = router(1.0);
    say(&mut connection);
    reply_begins(&harness, 1);
    done_of(&harness, 1);
    assert_eq!(names(&settle(&mut connection)), ["progress"]);
    script.answer(0, "hello");
    assert_eq!(
        names(&settle(&mut connection)),
        ["usage", "heard", "usage", "done"]
    );
}

#[test]
fn empty_words_say_no_speech_and_refuse_the_call() {
    let (harness, script, mut connection) = called(1.0);
    script.answer(0, "  ");
    let mut events = settle(&mut connection);
    done_of(&harness, 1);
    events.extend(settle(&mut connection));
    assert_eq!(names(&events), ["usage", "progress", "usage", "done"]);
    assert_eq!(events[1], LiveEvent::Progress(Progress::NoSpeech));
    assert_refused(&harness, "c1");
    assert_spent(&connection, 0.001 + REPLY_USD);
}

#[test]
fn transcripts_in_the_session_release_nothing_and_cost_nothing() {
    let (harness, script, mut connection) = called(1.0);
    for kind in ["delta", "completed", "failed"] {
        harness.push(json!({
            "type": format!("conversation.item.input_audio_transcription.{kind}"),
            "item_id": "i1", "delta": "stop", "transcript": "stop",
            "usage": {"type": "duration", "seconds": 60}}));
    }
    assert!(settle(&mut connection).is_empty());
    assert_spent(&connection, 0.0);
    script.answer(0, "why");
    let events = settle(&mut connection);
    assert_eq!(names(&events), ["usage", "heard", "call"]);
    assert_eq!(heard(&events), ["why"], "only the scribe's words count");
}

#[test]
fn answers_of_another_sentence_and_repeated_ones_change_nothing() {
    let (harness, script, mut connection) = called(1.0);
    script.answer(0, "stop");
    done_of(&harness, 1);
    settle(&mut connection);
    let spent = connection.budget().spent();

    say(&mut connection);
    reply_begins(&harness, 2);
    call_of(&harness, 2);
    assert_eq!(names(&settle(&mut connection)), ["progress"]);
    assert_eq!(script.started(), 2);
    assert_ne!(script.turn(0), script.turn(1));
    script.answer(0, "yes");
    assert!(settle(&mut connection).is_empty(), "a stale answer");
    assert_spent(&connection, spent);

    script.answer(1, "why");
    script.answer(1, "yes");
    let events = settle(&mut connection);
    assert_eq!(names(&events), ["usage", "heard", "call"]);
    assert_eq!(heard(&events), ["why"]);
    assert_spent(&connection, spent + 0.001);
}

#[test]
fn two_sentences_are_written_down_one_after_another_and_never_mixed() {
    let (harness, script, mut connection) = router(1.0);
    say_bytes(&mut connection, 1);
    say_bytes(&mut connection, 2);
    reply_begins(&harness, 1);
    reply_begins(&harness, 2);
    call_of(&harness, 2);
    let mut events = settle(&mut connection);
    assert_eq!(script.started(), 1, "one request at a time");
    assert_eq!(script.sound(0), [1u8; 640]);

    script.answer(0, "first");
    done_of(&harness, 1);
    events.extend(settle(&mut connection));
    assert_eq!(heard(&events), ["first"]);
    assert!(
        !names(&events).contains(&"call"),
        "the first words release no call of the second"
    );
    assert_eq!(script.started(), 2);
    assert_eq!(script.sound(1), [2u8; 640]);

    script.answer(1, "second");
    done_of(&harness, 2);
    let events = settle(&mut connection);
    assert_eq!(heard(&events), ["second"]);
    assert!(names(&events).contains(&"call"));
    assert_spent(&connection, 2.0 * (0.001 + REPLY_USD));
}

#[test]
fn a_request_that_never_started_costs_nothing_and_refuses_the_call() {
    let (harness, script, mut connection) = router(1.0);
    script.0.lock().unwrap().refuse = true;
    say(&mut connection);
    reply_begins(&harness, 1);
    call_of(&harness, 1);
    done_of(&harness, 1);
    let events = settle(&mut connection);
    assert_unheard(&events);
    assert_eq!(names(&events).last(), Some(&"done"));
    assert_refused(&harness, "c1");
    assert_eq!(script.started(), 0);
    assert_spent(&connection, REPLY_USD);
}

#[test]
fn stop_charges_a_request_under_way_once() {
    let (harness, script, mut connection) = called(1.0);
    let events = connection.stop();
    assert_eq!(names(&events).last(), Some(&"closed"));
    assert_unheard(&events);
    assert!(connection.stop().is_empty());
    assert!(script.cancels() >= 1 && harness.closed());
    assert_spent(&connection, estimate());
    script.answer(0, "stop");
    assert_eq!(connection.pump().err(), Some(ConnFault::Closed));
    assert_spent(&connection, estimate());

    let (_, script, mut connection) = router(1.0);
    say(&mut connection);
    connection.stop();
    assert_eq!(script.started(), 0);
    assert_spent(&connection, 0.0);
}

#[test]
fn cancellation_and_a_provider_error_charge_a_request_under_way_once() {
    let (harness, script, mut connection) = called(1.0);
    harness.cancel.cancel();
    assert_eq!(fault(&mut connection), Some(ConnFault::Cancelled));
    assert!(script.cancels() >= 1 && harness.closed());
    connection.stop();
    assert_spent(&connection, estimate());

    let (harness, script, mut connection) = called(1.0);
    harness.push(json!({"type": "error", "error": {"message": "private detail"}}));
    let failed = fault(&mut connection);
    assert_eq!(failed, Some(ConnFault::Voice(voice::Fault::Provider)));
    assert!(!format!("{failed:?}").contains("private"));
    assert!(script.cancels() >= 1 && harness.closed());
    connection.stop();
    assert_spent(&connection, estimate());
}

#[test]
fn a_reply_past_the_cap_charges_the_next_sentences_request_once() {
    let (harness, script, mut connection) = called(0.02);
    script.answer(0, "stop");
    settle(&mut connection);
    say(&mut connection);
    settle(&mut connection);
    assert_eq!(script.started(), 2);
    harness.push(json!({"type": "response.done", "response": {"id": "r1",
                        "usage": {"input_tokens": 10_000, "output_tokens": 0}}}));
    assert_eq!(fault(&mut connection), Some(ConnFault::Capped));
    assert!(script.cancels() >= 1 && harness.closed());
    connection.stop();
    assert_spent(&connection, 0.001 + 0.04 + estimate());
}

#[test]
fn words_past_the_cap_drop_the_call_and_send_nothing_more() {
    let (harness, script, mut connection) = called(0.01);
    let sent = harness.kinds();
    script.push(script.turn(0), Ok(written("stop", 0.5)));
    assert_eq!(fault(&mut connection), Some(ConnFault::Capped));
    assert!(harness.closed() && connection.budget().exhausted());
    assert_eq!(harness.kinds(), sent);
    assert_eq!(connection.speech_start().err(), Some(ConnFault::Closed));
    assert_spent(&connection, 0.5);
}

#[test]
fn a_reply_of_unknown_cost_is_counted_beside_its_words() {
    let (harness, script, mut connection) = called(1.0);
    script.answer(0, "stop");
    harness.push(json!({"type": "response.done", "response": {"id": "r1"}}));
    let events = settle(&mut connection);
    assert_eq!(names(&events).last(), Some(&"done"));
    assert_spent(&connection, 0.001 + 0.05);
}

#[test]
fn openrouter_and_the_other_services_never_share_a_connection() {
    for reached in [Endpoint::openai(), Endpoint::gemini(), qwen_endpoint()] {
        let opened = open_with(reached, words::URL, VOICE_ON, setup(), 1.0);
        assert_eq!(opened.result.err(), Some(ConnFault::WrongEndpoint));
        assert!(opened.harness.kinds().is_empty() && opened.harness.closed());
        assert_eq!(opened.script.started(), 0);
    }
    let (harness, mock, options) = Harness::new(Endpoint::openrouter());
    let fault = VoiceConnection::open(mock, VOICE_ON, setup(), Budget::new(1.0), options).err();
    assert_eq!(fault, Some(ConnFault::WrongEndpoint));
    assert!(harness.kinds().is_empty() && harness.closed());

    for expected in [Endpoint::openrouter(), qwen_endpoint()] {
        let (harness, opened) = open_qwen(Endpoint::openrouter(), &expected, VOICE_ON, 1.0);
        assert_eq!(opened.err(), Some(ConnFault::WrongEndpoint));
        assert!(harness.kinds().is_empty() && harness.closed());
    }

    let (harness, mock, options) = Harness::new(Endpoint::openrouter());
    let budget = Budget::new(1.0);
    let fault = VoiceConnection::open_gemini(mock, VOICE_ON, setup(), budget, options).err();
    assert_eq!(fault, Some(ConnFault::WrongEndpoint));
    assert!(harness.kinds().is_empty() && harness.closed());

    for provider in [Provider::OpenAi, Provider::Qwen(Region::CnBeijing)] {
        let (harness, mock, options) = Harness::new(Endpoint::openrouter());
        let fault = BrainConnection::open(mock, provider, "x", &[], options).err();
        assert_eq!(fault, Some(ConnFault::WrongEndpoint), "no task model");
        assert!(harness.kinds().is_empty() && harness.closed());
    }
}

#[test]
fn a_scribe_that_writes_elsewhere_is_refused() {
    for url in [
        "",
        "https://openrouter.ai/api/v1/audio/transcriptions/",
        "http://openrouter.ai/api/v1/audio/transcriptions",
        "https://example.com/api/v1/audio/transcriptions",
    ] {
        let opened = open_with(Endpoint::openrouter(), url, VOICE_ON, setup(), 1.0);
        assert_eq!(opened.result.err(), Some(ConnFault::WrongEndpoint));
        assert!(opened.harness.kinds().is_empty() && opened.harness.closed());
    }
}

#[test]
fn no_consent_a_shared_screen_without_a_task_or_no_budget_sends_nothing() {
    let shared = Consent {
        cloud_voice: true,
        screen: true,
    };
    let task = || Setup {
        task: Some(TaskView::default()),
        ..setup()
    };
    let no_consent = ConnFault::Voice(voice::Fault::NoConsent);
    let audio_only = ConnFault::Voice(voice::Fault::AudioOnly);
    for (consent, setup, budget, expected) in [
        (Consent::default(), setup(), 1.0, no_consent),
        (Consent::default(), task(), 1.0, no_consent),
        (shared, setup(), 1.0, audio_only),
        (shared, task(), 0.0, ConnFault::Capped),
    ] {
        let opened = open_with(Endpoint::openrouter(), words::URL, consent, setup, budget);
        assert_eq!(opened.result.err(), Some(expected));
        assert!(opened.harness.kinds().is_empty() && opened.harness.closed());
        assert_eq!(opened.script.started(), 0);
    }
}

#[test]
fn openrouter_with_no_task_is_told_nothing_but_speech() {
    let (harness, _, mut connection) = router(1.0);
    connection.set_task(Some(TaskView {
        running: true,
        question: Some("allow?".into()),
        ..TaskView::default()
    }));
    assert!(connection.context("saved text").unwrap().is_empty());
    assert!(connection.note("status").unwrap().is_empty());
    connection.speech_start().unwrap();
    connection.audio(&[1u8; 640]).unwrap();
    assert!(connection.frame(&[0xFF, 0xD8, 0xFF]).unwrap().is_empty());
    connection.speech_end().unwrap();
    assert_eq!(
        harness.kinds(),
        [
            "session.update",
            "input_audio_buffer.append",
            "input_audio_buffer.commit",
            "response.create"
        ]
    );
}

#[test]
fn openrouter_is_renewed_before_its_own_time_limit() {
    let (harness, _, connection) = router(1.0);
    assert_eq!(voice::OPENROUTER_RENEW_AFTER, Duration::from_secs(25 * 60));
    let last = Duration::from_secs(1);
    harness.advance(voice::OPENROUTER_RENEW_AFTER - last);
    assert!(!connection.renew_due());
    harness.advance(last);
    assert!(connection.renew_due());
}

#[test]
fn the_endpoint_is_exact_goes_only_to_openai_and_carries_no_key() {
    let endpoint = Endpoint::openrouter();
    assert_eq!(endpoint.service(), Service::OpenRouter);
    assert_eq!(endpoint.host(), "openrouter.ai");
    assert_eq!(
        endpoint.path(),
        "/api/alpha/realtime?model=openai/gpt-realtime-2.1&provider=%7B%22only%22%3A%20%5B%22openai%22%5D%7D"
    );
    assert_eq!(
        voice::OPENROUTER_URL,
        format!("wss://{}{}", endpoint.host(), endpoint.path())
    );

    let (harness, script, _connection) = called(1.0);
    let body = script.body(0);
    assert_eq!(body["provider"], json!({"only": ["openai"]}));
    assert_eq!(body["model"], words::MODEL);
    let mut texts = harness.state.lock().unwrap().sent.clone();
    texts.push(body.to_string());
    texts.push(endpoint.path().to_owned());
    texts.push(format!("{endpoint:?}"));
    for text in texts {
        for private in ["Bearer", "Authorization", voice::OPENROUTER_KEY_VARIABLE] {
            assert!(!text.contains(private));
        }
    }
}
