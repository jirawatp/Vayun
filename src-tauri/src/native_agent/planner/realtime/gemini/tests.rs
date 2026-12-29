//! A server of prepared messages. No socket, key or microphone.
use super::*;
use crate::native_agent::planner::Conversation;
use std::{cell::RefCell, collections::VecDeque, sync::atomic::Ordering};

struct Fake<'a> {
    endpoint: Endpoint,
    received: VecDeque<String>,
    sent: &'a RefCell<Vec<String>>,
    /// Sends that still work.
    sends: usize,
    /// The task stops as this many messages are left.
    stop_at: Option<(usize, &'a AtomicBool)>,
}

impl Transport for Fake<'_> {
    fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    fn send(&mut self, text: &str, _: Instant) -> Result<(), TransportFault> {
        if self.sent.borrow().len() == self.sends {
            return Err(TransportFault::Closed);
        }
        self.sent.borrow_mut().push(text.into());
        Ok(())
    }

    fn recv(&mut self, _: Instant) -> Result<Option<String>, TransportFault> {
        if let Some((_, stop)) = self.stop_at.filter(|(left, _)| *left == self.received.len()) {
            stop.store(true, Ordering::Release);
        }
        self.received.pop_front().map(Some).ok_or(TransportFault::Closed)
    }

    fn close(&mut self) {
        self.received.clear();
    }
}

const LATE: &str = "what the caller says about a slow model";
const READY: &str = r#"{"setupComplete":{}}"#;
const DONE: &str = r#"{"serverContent":{"turnComplete":true}}"#;
const BILL: &str =
    r#"{"usageMetadata":{"promptTokenCount":1000,"promptTokensDetails":[{"modality":"TEXT","tokenCount":1000}]}}"#;

fn call(args: Value) -> String {
    json!({"toolCall":{"functionCalls":[{"id":"c","name":ANSWER,"args":args}]}}).to_string()
}

fn said(text: &str) -> String {
    call(json!({"json":text}))
}

struct Run {
    result: Result<Turn, &'static str>,
    sent: Vec<Value>,
}

fn run(messages: &[&str], budget: &mut Budget, stop_at: Option<usize>) -> Run {
    let body = Conversation::new("inspect A").unwrap().request(MODEL, None).unwrap();
    with(Request::Json(body), Endpoint::gemini(), messages, budget, stop_at)
}

fn with(body: Request, endpoint: Endpoint, messages: &[&str], budget: &mut Budget, stop_at: Option<usize>) -> Run {
    let (stop, sent) = (AtomicBool::new(false), RefCell::default());
    let window = Window {
        stop: &stop,
        until: Instant::now() + Duration::from_secs(5),
        late: LATE,
    };
    let socket = Fake {
        endpoint,
        received: messages.iter().map(|text| (*text).into()).collect(),
        sent: &sent,
        sends: usize::MAX,
        stop_at: stop_at.map(|left| (left, &stop)),
    };
    let result = exchange(body, window, socket, budget, "protected phrase");
    let sent = sent
        .into_inner()
        .iter()
        .map(|wire| serde_json::from_str(wire).unwrap())
        .collect();
    Run { result, sent }
}

#[test]
fn the_answer_is_the_argument_of_one_call_and_the_task_goes_out_after_the_setup() {
    let mut budget = Budget::new(1.0);
    let speech = r#"{"serverContent":{"modelTurn":{"parts":[{"text":"{\"done\":\"spoken\"}"}]}}}"#;
    let action = said(r#"{"action":{"version":1,"kind":"read","app":"A"}}"#);
    let Run { result, sent } = run(&[READY, speech, &action, BILL, DONE], &mut budget, None);
    assert!(matches!(result, Ok(Turn::Action(read)) if read["kind"] == "read" && read["app"] == "A"));
    assert_eq!(budget.spent(), 0.00075);
    assert_eq!(sent.len(), 4);
    let setup = &sent[0]["setup"];
    assert_eq!(setup["model"], "models/gemini-4-live");
    let rules = setup["systemInstruction"]["parts"][0]["text"].as_str().unwrap();
    assert!(rules.ends_with(CALL) && !rules.contains("inspect A"));
    assert_eq!(setup["tools"][0]["functionDeclarations"].as_array().unwrap().len(), 1);
    assert!(sent[1]["realtimeInput"]["activityStart"].is_object());
    let input: Value = serde_json::from_str(sent[2]["realtimeInput"]["text"].as_str().unwrap()).unwrap();
    assert_eq!(input, json!({"goal":"inspect A","recent_steps":[]}));
    assert!(sent[3]["realtimeInput"]["activityEnd"].is_object());
    // Nothing but text went out, and the key is in no message.
    let all = json!(sent).to_string();
    assert!(!all.contains("audio\"") && !all.contains("video") && !all.contains("protected phrase"));
}

#[test]
fn guide_and_dry_answers_use_the_same_decoders_as_other_hosted_models() {
    let body = |goal: &str| Conversation::new(goal).unwrap().request(MODEL, None).unwrap();
    let mut budget = Budget::new(1.0);
    let plan = said(r#"{"plan":[{"version":1,"kind":"read","app":"A"},{"version":1,"kind":"read","app":"B"}]}"#);
    let steps = said(r#"{"app":"A","step":{"kind":"click","title":"Click File","x":1,"y":2}}"#);
    let ask = |look| super::super::super::dry::Ask { only: None, look };
    let (open, seen) = (
        super::super::super::dry::Look::Open,
        super::super::super::dry::Look::Taken,
    );
    let dry = with(
        Request::Dry(body("Plan it"), ask(open)),
        Endpoint::gemini(),
        &[READY, &plan, DONE],
        &mut budget,
        None,
    );
    let guide = with(
        Request::Guide(body("Show me"), Some("A".into())),
        Endpoint::gemini(),
        &[READY, &steps, DONE],
        &mut budget,
        None,
    );
    for (look, allowed) in [(open, true), (seen, false)] {
        let read = said(r#"{"action":{"version":1,"kind":"read","app":"A"}}"#);
        let request = Request::Dry(body("Plan it"), ask(look));
        let read = with(request, Endpoint::gemini(), &[READY, &read, DONE], &mut budget, None);
        assert_eq!(read.result.is_ok(), allowed, "a dry run may ask for one look");
    }
    assert!(matches!(dry.result, Ok(Turn::DryPlan(steps)) if steps.len() == 2));
    // Without a picture a point means nothing.
    assert!(matches!(guide.result, Ok(Turn::GuideStep(step))
        if step.title == "Click File" && step.place == super::super::super::Place::Unknown));
}

#[test]
fn speech_other_calls_and_unsafe_answers_are_refused_and_still_billed() {
    let other = json!({"toolCall":{"functionCalls":[{"id":"c","name":"shell","args":{"json":"{}"}}]}}).to_string();
    let good = said(r#"{"done":"ok"}"#);
    let two = json!({"toolCall":{"functionCalls":[
        {"id":"a","name":ANSWER,"args":{"json":"{\"done\":\"ok\"}"}},
        {"id":"b","name":ANSWER,"args":{"json":"{\"done\":\"ok\"}"}}]}})
    .to_string();
    let large = said(&format!(r#"{{"done":"{}"}}"#, "x".repeat(MAX_FRAME)));
    let secret = said(r#"{"done":"protected\u0020phrase"}"#);
    for reply in [
        vec![r#"{"serverContent":{"outputTranscription":{"text":"{\"done\":\"spoken\"}"}}}"#],
        vec![&other],
        vec![&two],
        vec![&good, &good],
        vec![&large],
        vec![&secret],
        vec![&call(json!({"json":"{\"done\":\"ok\"}","more":1}))],
        vec![&call(json!({"json":{"done":"ok"}}))],
        vec![&call(json!(null))],
        vec![&said(r#"{"done":"one","done":"two"}"#)],
        vec![&said(r#"{"action":{"version":1,"kind":"shell","app":"A"}}"#)],
        vec![&good, r#"{"toolCallCancellation":{"ids":["c"]}}"#],
        vec![&good, r#"{"serverContent":{"interrupted":true}}"#],
        vec!["not json"],
    ] {
        let mut budget = Budget::new(1.0);
        let messages: Vec<&str> = [READY].into_iter().chain(reply.iter().copied()).chain([DONE]).collect();
        let run = run(&messages, &mut budget, None);
        assert!(matches!(run.result, Err(INVALID)), "{reply:?}");
        assert_eq!(budget.spent(), UNREPORTED_USD, "{reply:?}");
    }
    let mut budget = Budget::new(1.0);
    assert!(matches!(
        run(&[READY, r#"{"error":{"message":"protected"}}"#], &mut budget, None).result,
        Err(UNAVAILABLE)
    ));
    // A server that closes after the call but before its bill gives no answer: it may have ended badly.
    assert!(run(&[READY, &good], &mut budget, None).result.is_err());
}

#[test]
fn a_refused_setup_or_a_stop_before_it_discloses_nothing_and_costs_nothing() {
    for (messages, stop_at) in [
        (vec![r#"{"error":{"code":1007}}"#], None),
        (vec![], None),
        (vec![r#"{"unknown":1}"#; SETUP_MESSAGES + 1], None),
        (vec![READY, DONE], Some(2)),
        (vec![READY, DONE], Some(1)),
    ] {
        let mut budget = Budget::new(1.0);
        let run = run(&messages, &mut budget, stop_at);
        assert!(run.result.is_err());
        if stop_at != Some(1) {
            assert_eq!(run.sent.len(), 1);
            assert_eq!(budget.spent(), 0.0);
            assert!(!json!(run.sent).to_string().contains("inspect A"));
        } else {
            // Stopped while it waited for the reply. The request may be billed, so it counts.
            assert_eq!(budget.spent(), UNREPORTED_USD);
        }
    }
    // The cap, another service and another model are refused before anything is sent.
    let good = said(r#"{"done":"ok"}"#);
    let refused = run(&[READY, &good, DONE], &mut Budget::new(0.0), None);
    assert!(matches!(refused.result, Err(CAPPED)) && refused.sent.is_empty());
    let body = |model| Request::Json(Conversation::new("inspect A").unwrap().request(model, None).unwrap());
    for (body, endpoint) in [
        (body(MODEL), Endpoint::openai()),
        (body(QWEN_MODEL), Endpoint::gemini()),
    ] {
        let refused = with(body, endpoint, &[READY, &good, DONE], &mut Budget::new(1.0), None);
        assert!(matches!(refused.result, Err(INVALID)) && refused.sent.is_empty());
    }
}

#[test]
fn a_slow_model_and_a_key_in_the_task_are_named_and_send_nothing() {
    let stop = AtomicBool::new(false);
    let good = said(r#"{"done":"ok"}"#);
    for (goal, wait, expected) in [
        ("inspect A", Duration::ZERO, LATE),
        (
            "inspect the protected phrase",
            Duration::from_secs(5),
            cloud::KEY_IN_TASK,
        ),
    ] {
        let (sent, mut budget) = (RefCell::default(), Budget::new(1.0));
        let body = Conversation::new(goal).unwrap().request(MODEL, None).unwrap();
        let window = Window {
            stop: &stop,
            until: Instant::now() + wait,
            late: LATE,
        };
        let socket = Fake {
            endpoint: Endpoint::gemini(),
            received: [READY.into(), good.clone(), DONE.into()].into(),
            sent: &sent,
            sends: usize::MAX,
            stop_at: None,
        };
        let result = exchange(Request::Json(body), window, socket, &mut budget, "protected phrase");
        assert_eq!(result.err(), Some(expected));
        assert!(sent.borrow().is_empty() && budget.spent() == 0.0);
    }
}

#[test]
fn a_connection_lost_while_the_task_goes_out_is_not_repeated_and_counts_once_the_text_could_have_left() {
    let stop = AtomicBool::new(false);
    for (sends, cost) in [(0, 0.0), (1, 0.0), (2, UNREPORTED_USD), (3, UNREPORTED_USD)] {
        let (sent, mut budget) = (RefCell::default(), Budget::new(1.0));
        let body = Conversation::new("inspect A").unwrap().request(MODEL, None).unwrap();
        let window = Window {
            stop: &stop,
            until: Instant::now() + Duration::from_secs(5),
            late: LATE,
        };
        let socket = Fake {
            endpoint: Endpoint::gemini(),
            received: [READY.into()].into(),
            sent: &sent,
            sends,
            stop_at: None,
        };
        let result = exchange(Request::Json(body), window, socket, &mut budget, "protected phrase");
        assert!(matches!(result, Err(UNAVAILABLE)), "{sends}");
        assert_eq!((sent.borrow().len(), budget.spent()), (sends, cost), "{sends}");
    }
}

#[test]
fn an_approved_picture_is_part_of_the_one_typed_turn() {
    use crate::native_agent::{
        fake_model::{busy, window},
        planner::pictures::tests::{after_read, realtime_planner},
    };
    let click = said(r#"{"action":{"version":1,"kind":"click","app":"Notes","x":0,"y":1000}}"#);
    for (png, mime) in [(window([640, 480]), "image/png"), (busy([1280, 800]), "image/jpeg")] {
        let height = if mime == "image/png" { 480 } else { 800 };
        let mut planner = realtime_planner(Brain::GeminiLive);
        let request = after_read(&mut planner, png.clone());
        let messages = [READY, &click, BILL, DONE];
        let Run { result, sent } = with(request, Endpoint::gemini(), &messages, &mut Budget::new(1.0), None);
        assert!(matches!(result, Ok(Turn::Action(at)) if at["x"] == 0 && at["y"] == height - 1));
        assert_eq!(sent.len(), 5);
        assert!(sent[1]["realtimeInput"]["activityStart"].is_object());
        assert!(sent[2]["realtimeInput"]["text"].is_string());
        let video = &sent[3]["realtimeInput"]["video"];
        assert_eq!(video["mimeType"], mime);
        let data = video["data"].as_str().unwrap();
        assert!(data.len() <= 200_000 && (data == png || mime == "image/jpeg"));
        assert!(sent[4]["realtimeInput"]["activityEnd"].is_object());
        assert!(!json!(sent).to_string().contains("protected phrase"));
    }
    // Stopped before the session was ready, nothing about the window went out.
    let mut planner = realtime_planner(Brain::GeminiLive);
    let request = after_read(&mut planner, window([640, 480]));
    let Run { result, sent } = with(request, Endpoint::gemini(), &[READY], &mut Budget::new(1.0), Some(1));
    assert_eq!((result.err(), sent.len()), (Some(STOPPED), 1));
}
