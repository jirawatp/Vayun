use super::*;
use std::cell::RefCell;

fn allowed() -> Context<'static> {
    Context {
        task: Some("task"),
        private: false,
        consent: true,
    }
}

fn pcm() -> Value {
    json!({"dir":"command","type":"voice_pcm","pcm":STANDARD.encode([0_u8; FRAME])})
}

#[test]
fn one_device_frame_only() {
    assert!(Frame::parse(&pcm()).is_some());
    for n in [0, 2, FRAME - 1, FRAME + 1, FRAME + 2, 2 * FRAME] {
        let mut msg = pcm();
        msg["pcm"] = json!(STANDARD.encode(vec![0_u8; n]));
        assert!(Frame::parse(&msg).is_none());
    }
}

#[test]
fn no_listener_without_consent_and_an_eligible_task() {
    let ingress = Ingress::default();
    let mut session = ingress.session(|_| panic!("no worker should start"));
    let mut token = Token::default();
    let request = json!({"dir":"command","type":"set_live_voice","on":true});
    for context in [
        Context {
            consent: false,
            ..allowed()
        },
        Context {
            task: None,
            ..allowed()
        },
        Context {
            private: true,
            ..allowed()
        },
    ] {
        assert!(!ingress.intercept(&request, &mut token));
        let events = RefCell::new(Vec::new());
        let emit = |s: String| events.borrow_mut().push(serde_json::from_str::<Value>(&s).unwrap());
        assert_eq!(
            session.handle(&request, Path::new(""), context, &token, &emit),
            Outcome::Consumed
        );
        let events = events.into_inner();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["on"], false);
        assert_eq!(events[0]["connected"], false);
        assert!(!ingress.lock().busy);
        assert!(ingress.intercept(&pcm(), &mut token));
    }
}

#[test]
fn explicit_cloud_requests_cannot_become_local_ones() {
    let request = json!({"dir":"command","type":"set_live_voice","on":true,"voice_sound":false});
    assert!(local_request(&request));
    for field in [
        "voice_provider",
        "voice_continuous",
        "voice_screen",
        "voice_answers",
        "task",
        "consent",
    ] {
        let mut bad = request.clone();
        bad[field] = json!(true);
        assert!(!local_request(&bad));
    }
    assert!(!local_request(
        &json!({"dir":"command","type":"set_live_voice","on":true,"voice_provider":"gemini"})
    ));
}

struct Word;

impl Recognizer for Word {
    fn hear(&mut self, frame: &[u8; FRAME]) -> Option<bool> {
        assert_eq!(frame, &[0; FRAME]);
        Some(true)
    }
}

struct Listening {
    ingress: Ingress,
    token: Token,
    session: Session,
    wake: mpsc::Receiver<Token>,
}

impl Listening {
    fn synthetic() -> Self {
        let ingress = Ingress::default();
        let mut token = Token::default();
        let (tx, wake) = mpsc::channel();
        let mut session = ingress.session(move |value| {
            let _ = tx.send(value);
        });
        let request = json!({"dir":"command","type":"set_live_voice","on":true});
        assert!(!ingress.intercept(&request, &mut token));
        session.attached = session.start("task", &token, || Some(Box::new(Word)));
        assert!(session.active());
        let mut listening = Self {
            ingress,
            token,
            session,
            wake,
        };
        listening.next();
        let events = RefCell::new(Vec::new());
        let emit = |line: String| events.borrow_mut().push(serde_json::from_str::<Value>(&line).unwrap());
        assert_eq!(listening.handle(&Value::Null, allowed(), emit), Outcome::Consumed);
        let events = events.into_inner();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["type"], "live_voice");
        assert_eq!(events[0]["on"], true);
        assert_eq!(events[0]["connected"], false);
        assert_eq!(events[1], json!({"dir":"event","type":"voice_ready"}));
        listening
    }

    fn next(&self) {
        let received = self.wake.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
        assert!(Arc::ptr_eq(&received, &self.token));
    }

    fn handle(&mut self, msg: &Value, context: Context<'_>, emit: impl Fn(String)) -> Outcome {
        self.session.handle(msg, Path::new(""), context, &self.token, &emit)
    }

    fn send(&mut self, msg: &Value) -> bool {
        self.ingress.intercept(msg, &mut self.token)
    }
}

fn off(line: String) {
    let event: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(event["type"], "live_voice");
    assert_eq!(event["on"], false);
    assert_eq!(event["connected"], false);
    for key in ["text", "heard", "pcm", "allow", "task"] {
        assert!(event.get(key).is_none());
    }
}

#[test]
fn one_local_hold_interrupts_only_its_original_token_even_if_off_arrives_first() {
    let mut device = Listening::synthetic();
    let original = device.token.clone();
    assert!(device.send(&pcm()));
    device.next();
    assert!(original.load(Ordering::Acquire));
    let close = json!({"dir":"command","type":"set_live_voice","on":false});
    assert!(!device.send(&close));
    assert_eq!(device.handle(&close, allowed(), off), Outcome::Hold);
    assert!(!device.session.active());
    assert_eq!(device.handle(&Value::Null, allowed(), |_| panic!()), Outcome::Consumed);
    assert!(!device.send(&json!({"dir":"command","type":"resume","task":"task"})));
    assert!(original.load(Ordering::Acquire));
    assert!(!device.token.load(Ordering::Acquire));
    assert!(!Arc::ptr_eq(&device.token, &original));
}

#[test]
fn revoked_or_wrong_owner_cannot_receive_a_word_or_start_another_device() {
    for context in [
        Context {
            consent: false,
            ..allowed()
        },
        Context {
            task: Some("new-task"),
            ..allowed()
        },
        Context {
            private: true,
            ..allowed()
        },
    ] {
        let mut device = Listening::synthetic();
        let change = json!({"dir":"command","type":"context_change"});
        assert_eq!(device.handle(&change, context, off), Outcome::Unrelated);
        assert!(device.send(&pcm()));
        assert!(!device.session.active());
        assert!(!device.token.load(Ordering::Acquire));
        assert!(device.ingress.lock().run.is_none());
    }
}

#[test]
fn malformed_audio_closes_a_live_session_with_no_approval_or_transcript() {
    let mut device = Listening::synthetic();
    assert!(device.send(&json!({"dir":"command","type":"voice_pcm","pcm":"AA=="})));
    device.next();
    assert!(device.token.load(Ordering::Acquire));
    assert_eq!(device.handle(&Value::Null, allowed(), off), Outcome::Hold);
    assert!(!device.session.active());
}

#[test]
fn failed_model_load_never_emits_ready_or_interrupts_the_task() {
    let ingress = Ingress::default();
    let mut token = Token::default();
    let (tx, rx) = mpsc::channel();
    let mut session = ingress.session(move |_| {
        let _ = tx.send(());
    });
    let request = json!({"dir":"command","type":"set_live_voice","on":true});
    assert!(!ingress.intercept(&request, &mut token));
    session.attached = session.start("task", &token, || None);
    rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
    assert_eq!(
        session.handle(&Value::Null, Path::new(""), allowed(), &token, &off),
        Outcome::Consumed
    );
    assert!(!session.active());
    assert!(!token.load(Ordering::Acquire));
    ingress.shutdown();
    // One message only. The thread lets go of its sender a moment after it.
    assert!(matches!(
        rx.recv_timeout(std::time::Duration::from_secs(3)),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
}

#[test]
fn device_failure_and_private_mode_revoke_before_the_next_frame() {
    for kind in ["voice_device_failed", "private_mode", "input_settings", "pause", "stop"] {
        let mut device = Listening::synthetic();
        let msg = json!({"dir":"command", "type":kind, "on":true, "reason":"untrusted-device-text"});
        assert!(!device.send(&msg));
        assert!(device.send(&pcm()));
        let outcome = device.handle(&msg, allowed(), |line| {
            assert!(!line.contains("untrusted-device-text"));
            off(line);
        });
        assert_eq!(
            outcome,
            if kind == "voice_device_failed" {
                Outcome::Consumed
            } else {
                Outcome::Unrelated
            }
        );
        assert!(!device.session.active());
        assert!(!device.token.load(Ordering::Acquire));
    }
}
