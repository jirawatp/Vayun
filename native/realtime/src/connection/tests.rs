//! The owners against an in-memory transport: no network, no device, no key.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use serde_json::json;

use super::*;
use crate::port::{intent_tool, Progress};

mod bell;
mod openrouter;
mod task;

#[derive(Default)]
struct State {
    incoming: VecDeque<Result<Option<String>, TransportFault>>,
    sent: Vec<String>,
    closed: bool,
    before_last_frame: Option<Box<dyn FnOnce() + Send>>,
}

struct Mock {
    endpoint: Endpoint,
    state: Arc<Mutex<State>>,
}

impl Transport for Mock {
    fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    fn send(&mut self, text: &str, _: Instant) -> Result<(), TransportFault> {
        let mut state = self.state.lock().unwrap();
        if state.closed {
            return Err(TransportFault::Closed);
        }
        state.sent.push(text.to_owned());
        Ok(())
    }

    fn recv(&mut self, _: Instant) -> Result<Option<String>, TransportFault> {
        let mut state = self.state.lock().unwrap();
        if state.closed {
            return Err(TransportFault::Closed);
        }
        if state.incoming.len() == 1 {
            if let Some(interrupt) = state.before_last_frame.take() {
                interrupt();
            }
        }
        state.incoming.pop_front().unwrap_or(Ok(None))
    }

    fn close(&mut self) {
        self.state.lock().unwrap().closed = true;
    }
}

struct Harness {
    state: Arc<Mutex<State>>,
    clock: Arc<Mutex<Instant>>,
    cancel: Cancel,
}

impl Harness {
    fn new(endpoint: Endpoint) -> (Self, Mock, Options) {
        let state = Arc::new(Mutex::new(State::default()));
        let clock = Arc::new(Mutex::new(Instant::now()));
        let cancel = Cancel::default();
        let tick = clock.clone();
        let options = Options {
            limits: Limits::default(),
            cancel: cancel.clone(),
            // Every reading moves time on a little, so a wait with nothing to read ends.
            clock: Box::new(move || {
                let mut now = tick.lock().unwrap();
                *now += Duration::from_millis(10);
                *now
            }),
        };
        let mock = Mock {
            endpoint,
            state: state.clone(),
        };
        (
            Self {
                state,
                clock,
                cancel,
            },
            mock,
            options,
        )
    }

    fn push(&self, event: Value) {
        self.state
            .lock()
            .unwrap()
            .incoming
            .push_back(Ok(Some(event.to_string())));
    }

    fn push_raw(&self, text: &str) {
        self.state
            .lock()
            .unwrap()
            .incoming
            .push_back(Ok(Some(text.to_owned())));
    }

    fn kinds(&self) -> Vec<String> {
        let state = self.state.lock().unwrap();
        state
            .sent
            .iter()
            .map(|s| {
                serde_json::from_str::<Value>(s).unwrap()["type"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }

    fn closed(&self) -> bool {
        self.state.lock().unwrap().closed
    }

    fn advance(&self, by: Duration) {
        *self.clock.lock().unwrap() += by;
    }

    fn interrupt_last_receive(&self, cancel: bool) {
        let clock = self.clock.clone();
        let token = self.cancel.clone();
        self.state.lock().unwrap().before_last_frame = Some(Box::new(move || {
            if cancel {
                token.cancel();
            } else {
                *clock.lock().unwrap() += Duration::from_secs(600);
            }
        }));
    }
}

fn setup() -> Setup {
    Setup {
        instructions: "PROMPT".into(),
        tools: vec![intent_tool()],
        language_prompt: None,
        task: None,
    }
}

const VOICE_ON: Consent = Consent {
    cloud_voice: true,
    screen: false,
};

fn voice(budget: f64) -> (Harness, VoiceConnection<Mock>) {
    let (harness, mock, options) = Harness::new(Endpoint::openai());
    harness.push(json!({"type": "session.created"}));
    harness.push(json!({"type": "session.updated"}));
    let connection =
        VoiceConnection::open(mock, VOICE_ON, setup(), Budget::new(budget), options).unwrap();
    (harness, connection)
}

fn say(connection: &mut VoiceConnection<Mock>) {
    connection.speech_start().unwrap();
    connection.audio(&[1u8; 640]).unwrap();
    connection.speech_end().unwrap();
}

fn name(event: &LiveEvent) -> &'static str {
    match event {
        LiveEvent::Heard { .. } => "heard",
        LiveEvent::Said(_) => "said",
        LiveEvent::Audio(_) => "audio",
        LiveEvent::Call(_) => "call",
        LiveEvent::TurnDone => "done",
        LiveEvent::Usage(_) => "usage",
        LiveEvent::GoingAway => "going",
        LiveEvent::Closed(_) => "closed",
        LiveEvent::Progress(_) => "progress",
    }
}

fn names(events: &[LiveEvent]) -> Vec<&'static str> {
    events.iter().map(name).collect()
}

fn call_event() -> Value {
    json!({"type": "response.function_call_arguments.done", "response_id": "r1", "call_id": "c1",
           "name": "intent", "arguments": r#"{"kind":"stop","evidence":"stop"}"#})
}

fn done_event() -> Value {
    json!({"type": "response.done", "response": {"id": "r1", "usage": {"input_tokens": 10, "output_tokens": 2}}})
}

#[test]
fn a_voice_session_is_set_up_before_anything_else_is_sent() {
    let (harness, connection) = voice(1.0);
    assert_eq!(harness.kinds(), ["session.update"]);
    assert!(connection.is_open() && !connection.renew_due());
}

#[test]
fn no_consent_a_wrong_endpoint_or_a_spent_budget_sends_nothing_and_closes() {
    let (harness, mock, options) = Harness::new(Endpoint::openai());
    let off = Consent::default();
    let fault = VoiceConnection::open(mock, off, setup(), Budget::new(1.0), options).err();
    assert_eq!(fault, Some(ConnFault::Voice(voice::Fault::NoConsent)));
    assert!(harness.kinds().is_empty() && harness.closed());

    let qwen = Endpoint::qwen(Region::CnBeijing, "ws-1a").unwrap();
    let (harness, mock, options) = Harness::new(qwen);
    let fault = VoiceConnection::open(mock, VOICE_ON, setup(), Budget::new(1.0), options).err();
    assert_eq!(fault, Some(ConnFault::WrongEndpoint));
    assert!(harness.kinds().is_empty() && harness.closed());

    let (harness, mock, options) = Harness::new(Endpoint::openai());
    let fault = VoiceConnection::open(mock, VOICE_ON, setup(), Budget::new(0.0), options).err();
    assert_eq!(fault, Some(ConnFault::Capped));
    assert!(harness.kinds().is_empty() && harness.closed());
}

#[test]
fn a_refused_or_silent_setup_closes_without_retrying() {
    let (harness, mock, options) = Harness::new(Endpoint::openai());
    harness.push(
        json!({"type": "error", "error": {"type": "invalid_request_error", "message": "secret"}}),
    );
    let fault = VoiceConnection::open(mock, VOICE_ON, setup(), Budget::new(1.0), options).err();
    assert_eq!(fault, Some(ConnFault::Setup(SetupFault::Refused)));
    assert_eq!(
        harness.kinds(),
        ["session.update"],
        "sent once, never again"
    );
    assert!(harness.closed());

    let (harness, mock, options) = Harness::new(Endpoint::openai());
    let fault = VoiceConnection::open(mock, VOICE_ON, setup(), Budget::new(1.0), options).err();
    assert_eq!(fault, Some(ConnFault::SetupTimedOut));
    assert_eq!(harness.kinds(), ["session.update"]);
    assert!(harness.closed());
}

#[test]
fn a_spoken_turn_goes_up_and_comes_back_as_typed_events() {
    let (harness, mut connection) = voice(1.0);
    say(&mut connection);
    assert_eq!(
        harness.kinds(),
        [
            "session.update",
            "input_audio_buffer.append",
            "input_audio_buffer.commit",
            "response.create"
        ]
    );
    harness.push(json!({"type": "input_audio_buffer.committed", "item_id": "i1"}));
    harness.push(json!({"type": "response.created", "response": {"id": "r1"}}));
    harness.push(call_event());
    harness.push(
        json!({"type": "conversation.item.input_audio_transcription.completed", "item_id": "i1",
                        "transcript": "stop"}),
    );
    harness.push(done_event());
    let events = connection.pump().unwrap();
    assert_eq!(
        names(&events),
        ["progress", "heard", "call", "usage", "done"]
    );
    assert_eq!(events[0], LiveEvent::Progress(Progress::Committed));
    let LiveEvent::Call(call) = &events[2] else {
        unreachable!()
    };
    assert_eq!(
        call.name, "intent",
        "passed on for the caller's gate, never run"
    );
    let expected = (10.0 * 4.0 + 2.0 * 24.0) / 1e6;
    assert!((connection.budget().spent() - expected).abs() < 1e-12);
    assert_eq!(harness.kinds().len(), 4, "a call sends nothing by itself");

    connection.tool_result("c1", "stopped").unwrap();
    assert_eq!(harness.kinds().last().unwrap(), "conversation.item.create");
    let stopped = connection.stop();
    assert_eq!(names(&stopped), ["closed"]);
    assert!(harness.closed() && !connection.is_open());
    assert_eq!(connection.speech_start().err(), Some(ConnFault::Closed));
}

#[test]
fn a_call_waiting_for_words_is_released_by_the_timer_without_them() {
    let (harness, mut connection) = voice(1.0);
    say(&mut connection);
    harness.push(json!({"type": "input_audio_buffer.committed", "item_id": "i1"}));
    harness.push(json!({"type": "response.created", "response": {"id": "r1"}}));
    harness.push(call_event());
    harness.push(done_event());
    let events = connection.pump().unwrap();
    assert_eq!(names(&events), ["progress"], "the call waits for the words");
    assert!(connection.next_deadline().is_some());
    assert!(connection.pump().unwrap().is_empty(), "not yet due");
    harness.advance(voice::WORDS_WAIT);
    let events = connection.pump().unwrap();
    assert_eq!(names(&events), ["call", "usage", "done"]);
    assert!(connection.next_deadline().is_none());
}

#[test]
fn a_reply_past_the_cap_fails_closed_and_drops_its_call() {
    let (harness, mut connection) = voice(0.000_01);
    say(&mut connection);
    harness.push(json!({"type": "input_audio_buffer.committed", "item_id": "i1"}));
    harness.push(json!({"type": "response.created", "response": {"id": "r1"}}));
    harness.push(
        json!({"type": "conversation.item.input_audio_transcription.completed", "item_id": "i1",
                        "transcript": "stop"}),
    );
    harness.push(done_event());
    assert_eq!(connection.pump().err(), Some(ConnFault::Capped));
    assert!(harness.closed() && connection.budget().exhausted());
    assert_eq!(connection.speech_start().err(), Some(ConnFault::Closed));
}

#[test]
fn guard_voice_continuation_is_not_sent_after_the_same_event_spends_the_budget() {
    let (harness, mut connection) = voice(0.000_01);
    say(&mut connection);
    harness.push(json!({"type": "input_audio_buffer.committed", "item_id": "i1"}));
    harness.push(json!({"type": "response.created", "response": {"id": "r1"}}));
    harness.push(call_event());
    harness.push(
        json!({"type": "conversation.item.input_audio_transcription.completed", "item_id": "i1",
                        "transcript": "stop"}),
    );
    assert_eq!(
        names(&connection.pump().unwrap()),
        ["progress", "heard", "call"]
    );
    connection.respond("c1", "stopped").unwrap();
    let sent = harness.kinds();
    assert_eq!(sent.last().unwrap(), "conversation.item.create");
    harness.push(done_event());
    assert_eq!(connection.pump().err(), Some(ConnFault::Capped));
    assert!(connection.budget().exhausted() && harness.closed());
    assert_eq!(
        harness.kinds(),
        sent,
        "no deferred response.create may escape"
    );
}

#[test]
fn cancellation_stops_before_the_next_frame_is_sent() {
    let (harness, mut connection) = voice(1.0);
    connection.speech_start().unwrap();
    harness.cancel.cancel();
    assert_eq!(
        connection.audio(&[1u8; 640]).err(),
        Some(ConnFault::Cancelled)
    );
    assert_eq!(harness.kinds(), ["session.update"]);
    assert!(harness.closed());
}

#[test]
fn untrusted_frames_that_are_not_one_strict_event_close_the_connection() {
    for raw in [
        "not json".to_owned(),
        r#"{"type":"a","type":"b"}"#.to_owned(),
        r#"["type"]"#.to_owned(),
        r#"{"type":""}"#.to_owned(),
        r#"{"type":"bad type"}"#.to_owned(),
        format!(r#"{{"type":"x","pad":"{}"}}"#, "a".repeat(MAX_FRAME)),
    ] {
        let (harness, mut connection) = voice(1.0);
        harness.push_raw(&raw);
        let fault = connection.pump().unwrap_err();
        assert!(
            matches!(fault, ConnFault::Malformed | ConnFault::TooLarge),
            "{fault:?}"
        );
        assert!(harness.closed());
    }
    let (harness, mut connection) = voice(1.0);
    harness
        .state
        .lock()
        .unwrap()
        .incoming
        .push_back(Err(TransportFault::NotText));
    assert_eq!(
        connection.pump().err(),
        Some(ConnFault::Transport(TransportFault::NotText))
    );
    assert_eq!(
        ConnFault::Transport(TransportFault::NotText).reason(),
        CloseReason::Transport
    );
}

#[test]
fn a_provider_error_closes_and_keeps_no_text() {
    let (harness, mut connection) = voice(1.0);
    say(&mut connection);
    harness.push(json!({"type": "error", "error": {"message": "private detail"}}));
    let fault = connection.pump().unwrap_err();
    assert_eq!(fault, ConnFault::Voice(voice::Fault::Provider));
    assert!(!format!("{fault:?}").contains("private"));
    assert!(harness.closed());
}

#[test]
fn small_refusals_send_nothing_and_keep_the_session() {
    let (harness, mut connection) = voice(1.0);
    connection.speech_start().unwrap();
    assert_eq!(
        connection.speech_end().err(),
        Some(ConnFault::Voice(voice::Fault::NoSpeech))
    );
    assert_eq!(
        connection.audio(&[0u8; 64_000]).err(),
        Some(ConnFault::Voice(voice::Fault::TooLarge))
    );
    assert_eq!(
        connection.note(&"a".repeat(MAX_NOTE + 1)).err(),
        Some(ConnFault::TooLarge)
    );
    assert!(
        connection.frame(&[0xFF, 0xD8, 0xFF]).unwrap().is_empty(),
        "no screen consent: no picture"
    );
    assert_eq!(harness.kinds(), ["session.update"]);
    assert!(connection.is_open());
}

fn gemini_voice(budget: f64) -> (Harness, VoiceConnection<Mock>) {
    let (harness, mock, options) = Harness::new(Endpoint::gemini());
    harness.push(json!({"setupComplete": {}}));
    let budget = Budget::new(budget);
    let opened = VoiceConnection::open_gemini(mock, VOICE_ON, setup(), budget, options);
    (harness, opened.unwrap())
}

/// Gemini's messages have no type: the name of each one's only field, or of the realtime input in it.
fn gemini_sent(harness: &Harness) -> Vec<String> {
    let state = harness.state.lock().unwrap();
    let only = |value: &Value| value.as_object().unwrap().keys().next().unwrap().clone();
    let messages = state.sent.iter().map(|text| {
        let message: Value = serde_json::from_str(text).unwrap();
        match only(&message).as_str() {
            "realtimeInput" => only(&message["realtimeInput"]),
            name => name.to_owned(),
        }
    });
    messages.collect()
}

fn gemini_done() -> Value {
    json!({"serverContent": {"turnComplete": true},
           "usageMetadata": {"promptTokenCount": 10, "responseTokenCount": 2}})
}

#[test]
fn a_gemini_question_goes_up_and_only_its_owed_reply_comes_back_as_audio() {
    let (harness, mut connection) = gemini_voice(1.0);
    assert_eq!(gemini_sent(&harness), ["setup"]);
    say(&mut connection);
    let said = ["setup", "activityStart", "audio", "activityEnd"];
    assert_eq!(gemini_sent(&harness), said);
    harness.push(json!({"voiceActivity": {"type": "ACTIVITY_START"}}));
    harness.push(json!({"serverContent": {"inputTranscription": {"text": "why"}}}));
    harness.push(json!({"toolCall": {"functionCalls": [
        {"id": "c1", "name": "intent", "args": {"kind": "question", "evidence": "why"}}]}}));
    let events = connection.pump().unwrap();
    assert_eq!(names(&events), ["progress", "heard", "call"]);
    connection.respond("c1", "answer it").unwrap();
    assert_eq!(gemini_sent(&harness).last().unwrap(), "toolResponse");
    harness.push(gemini_done());
    harness.push(json!({"serverContent": {"modelTurn": {"parts": [
        {"inlineData": {"mimeType": "audio/pcm;rate=24000", "data": "AQACAA=="}}]}}}));
    harness.push(gemini_done());
    let events = connection.pump().unwrap();
    assert_eq!(names(&events), ["usage", "done", "audio", "usage", "done"]);
    assert_eq!(events[2], LiveEvent::Audio(vec![1, 0, 2, 0]));
    let expected = 2.0 * (10.0 * 3.0 + 2.0 * 12.0) / 1e6;
    assert!((connection.budget().spent() - expected).abs() < 1e-12);
    assert!(connection.keep_alive_after() < voice::KEEP_ALIVE);
}

#[test]
fn only_gemini_reads_out_a_text_of_this_computer_and_never_past_the_budget() {
    let (harness, mut connection) = gemini_voice(1.0);
    connection.say("Read this question").unwrap();
    let said = ["setup", "activityStart", "text", "activityEnd"];
    assert_eq!(gemini_sent(&harness), said);
    let long = "a".repeat(MAX_SAID + 1);
    assert_eq!(connection.say(&long), Err(ConnFault::TooLarge));
    connection.budget.charge(1.0);
    assert_eq!(connection.say("Read this"), Err(ConnFault::Capped));
    assert_eq!(gemini_sent(&harness), said);
    let (harness, mut other) = voice(1.0);
    let before = harness.state.lock().unwrap().sent.len();
    assert_eq!(other.say("Read this"), Ok(Vec::new()));
    assert_eq!(harness.state.lock().unwrap().sent.len(), before);
}

#[test]
fn gemini_and_the_other_services_never_share_a_connection() {
    for reached in [Endpoint::openai(), qwen_endpoint()] {
        let (harness, mock, options) = Harness::new(reached);
        let budget = Budget::new(1.0);
        let fault = VoiceConnection::open_gemini(mock, VOICE_ON, setup(), budget, options).err();
        assert_eq!(fault, Some(ConnFault::WrongEndpoint));
        assert!(harness.closed() && gemini_sent(&harness).is_empty());
    }
    let (harness, mock, options) = Harness::new(Endpoint::gemini());
    let fault = VoiceConnection::open(mock, VOICE_ON, setup(), Budget::new(1.0), options).err();
    assert_eq!(fault, Some(ConnFault::WrongEndpoint));
    assert!(harness.closed() && gemini_sent(&harness).is_empty());
    let (_, opened) = open_qwen(Endpoint::gemini(), &Endpoint::gemini(), VOICE_ON, 1.0);
    assert_eq!(opened.err(), Some(ConnFault::WrongEndpoint));
    let (_, mock, options) = Harness::new(Endpoint::gemini());
    let fault = BrainConnection::open(mock, Provider::OpenAi, "x", &[], options).err();
    assert_eq!(fault, Some(ConnFault::WrongEndpoint), "no task model");
    let endpoint = Endpoint::gemini();
    assert_eq!(endpoint.host(), "generativelanguage.googleapis.com");
    assert!(!endpoint.path().contains(['?', '=']), "no key in it");
}

#[test]
fn gemini_with_no_task_is_told_nothing_but_speech() {
    let (harness, mut connection) = gemini_voice(1.0);
    connection.set_task(Some(TaskView {
        running: true,
        question: Some("allow?".into()),
        ..TaskView::default()
    }));
    connection.speech_start().unwrap();
    connection.audio(&[1; 640]).unwrap();
    assert!(connection.context("saved text").unwrap().is_empty());
    assert!(connection.note("status").unwrap().is_empty());
    let picture = connection.frame(&[0xFF, 0xD8, 0xFF]).unwrap();
    assert!(picture.is_empty());
    let sent = gemini_sent(&harness);
    assert_eq!(sent, ["setup", "activityStart", "audio"]);
    for consent in [
        Consent::default(),
        Consent {
            cloud_voice: true,
            screen: true,
        },
    ] {
        let (harness, mock, options) = Harness::new(Endpoint::gemini());
        let budget = Budget::new(1.0);
        assert!(VoiceConnection::open_gemini(mock, consent, setup(), budget, options).is_err());
        assert!(harness.closed() && gemini_sent(&harness).is_empty());
    }
}

#[test]
fn gemini_stops_at_the_cap_on_cancellation_and_on_frames_that_are_not_strict_objects() {
    let (harness, mut connection) = gemini_voice(0.000_01);
    say(&mut connection);
    harness.push(gemini_done());
    assert_eq!(connection.pump().err(), Some(ConnFault::Capped));
    assert!(harness.closed() && connection.budget().exhausted());

    let (harness, mut connection) = gemini_voice(1.0);
    connection.speech_start().unwrap();
    harness.cancel.cancel();
    let fault = connection.audio(&[1; 640]).err();
    assert_eq!(fault, Some(ConnFault::Cancelled));
    assert_eq!(gemini_sent(&harness), ["setup", "activityStart"]);

    let large = format!(r#"{{"pad":"{}"}}"#, "a".repeat(MAX_FRAME));
    for raw in ["no", "[1]", "7", r#"{"goAway":{},"goAway":{}}"#, &large] {
        let (harness, mut connection) = gemini_voice(1.0);
        harness.push_raw(raw);
        let fault = connection.pump().unwrap_err();
        assert!(matches!(fault, ConnFault::Malformed | ConnFault::TooLarge));
        assert!(harness.closed());
    }
}

#[test]
fn a_gemini_noise_ends_by_its_timer_and_go_away_asks_for_a_new_connection() {
    let (harness, mut connection) = gemini_voice(1.0);
    say(&mut connection);
    assert!(connection.pump().unwrap().is_empty());
    harness.advance(voice::gemini::UNHEARD_WAIT);
    let events = connection.pump().unwrap();
    assert_eq!(names(&events), ["progress", "usage", "done"]);
    assert_eq!(events[0], LiveEvent::Progress(Progress::NoSpeech));
    assert!(connection.next_deadline().is_none() && !connection.renew_due());
    harness.push(json!({"goAway": {"timeLeft": "50s"}}));
    assert_eq!(names(&connection.pump().unwrap()), ["going"]);
    assert!(connection.renew_due());
}

/// `test_live_gemini.py`: 1007 is a value the setup may not have, such as a language code. A refused key (1008) or a
/// server error is none of that. The transport tells them apart.
#[test]
fn a_connection_closed_on_the_setup_says_whether_the_settings_were_refused() {
    for (closed, told) in [
        (
            TransportFault::BadValue,
            ConnFault::Setup(SetupFault::Refused),
        ),
        (
            TransportFault::Refused,
            ConnFault::Transport(TransportFault::Refused),
        ),
        (
            TransportFault::Closed,
            ConnFault::Transport(TransportFault::Closed),
        ),
    ] {
        let (harness, mock, options) = Harness::new(Endpoint::gemini());
        harness
            .state
            .lock()
            .unwrap()
            .incoming
            .push_back(Err(closed));
        let budget = Budget::new(1.0);
        let fault = VoiceConnection::open_gemini(mock, VOICE_ON, setup(), budget, options).err();
        assert_eq!(fault, Some(told));
        assert!(harness.closed());
    }
    // Later it is about something else that was sent, and no setup is to blame.
    let (harness, mut connection) = gemini_voice(1.0);
    let closed = Err(TransportFault::BadValue);
    harness.state.lock().unwrap().incoming.push_back(closed);
    let fault = connection.pump().err();
    assert_eq!(fault, Some(ConnFault::Transport(TransportFault::BadValue)));
}

#[test]
fn a_gemini_setup_that_is_refused_or_silent_is_not_retried() {
    let (harness, mock, options) = Harness::new(Endpoint::gemini());
    let refused = Err(TransportFault::Refused);
    harness.state.lock().unwrap().incoming.push_back(refused);
    let budget = Budget::new(1.0);
    let fault = VoiceConnection::open_gemini(mock, VOICE_ON, setup(), budget, options).err();
    let refused = ConnFault::Transport(TransportFault::Refused);
    assert_eq!(fault, Some(refused));
    assert_eq!(gemini_sent(&harness), ["setup"]);

    let (harness, mock, options) = Harness::new(Endpoint::gemini());
    harness.push(json!({"type": "session.updated"}));
    let budget = Budget::new(1.0);
    let fault = VoiceConnection::open_gemini(mock, VOICE_ON, setup(), budget, options).err();
    assert_eq!(fault, Some(ConnFault::SetupTimedOut));
    assert!(harness.closed());
}

fn open_qwen(
    reached: Endpoint,
    expected: &Endpoint,
    consent: Consent,
    budget: f64,
) -> (Harness, Result<VoiceConnection<Mock>, ConnFault>) {
    let (harness, mock, options) = Harness::new(reached);
    harness.push(json!({"type": "session.created"}));
    harness.push(json!({"type": "session.updated"}));
    let budget = Budget::new(budget);
    let opened = VoiceConnection::open_qwen(mock, expected, consent, setup(), budget, options);
    (harness, opened)
}

fn qwen_voice(budget: f64) -> (Harness, VoiceConnection<Mock>) {
    let (harness, opened) = open_qwen(qwen_endpoint(), &qwen_endpoint(), VOICE_ON, budget);
    (harness, opened.unwrap())
}

/// The sentence is heard and its call passed on; its reply has not ended.
fn qwen_call(harness: &Harness, connection: &mut VoiceConnection<Mock>) {
    say(connection);
    harness.push(json!({"type": "input_audio_buffer.committed", "item_id": "i1"}));
    harness.push(json!({"type": "response.created", "response": {"id": "r1"}}));
    harness.push(call_event());
    harness.push(
        json!({"type": "conversation.item.input_audio_transcription.completed", "item_id": "i1",
                        "transcript": "stop"}),
    );
    let events = connection.pump().unwrap();
    assert_eq!(names(&events), ["progress", "heard", "call"]);
}

#[test]
fn qwen_voice_opens_only_on_exactly_the_workspace_expected() {
    let (harness, opened) = open_qwen(qwen_endpoint(), &qwen_endpoint(), VOICE_ON, 1.0);
    assert!(opened.unwrap().is_open());
    assert_eq!(harness.kinds(), ["session.update"]);

    let other_workspace = Endpoint::qwen(Region::CnBeijing, "ws-2b").unwrap();
    let other_region = Endpoint::qwen(Region::ApSoutheast1, "ws-1a").unwrap();
    for (reached, expected) in [
        (other_workspace, qwen_endpoint()),
        (other_region, qwen_endpoint()),
        (Endpoint::openai(), qwen_endpoint()),
        (qwen_endpoint(), Endpoint::openai()),
        (Endpoint::openai(), Endpoint::openai()),
    ] {
        let (harness, opened) = open_qwen(reached, &expected, VOICE_ON, 1.0);
        assert_eq!(opened.err(), Some(ConnFault::WrongEndpoint));
        assert!(harness.kinds().is_empty() && harness.closed());
    }
}

#[test]
fn qwen_voice_sends_nothing_without_consent_a_budget_or_a_task_to_share_the_screen_of() {
    let shared = Consent {
        cloud_voice: true,
        screen: true,
    };
    for (consent, budget, fault) in [
        (
            Consent::default(),
            1.0,
            ConnFault::Voice(voice::Fault::NoConsent),
        ),
        (shared, 1.0, ConnFault::Voice(voice::Fault::AudioOnly)),
        (VOICE_ON, 0.0, ConnFault::Capped),
    ] {
        let (harness, opened) = open_qwen(qwen_endpoint(), &qwen_endpoint(), consent, budget);
        assert_eq!(opened.err(), Some(fault));
        assert!(harness.kinds().is_empty() && harness.closed());
    }
    let (_, mut connection) = qwen_voice(1.0);
    connection.speech_start().unwrap();
    connection.audio(&[1u8; 640]).unwrap();
    assert!(connection.frame(&[0xFF, 0xD8, 0xFF]).unwrap().is_empty());
}

#[test]
fn a_qwen_sentence_is_answered_aloud_only_after_its_tool_result() {
    let (harness, mut connection) = qwen_voice(1.0);
    qwen_call(&harness, &mut connection);
    connection.respond("c1", "Nothing runs. Say so.").unwrap();
    harness.push(done_event());
    assert_eq!(names(&connection.pump().unwrap()), ["usage", "done"]);
    assert_eq!(
        harness.kinds(),
        [
            "session.update",
            "input_audio_buffer.append",
            "input_audio_buffer.commit",
            "response.create",
            "conversation.item.create",
            "response.create"
        ]
    );
    harness.push(json!({"type": "response.created", "response": {"id": "r2"}}));
    harness.push(json!({"type": "response.audio.delta", "response_id": "r2", "delta": "AQI="}));
    harness.push(json!({"type": "response.done", "response": {"id": "r2"}}));
    let events = connection.pump().unwrap();
    assert_eq!(names(&events), ["audio", "usage", "done"]);
    assert_eq!(events[0], LiveEvent::Audio(vec![1, 2]));
    let first = brain::qwen_price(&done_event()["response"]["usage"], Region::CnBeijing).unwrap();
    let spent = connection.budget().spent();
    assert!(
        (spent - (first + 0.05)).abs() < 1e-12,
        "the reply with no usage is charged too: {spent}"
    );
}

#[test]
fn a_qwen_reply_of_unknown_cost_counts_against_the_cap() {
    let (harness, mut connection) = qwen_voice(0.05);
    qwen_call(&harness, &mut connection);
    connection.respond("c1", "Nothing runs. Say so.").unwrap();
    let sent = harness.kinds();
    harness.push(json!({"type": "response.done", "response": {"id": "r1"}}));
    assert_eq!(connection.pump().err(), Some(ConnFault::Capped));
    assert!(connection.budget().exhausted() && harness.closed());
    assert_eq!(harness.kinds(), sent, "its spoken answer is not asked for");

    let (harness, mut connection) = qwen_voice(1.0);
    qwen_call(&harness, &mut connection);
    let mut unclear = done_event();
    unclear["response"]["usage"]["input_tokens_details"] = json!({"audio_tokens": 11});
    harness.push(unclear);
    let fault = ConnFault::Voice(voice::Fault::Malformed);
    assert_eq!(connection.pump().err(), Some(fault));
    assert_eq!(connection.budget().spent(), 0.05, "charged as it closes");
    assert!(harness.closed() && !connection.is_open());
}

#[test]
fn qwen_errors_and_cancellation_close_without_the_provider_text_or_more_audio() {
    let (harness, mock, options) = Harness::new(qwen_endpoint());
    harness.push(
        json!({"type": "error", "error": {"type": "invalid_request_error", "message": "private"}}),
    );
    let budget = Budget::new(1.0);
    let expected = qwen_endpoint();
    let fault =
        VoiceConnection::open_qwen(mock, &expected, VOICE_ON, setup(), budget, options).err();
    assert_eq!(fault, Some(ConnFault::Setup(SetupFault::Refused)));
    assert!(harness.closed() && !format!("{fault:?}").contains("private"));

    let (harness, mut connection) = qwen_voice(1.0);
    harness.push(json!({"type": "error", "error": {"code": "private", "message": "private"}}));
    let fault = connection.pump().unwrap_err();
    assert_eq!(fault, ConnFault::Voice(voice::Fault::Provider));
    assert!(harness.closed() && !format!("{fault:?}").contains("private"));

    let (harness, mut connection) = qwen_voice(1.0);
    connection.speech_start().unwrap();
    harness.cancel.cancel();
    let fault = connection.audio(&[1u8; 640]).err();
    assert_eq!(fault, Some(ConnFault::Cancelled));
    assert_eq!(harness.kinds(), ["session.update"]);
    assert!(harness.closed());
}

#[test]
fn qwen_is_renewed_before_its_own_time_limit_not_openais() {
    let (harness, connection) = qwen_voice(1.0);
    harness.advance(voice::RENEW_AFTER);
    assert!(!connection.renew_due());
    harness.advance(voice::QWEN_RENEW_AFTER - voice::RENEW_AFTER);
    assert!(connection.renew_due());
}

fn brain(provider: Provider, endpoint: Endpoint) -> (Harness, BrainConnection<Mock>) {
    let (harness, mock, options) = Harness::new(endpoint);
    harness.push(json!({"type": "session.updated"}));
    let connection =
        BrainConnection::open(mock, provider, "PROMPT", &[intent_tool()], options).unwrap();
    (harness, connection)
}

fn qwen_endpoint() -> Endpoint {
    Endpoint::qwen(Region::CnBeijing, "ws-1a").unwrap()
}

#[test]
fn one_request_may_hold_more_than_a_note() {
    let (harness, mut connection) = brain(Provider::OpenAi, Endpoint::openai());
    connection.text(&"a".repeat(MAX_REQUEST)).unwrap();
    let over = connection.text(&"a".repeat(MAX_REQUEST + 1)).err();
    assert_eq!(over, Some(ConnFault::TooLarge));
    assert_eq!(harness.kinds().len(), 2);
}

#[test]
fn guard_setup_cannot_succeed_if_the_final_receive_crossed_its_deadline_or_stop() {
    for cancel in [false, true] {
        let (harness, mock, options) = Harness::new(Endpoint::openai());
        harness.push(json!({"type":"session.updated"}));
        harness.interrupt_last_receive(cancel);
        let result = BrainConnection::open(mock, Provider::OpenAi, "PROMPT", &[], options);
        let expected = if cancel {
            ConnFault::Cancelled
        } else {
            ConnFault::SetupTimedOut
        };
        assert_eq!(result.err(), Some(expected));
        assert_eq!(harness.kinds(), ["session.update"]);
        assert!(harness.closed());
    }
}

#[test]
fn guard_late_or_cancelled_final_reply_is_billed_once_and_cannot_return_a_call() {
    for cancel in [false, true] {
        let (harness, mut connection) = brain(Provider::Qwen(Region::CnBeijing), qwen_endpoint());
        harness.push(json!({"type":"response.created","response":{"id":"r1"}}));
        harness.push(call_event());
        harness.push(done_event());
        harness.interrupt_last_receive(cancel);
        let mut budget = Budget::new(1.0);
        let expected = if cancel {
            ConnFault::Cancelled
        } else {
            ConnFault::Brain(BrainFault::TimedOut)
        };
        assert_eq!(connection.ask(&mut budget).err(), Some(expected));
        let expected_usd =
            brain::qwen_price(&done_event()["response"]["usage"], Region::CnBeijing).unwrap();
        assert_eq!(budget.spent(), expected_usd);
        assert!(harness.closed() && !connection.is_open());
        assert_eq!(harness.kinds(), ["session.update", "response.create"]);
    }
}

#[test]
fn guard_noncompleted_responses_are_billed_but_never_return_text_or_calls() {
    for status in [
        json!("failed"),
        json!("cancelled"),
        json!("incomplete"),
        json!("unknown"),
        Value::Null,
    ] {
        let (harness, mut connection) = brain(Provider::OpenAi, Endpoint::openai());
        harness.push(json!({"type":"response.created","response":{"id":"r1"}}));
        harness.push(
            json!({"type":"response.output_text.delta","response_id":"r1","delta":"partial"}),
        );
        harness.push(call_event());
        let mut done = done_event();
        done["response"]["status"] = status;
        harness.push(done);
        let mut budget = Budget::new(1.0);
        assert_eq!(
            connection.ask(&mut budget).err(),
            Some(ConnFault::Brain(BrainFault::Refused))
        );
        assert!(budget.spent() > 0.0);
        assert!(harness.closed() && !connection.is_open());
        assert_eq!(harness.kinds(), ["session.update", "response.create"]);
    }
}

#[test]
fn guard_completed_status_and_omitted_status_still_allow_a_timely_reply() {
    let (harness, mut connection) = brain(Provider::Qwen(Region::CnBeijing), qwen_endpoint());
    let mut budget = Budget::new(1.0);
    for (id, status) in [("r1", Some("completed")), ("r2", None)] {
        harness.push(json!({"type":"response.created","response":{"id":id}}));
        harness.push(json!({"type":"response.text.delta","response_id":id,"delta":"Ready"}));
        let mut done = done_event();
        done["response"]["id"] = json!(id);
        if let Some(status) = status {
            done["response"]["status"] = json!(status);
        }
        harness.push(done);
        let before = budget.spent();
        assert_eq!(connection.ask(&mut budget).unwrap().text, "Ready");
        assert!(budget.spent() > before && connection.is_open());
    }
}

#[test]
fn a_task_turn_returns_the_whole_reply_and_charges_it() {
    let (harness, mut connection) = brain(Provider::Qwen(Region::CnBeijing), qwen_endpoint());
    connection.text("open notes").unwrap();
    harness.push(json!({"type": "response.created", "response": {"id": "r1"}}));
    harness.push(json!({"type": "response.text.delta", "response_id": "r1", "delta": "Clicking"}));
    harness.push(json!({"type": "response.function_call_arguments.done", "response_id": "r1", "call_id": "c1",
                        "name": "click", "arguments": "{}"}));
    harness.push(json!({"type": "response.done", "response": {"id": "r1",
                        "usage": {"input_tokens": 1000, "output_tokens": 100}}}));
    let mut budget = Budget::new(1.0);
    let reply = connection.ask(&mut budget).unwrap();
    assert_eq!((reply.text.as_str(), reply.calls.len()), ("Clicking", 1));
    assert!(budget.spent() > 0.0);
    assert_eq!(
        harness.kinds(),
        [
            "session.update",
            "conversation.item.create",
            "response.create"
        ]
    );
    connection.output("c1", "done").unwrap();
    assert_eq!(
        connection.ask(&mut Budget::new(0.0)).err(),
        Some(ConnFault::Capped)
    );
    assert!(connection.is_open());
}

#[test]
fn a_task_turn_that_times_out_or_is_refused_closes_without_retrying() {
    let (harness, mut connection) = brain(Provider::OpenAi, Endpoint::openai());
    let mut budget = Budget::new(1.0);
    harness.push(json!({"type": "response.created", "response": {"id": "r1"}}));
    // Nothing more comes; the mock clock moves 10 ms a reading, so the wait ends at its deadline.
    let fault = connection.ask(&mut budget);
    assert_eq!(fault.err(), Some(ConnFault::Brain(BrainFault::TimedOut)));
    assert_eq!(
        harness
            .kinds()
            .iter()
            .filter(|k| *k == "response.create")
            .count(),
        1
    );
    assert!(harness.closed());

    let (harness, mut connection) = brain(Provider::OpenAi, Endpoint::openai());
    harness.push(json!({"type": "error", "error": {"message": "private"}}));
    assert_eq!(
        connection.ask(&mut budget).err(),
        Some(ConnFault::Brain(BrainFault::Refused))
    );
    assert!(harness.closed());
    assert_eq!(connection.text("x").err(), Some(ConnFault::Closed));
}

#[test]
fn a_task_model_refuses_another_providers_endpoint() {
    let (harness, mock, options) = Harness::new(Endpoint::openai());
    let fault =
        BrainConnection::open(mock, Provider::Qwen(Region::CnBeijing), "", &[], options).err();
    assert_eq!(fault, Some(ConnFault::WrongEndpoint));
    assert!(harness.kinds().is_empty() && harness.closed());
    let other = Endpoint::qwen(Region::ApSoutheast1, "ws-1a").unwrap();
    let (_, mock, options) = Harness::new(other);
    let fault =
        BrainConnection::open(mock, Provider::Qwen(Region::CnBeijing), "", &[], options).err();
    assert_eq!(fault, Some(ConnFault::WrongEndpoint));
}

#[test]
fn endpoints_are_only_the_known_ones_and_keys_stay_hidden() {
    let openai = Endpoint::openai();
    assert_eq!(
        (openai.host(), openai.path()),
        ("api.openai.com", "/v1/realtime?model=gpt-realtime-2.1")
    );
    let qwen = qwen_endpoint();
    assert_eq!(qwen.host(), "ws-1a.cn-beijing.maas.aliyuncs.com");
    assert!(qwen.path().starts_with("/api-ws/v1/realtime?model="));
    assert!(!format!("{qwen:?}").contains("ws-1a"));
    assert!(Endpoint::qwen(Region::CnBeijing, "evil.com/x").is_none());
    assert!(Endpoint::for_provider(Provider::Qwen(Region::CnBeijing), None).is_none());
    let key = Credential::new("sk-test-not-a-key".into()).unwrap();
    assert_eq!(key.secret(), "sk-test-not-a-key");
    assert!(!format!("{key:?}").contains("sk-"));
    for bad in [
        "short",
        "sk-with space",
        "sk-line\r\nX: y",
        "sk-ünïcode-key",
    ] {
        assert!(Credential::new(bad.into()).is_none(), "{bad:?}");
    }
}
