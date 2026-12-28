use super::*;
use crate::native_agent::Message;
use std::{cell::RefCell, rc::Rc};

struct Check {
    engine: Engine<Box<dyn Fn(String)>>,
    monitor: input_monitor::Monitor,
    events: Rc<RefCell<Vec<Value>>>,
}

impl Check {
    fn waiting(second: bool) -> Self {
        let launch = Invocation {
            program: Default::default(),
            cwd: Default::default(),
            args: vec!["--native-agent".into(), "--local-visual".into()],
            env: vec![
                ("VAYUN_PROVIDER".into(), "ollama".into()),
                ("VAYUN_MODEL".into(), "offline-check".into()),
            ],
        };
        let monitor = input_monitor::Monitor::new(&launch);
        let events = Rc::new(RefCell::new(Vec::new()));
        let log = events.clone();
        let mut engine = Engine::new(launch, move |line| {
            log.borrow_mut().push(serde_json::from_str(&line).unwrap());
        });
        engine.scrubber = std::sync::LazyLock::new(Scrubber::fixture);
        engine.key_available = |_| panic!("unexpected credential lookup");
        engine.dry_response = Some(|_| panic!("unexpected planner request"));
        engine.local_bar = Some(Arc::new(|_| panic!("unexpected notes")));
        engine.current_fixture = Some(Fixture {
            identify: || panic!("unapproved identification"),
            answer: |_, _| panic!("unapproved image"),
        });
        let mut check = Self {
            engine,
            monitor,
            events,
        };
        check.send(
            json!({"dir":"command","type":"start","task":"one","text":"Read this window",
            "mode":"act","ui":["confirm_picture"]}),
        );
        check.reply(false);
        if second {
            check.identify();
        }
        check
    }

    fn send(&mut self, command: Value) {
        self.monitor.accept(
            &mut self.engine,
            Message {
                command,
                cancelled: Arc::default(),
            },
        );
        let _ = self.monitor.timeout(&self.engine);
        assert!(self.engine.desktop.is_none());
        assert!(self.engine.task.as_ref().is_none_or(|task| task.observation.is_none()));
    }

    fn prompt(&self) -> &Prompt {
        self.engine.task.as_ref().unwrap().waiting.as_ref().unwrap()
    }

    fn reply(&self, second: bool) -> Value {
        let prompt = self.prompt();
        let events = self.events.borrow();
        let event = events.last().unwrap();
        assert_eq!(event["type"], "confirm");
        assert_eq!(event["id"], prompt.id);
        assert!(prompt.id.starts_with("native-private-"));
        assert!(event.get("client_form").is_none() && event.get("preview").is_none());
        let question = event["question"].as_str().unwrap();
        assert_eq!(question.contains("Notes"), second);
        if second {
            assert!(matches!(&prompt.kind, Approval::Current(Some(pin)) if pin.app() == "Notes"));
            assert!(question.contains("offline-check") && question.contains("one image"));
        } else {
            assert!(matches!(&prompt.kind, Approval::Current(None)));
            assert!(question.contains("locally") && !question.contains("offline-check"));
        }
        json!({"dir":"command","type":"answer","task":"one","id":prompt.id,"allow":true})
    }

    fn identify(&mut self) {
        let issued = self.prompt().issued;
        let first = self.reply(false);
        self.engine.current_fixture.as_mut().unwrap().identify = || {
            assert!(input_monitor::armed());
            Ok(FirstWindow::fixture("Notes"))
        };
        self.send(first.clone());
        self.engine.current_fixture.as_mut().unwrap().identify = || panic!("replayed identification");
        assert_ne!(first["id"], self.reply(true)["id"]);
        assert_eq!(self.prompt().issued, issued);
    }

    fn closed(&self) {
        assert!(self.engine.task.is_none());
        assert!(matches!(
            self.events.borrow().last().unwrap()["type"].as_str(),
            Some("stopped" | "failed")
        ));
    }
}

#[test]
fn one_identification_and_one_image_need_distinct_single_use_answers() {
    let mut check = Check::waiting(false);
    let first = check.reply(false);
    check.identify();
    let second = check.reply(true);
    let mut foreign = second.clone();
    foreign["task"] = json!("other");
    check.send(foreign);
    check.send(first);
    assert_eq!(check.reply(true), second);
    check.engine.current_fixture.as_mut().unwrap().answer = |pin, goal| {
        assert!(input_monitor::armed());
        assert_eq!(pin.app(), "Notes");
        assert_eq!(goal, "Read this window");
        Ok("Ready.".into())
    };
    check.send(second.clone());
    assert!(check.engine.task.is_none());
    let count = check.events.borrow().len();
    check.send(second);
    let events = check.events.borrow();
    assert_eq!(events.len(), count);
    assert_eq!(events.iter().filter(|e| e["type"] == "confirm").count(), 2);
    let done = events.last().unwrap();
    assert_eq!(done["type"], "done");
    assert_eq!(done["summary"], "Ready.");
    assert_eq!(done["steps"], 1);
}

#[test]
fn denial_malformed_reply_or_timeout_cannot_be_replayed() {
    for second in [false, true] {
        for (field, value) in [
            ("allow", json!(false)),
            ("allow", json!("true")),
            ("dir", json!("event")),
            ("extra", json!(true)),
        ] {
            let mut check = Check::waiting(second);
            let valid = check.reply(second);
            let mut bad = valid.clone();
            bad[field] = value;
            check.send(bad);
            check.closed();
            check.send(valid);
            check.closed();
        }
        let mut check = Check::waiting(second);
        let late = check.reply(second);
        let end = check.prompt().issued + expiry::LIFETIME;
        check.engine.expire_approval(end);
        check.closed();
        check.send(late);
        check.closed();
    }
}

#[test]
fn pause_drops_the_window_and_resume_asks_for_identification() {
    for second in [false, true] {
        let mut check = Check::waiting(second);
        let stale = check.reply(second);
        check.send(json!({"dir":"command","type":"pause","task":"one"}));
        let task = check.engine.task.as_ref().unwrap();
        assert!(task.paused && task.waiting.is_none());
        check.send(json!({"dir":"command","type":"resume","task":"one"}));
        let fresh = check.reply(false);
        assert_ne!(fresh["id"], stale["id"]);
        check.send(stale);
        assert_eq!(check.reply(false), fresh);
    }
}

#[test]
fn identification_and_capture_errors_stop_without_fallback() {
    let mut check = Check::waiting(false);
    check.engine.current_fixture.as_mut().unwrap().identify = || Err("No window.");
    check.send(check.reply(false));
    check.closed();
    let mut check = Check::waiting(true);
    check.engine.current_fixture.as_mut().unwrap().answer = |_, _| Err("Window changed.");
    check.send(check.reply(true));
    check.closed();
}

#[test]
fn current_window_is_only_for_an_original_local_foreground_request() {
    let mut check = Check::waiting(false);
    let engine = &mut check.engine;
    let mut task = engine.task.take().unwrap();
    task.waiting = None;
    assert!(engine.current_request(&task));
    engine.private = true;
    assert!(!engine.current_request(&task));
    engine.private = false;
    engine.classic = true;
    assert!(!engine.current_request(&task));
    engine.classic = false;
    engine.captures = Some(Arc::new(|_, _| panic!("unexpected stream")));
    assert!(!engine.current_request(&task));
    engine.captures = None;
    engine.local_bar = None;
    assert!(!engine.current_request(&task));
}
