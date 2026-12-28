//! A typed change stays inside its current overlay task. Never authorize
//! an old proposal, replay an interrupted action, or restart the budget.
use super::*;
use crate::native_agent::{follow_up_model, preview_goal, reply};

#[derive(Default)]
pub(super) struct Changes {
    count: u8,
    consent: bool,
    unread: bool,
}

impl Changes {
    #[cfg(all(windows, feature = "native-runtime"))]
    pub(super) fn original(&self) -> bool {
        self.count == 0
    }

    pub(super) fn needs_consent(&self) -> bool {
        self.consent
    }

    pub(super) fn consented(&mut self) {
        self.consent = false;
    }
}

fn instruction<'a>(launch: &Invocation, msg: &'a Value) -> Option<&'a str> {
    follow_up_model(launch)?;
    let tag = reply::language(launch)?.tag();
    if msg["dir"] != "command"
        || msg["type"] != "follow_up"
        || msg["steer"] != true
        || !matches!(msg["ui"].as_array()?.as_slice(), [item] if item == "confirm_picture")
        || msg.get("language").map(Value::as_str) != tag.map(Some)
        || !msg.as_object()?.keys().all(|key| {
            matches!(
                key.as_str(),
                "dir" | "type" | "task" | "text" | "steer" | "ui" | "language"
            )
        })
    {
        return None;
    }
    let text = msg["text"].as_str()?;
    preview_goal(text).then_some(text)
}

impl<F: Fn(String)> Engine<F> {
    fn amend(&self, task: &mut Task, mut msg: Value) -> Option<()> {
        if self.local_bar.is_none()
            || self.one_app.is_some()
            || self.fake
            || self.private
            || self.cloud.is_some()
            || task.id != msg["task"].as_str()?
            || task.changes.count >= 8
            || !(task.paused
                || task.waiting.is_some()
                || task.plan_delay().is_some()
                || (self.dry_plan() && task.steps == 0))
        {
            return None;
        }
        let selected = self.consume_notes(&mut msg).ok()?;
        let text = instruction(&self.invocation, &msg)?;
        if self.scrubber.text(text) != text {
            return None;
        }
        let (goal, recap) = match &mut task.route {
            Route::PlannerConsent(goal, recap) => (goal, recap.as_deref()),
            Route::Model(planner) => planner.editable()?,
            _ => return None,
        };
        // Match adoptedRequest in overlayState.ts. User text stays in the
        // JSON goal, never in a system instruction, approval or event.
        let revised = format!("{goal}\n\nChanged while it ran: {text}");
        let previous = recap.map_or(0, |r| r.request.len() + r.summary.len());
        if previous + revised.len() > 4096 || !preview_goal(&revised) || self.scrubber.text(&revised) != revised {
            return None;
        }
        *goal = revised;
        task.notes = selected;
        task.changes.count += 1;
        task.changes.unread = true;
        task.changes.consent = true;
        Some(())
    }

    pub(super) fn change(&mut self, task: &mut Task, msg: Value, cancelled: &AtomicBool) -> bool {
        if interrupted(cancelled) || self.amend(task, msg).is_none() {
            self.event(task, "steer", json!({"state":"not_taken"}));
            return self.pause_for_review(
                task,
                "Change not applied. Resume the original task or stop to start again.",
            );
        }
        self.clear(task, "not_run", INTERRUPTED);
        self.event(task, "steer", json!({"state":"taken"}));
        task.paused || self.consent(task)
    }

    pub(super) fn change_question(&self, task: &Task) -> Option<String> {
        let (provider, model) = follow_up_model(&self.invocation)?;
        if self.local_bar.is_none() || self.scrubber.text(model) != model {
            return None;
        }
        let recap = match &task.route {
            Route::PlannerConsent(_, recap) => recap.is_some(),
            Route::Model(planner) => planner.has_recap(),
            _ => return None,
        };
        let prior = if recap {
            ", the previous request and summary"
        } else {
            ""
        };
        let detail = if self.visual() {
            "Recent actions can include typed text and the latest approved window image. Each read and input needs separate approval."
        } else if self.text_act() {
            "Recent actions can include typed text and short app captions. No screenshots or OCR. Each read and input needs separate approval."
        } else {
            "Only short app captions may accompany recent actions. Each read needs approval. No input will be sent."
        };
        Some(format!("Share the updated task{prior} and up to four recent actions with {provider}/{model} on this PC? The local service may retain or forward data. The original limit of 16 requests still applies. {detail}"))
    }

    pub(super) fn review_change(&mut self, task: &mut Task, cancelled: &Arc<AtomicBool>) -> bool {
        let Route::Model(planner) = &mut task.route else {
            return false;
        };
        if self.dry_plan() {
            // A correction or resume gets one freshly approved text request.
            // There is no observation to repeat and no operation to approve.
            task.changes.consented();
            return self.plan(task, None, None, cancelled);
        }
        // Replace the discarded proposal. Even an approved correction
        // cannot send an old image or execute an earlier input.
        let read = match planner.reobserve() {
            Ok(read) => read,
            Err(reason) => {
                self.end(task, reason);
                return false;
            }
        };
        planner.set_notes(task.notes.take());
        task.changes.consented();
        self.offer(task, None, None, read, cancelled)
    }

    pub(super) fn read_changes(&self, task: &mut Task) {
        if task.changes.unread && !task.changes.consent {
            task.changes.unread = false;
            self.event(task, "steer", json!({"state":"read"}));
        }
    }
}

#[cfg(all(test, any(feature = "qa-agent", not(feature = "qa-shell"))))]
mod tests {
    use super::*;
    use crate::language::Language;
    use std::cell::RefCell;
    type Events = RefCell<Vec<Value>>;

    fn local<'a>(events: &'a Events, mode: &str) -> Engine<impl Fn(String) + 'a> {
        let flag = if mode == "act" {
            "--local-visual"
        } else {
            "--local-preview"
        };
        let launch = Invocation {
            program: Default::default(),
            cwd: "absent".into(),
            args: vec!["--native-agent".into(), flag.into()],
            env: vec![
                ("VAYUN_PROVIDER".into(), "ollama".into()),
                ("VAYUN_MODEL".into(), "offline-test".into()),
            ],
        };
        let mut engine = Engine::new(reply::bind(launch, Language::Thai).unwrap(), move |line| {
            assert!(!line.contains("เปลี่ยน") && !line.contains("Draft A") && !line.contains("Earlier task"));
            events.borrow_mut().push(serde_json::from_str(&line).unwrap());
        });
        engine.local_bar = Some(Arc::new(|_| true));
        engine.key_available = |_| panic!("no credentials");
        engine
    }

    fn start(mode: &str) -> Value {
        json!({"dir":"command","type":"start","task":"one","mode":mode,"text":"Draft A",
        "ui":["confirm_picture"],"language":"th"})
    }

    fn edit() -> Value {
        json!({"dir":"command","type":"follow_up","task":"one","text":"เปลี่ยนเป็น B",
        "steer":true,"ui":["confirm_picture"],"language":"th"})
    }

    fn answer(id: Value, allow: bool) -> Value {
        json!({"dir":"command","type":"answer","task":"one","id":id,"allow":allow})
    }

    fn token() -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(false))
    }

    fn prompt(events: &Events) -> Value {
        let mut trace = events.take();
        let question = trace.pop().unwrap();
        assert_eq!(question["type"], "confirm");
        assert!(question["id"].is_string());
        question["id"].clone()
    }

    #[test]
    fn changes_require_fresh_model_consent_and_do_not_disclose_the_request() {
        for mode in ["act", "dry", "guide"] {
            let events = Events::default();
            let mut e = local(&events, mode);
            e.accept(start(mode), &token());
            let first = prompt(&events);
            e.accept(edit(), &token());
            assert_eq!(events.borrow()[0]["state"], "taken");
            let trace = events.borrow();
            let text = trace.last().unwrap()["question"].as_str().unwrap();
            assert!(text.contains("updated task") && text.contains("ollama/offline-test"));
            assert_eq!(text.contains("window image"), mode == "act");
            drop(trace);
            let second = prompt(&events);
            let id = second.as_str().unwrap();
            assert!(id.starts_with("native-recap-") || id.starts_with("native-visual-"));
            assert_ne!(first, second);
            e.accept(answer(first, true), &token());
            assert!(events.take().is_empty());
            let Route::PlannerConsent(goal, None) = &e.task.as_ref().unwrap().route else {
                panic!()
            };
            assert_eq!(goal, "Draft A\n\nChanged while it ran: เปลี่ยนเป็น B");
            e.accept(answer(second, false), &token());
            let trace = events.take();
            assert_eq!(trace.len(), 1);
            assert_eq!(trace[0]["type"], "stopped");
            assert!(e.desktop.is_none() && e.task.is_none());
        }
    }

    #[test]
    fn read_acknowledgement_requires_an_uninterrupted_model_reply() {
        for result in ["done", "cancelled", "failed"] {
            let events = Events::default();
            let mut engine = local(&events, "guide");
            engine.accept(start("guide"), &token());
            prompt(&events);
            engine.accept(edit(), &token());
            prompt(&events);
            let mut task = engine.task.take().unwrap();
            task.waiting = None;
            task.changes.consented();
            let cancelled = Arc::new(AtomicBool::new(result == "cancelled"));
            let reply = if result == "failed" {
                Err("Offline failure")
            } else {
                Ok(Turn::Done("OK".into()))
            };
            assert_eq!(engine.planned(&mut task, reply, &cancelled), result == "cancelled");
            let trace = events.take();
            match result {
                "done" => {
                    assert_eq!(trace.len(), 2);
                    assert_eq!(trace[0]["type"], "steer");
                    assert_eq!(trace[0]["state"], "read");
                    assert_eq!(trace[1]["type"], "done");
                }
                "cancelled" => assert!(trace.is_empty()),
                _ => {
                    assert_eq!(trace.len(), 1);
                    assert_eq!(trace[0]["type"], "failed");
                }
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn only_selected_notes_require_panel_consent_and_a_revision_replaces_the_selection() {
        for mode in ["act", "dry", "guide"] {
            let events = Events::default();
            let mut e = local(&events, mode);
            let mut msg = start(mode);
            msg["notes"] = json!({"Draft":["Synthetic style"],"Other":["Unrelated entry"]});
            e.accept(msg, &token());
            let trace = events.borrow();
            let question = trace.last().unwrap()["question"].as_str().unwrap();
            assert!(question.contains("1 saved app note") && question.contains("ollama/offline-test"));
            assert!(!question.contains("Synthetic style") && !question.contains("Unrelated entry"));
            drop(trace);
            assert_eq!(
                e.task.as_ref().unwrap().notes.as_deref(),
                Some(&json!({"Draft":["Synthetic style"]}))
            );
            let old = prompt(&events);
            assert!(old.as_str().unwrap().starts_with("native-recap-"));
            let mut change = edit();
            change["notes"] = json!({"Draft":["Synthetic style"],"Other":["Unrelated entry"]});
            e.accept(change, &token());
            assert!(e.task.as_ref().unwrap().notes.is_none());
            assert!(!events.borrow().last().unwrap()["question"]
                .as_str()
                .unwrap()
                .contains("saved app"));
            let latest = prompt(&events);
            e.accept(answer(old, true), &token());
            assert!(events.take().is_empty());
            e.accept(answer(latest, false), &token());
            assert!(e.task.is_none());
        }
    }

    #[test]
    fn non_overlay_commands_cannot_supply_local_note_context() {
        let events = Events::default();
        let mut e = local(&events, "guide");
        e.local_bar = None;
        let mut msg = start("guide");
        msg["notes"] = json!({"Draft":["Synthetic style"]});
        e.accept(msg, &token());
        assert_eq!(events.take()[0]["type"], "failed");
        assert!(e.task.is_none());
    }

    #[test]
    fn paused_recap_retains_its_scope_and_revisions_wait_for_resume() {
        let events = Events::default();
        let mut e = local(&events, "guide");
        e.accept(json!({"dir":"command","type":"set_mode","mode":"guide"}), &token());
        e.accept(
            json!({"dir":"command","type":"follow_up","task":"one","text":"Draft A",
                        "ui":["confirm_picture"],"language":"th","previous_request":"Earlier task",
                        "previous_summary":"One line"}),
            &token(),
        );
        let old = prompt(&events);
        e.accept(json!({"type":"pause","task":"one"}), &token());
        events.take();
        for _ in 0..2 {
            e.accept(edit(), &token());
            let trace = events.take();
            assert_eq!(trace.len(), 1);
            assert_eq!(trace[0]["state"], "taken");
            assert!(e.task.as_ref().unwrap().paused);
        }
        e.accept(json!({"type":"resume","task":"one"}), &token());
        assert_eq!(events.borrow()[0]["type"], "resumed");
        assert!(events.borrow()[1]["question"]
            .as_str()
            .unwrap()
            .contains("previous request and summary"));
        let new = prompt(&events);
        assert_ne!(old, new);
        e.accept(answer(old, true), &token());
        assert!(events.take().is_empty());
        e.accept(answer(new, false), &token());
        assert!(e.task.is_none());
    }

    #[test]
    fn only_the_current_local_bar_can_change_a_plain_goal() {
        for (key, bad) in [
            ("dir", json!("event")),
            ("language", json!("ja")),
            ("language", Value::Null),
            ("background", json!(true)),
            ("mode", json!("act")),
            ("previous_request", json!("ignored")),
            ("ui", json!([])),
            ("text", json!(" ")),
            ("text", json!("data:image/not-a-picture")),
            ("text", json!("x".repeat(4080))),
            ("app_notes", json!({})),
        ] {
            let events = Events::default();
            let mut e = local(&events, "dry");
            e.accept(start("dry"), &token());
            prompt(&events);
            let mut change = edit();
            change[key] = bad;
            e.accept(change, &token());
            assert_eq!(events.take()[0]["state"], "not_taken");
            let task = e.task.as_ref().unwrap();
            assert!(task.paused && task.waiting.is_none() && task.changes.count == 0);
        }
        let events = Events::default();
        let mut e = local(&events, "dry");
        e.local_bar = None;
        e.accept(start("dry"), &token());
        prompt(&events);
        let mut other = edit();
        other["task"] = json!("another");
        e.accept(other, &token());
        assert!(events.take().is_empty());
        e.accept(edit(), &token());
        assert_eq!(events.take()[0]["state"], "not_taken");
    }

    #[test]
    fn a_changed_proposal_always_requires_a_new_independent_read() {
        let events = Events::default();
        let mut e = local(&events, "act");
        e.accept(start("act"), &token());
        let old = prompt(&events);
        // Simulate the checkpoint without allowing an actual model request.
        let planner = Planner::fixture_pending_input(&e.invocation);
        let task = e.task.as_mut().unwrap();
        task.route = Route::Model(Box::new(planner));
        task.observation = Some(("Notes".into(), Instant::now()));
        task.waiting.as_mut().unwrap().kind = Approval::Operation(Operation {
            stream: None,
            id: None,
            title: "Old proposal".into(),
            code: String::new(),
            data: json!({"version":1,"kind":"click","app":"Notes","x":2,"y":3}),
        });
        e.accept(edit(), &token());
        let renewed = prompt(&events);
        assert_ne!(old, renewed);
        assert!(e.task.as_ref().unwrap().observation.is_none());
        e.accept(answer(old, true), &token());
        assert!(events.take().is_empty());
        e.accept(answer(renewed.clone(), true), &token());
        let fresh = prompt(&events);
        assert_ne!(fresh, renewed);
        let task = e.task.as_ref().unwrap();
        let Some(Prompt {
            kind: Approval::Operation(op),
            ..
        }) = task.waiting.as_ref()
        else {
            panic!()
        };
        assert_eq!(op.data, json!({"version":1,"kind":"read","app":"Notes","view":"image"}));
        assert!(task.changes.unread && !task.changes.consent);
        e.accept(answer(fresh, false), &token());
        assert!(e.task.is_none() && e.desktop.is_none());
    }
}
