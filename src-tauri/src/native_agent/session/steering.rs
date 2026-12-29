//! A typed change stays inside its current overlay task. Never authorize
//! an old proposal, replay an interrupted action, or restart the budget.
use super::*;
use crate::native_agent::{
    follow_up_model,
    hosted::Origin,
    hosted_follow_up_model,
    planner::Resumed,
    preview_goal, reply, visual_handoff_profile, visual_model,
};

/// Changes of one task. Each needs an answer of its own.
pub(super) const CHANGES: u8 = 8;
pub(super) const NOT_APPLIED: &str = "Change not applied. Resume the original task or stop to start again.";

#[derive(Default)]
pub(super) struct Changes {
    count: u8,
    consent: bool,
    unread: bool,
    // The words the person has not agreed to share yet. Shown to them only.
    words: String,
}

impl Changes {
    pub(super) fn original(&self) -> bool {
        self.count == 0
    }

    pub(super) fn needs_consent(&self) -> bool {
        self.consent
    }

    pub(super) fn add(&mut self, text: &str) {
        if !self.words.is_empty() {
            self.words.push('\n');
        }
        self.words.push_str(text);
        self.count += 1;
        self.unread = true;
        self.consent = true;
    }

    pub(super) fn consented(&mut self) {
        self.consent = false;
        self.words.clear();
    }

    /// Comes before the question that shares the changed task.
    pub(super) fn notice(&self) -> Option<String> {
        self.consent
            .then(|| format!("The task now also says: “{}”.", self.words))
    }

    /// What a question about an MCP task says of the client. A task with the
    /// person's own words in it is no longer the client's (`RemoteHub::relay`).
    pub(super) fn client<'a>(&self, receives: &'a str) -> &'a str {
        if self.original() {
            receives
        } else {
            "The requests already made count. The MCP client no longer gets step titles, questions or the answer, only where the task stands."
        }
    }
}

// Every bar worker with a model of its own. Classic has a fixed set of steps.
pub(super) fn model(launch: &Invocation) -> Option<(&str, &str)> {
    follow_up_model(launch)
        .or_else(|| hosted_follow_up_model(launch))
        .or_else(|| visual_model(launch))
}

pub(super) fn instruction<'a>(tag: Option<&str>, msg: &'a Value) -> Option<&'a str> {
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
    // It is shown in the question, so nothing may reorder its letters there.
    let hidden = |c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    (preview_goal(text) && !text.contains(hidden)).then_some(text)
}

impl<F: Fn(String)> Engine<F> {
    // Every task with a planner. Its app, mode and permissions stay as they
    // are, and the changed words go nowhere before the person agrees.
    pub(super) fn takes_changes(&self) -> bool {
        !self.fake
            && !self.private
            && !self.classic
            && !self.scoped_drive
            && !self.background_read
            && !self.by_policy()
            && if self.local_bar.is_some() {
                model(&self.invocation).is_some() && (self.cloud.is_none() || self.direct_hosted())
            } else {
                self.handed_over()
            }
    }

    /// An MCP client asked for this task, and a planner here runs it. The
    /// Agent takes a change of it only from the bar.
    fn handed_over(&self) -> bool {
        if self.captures.is_some() {
            return false;
        }
        if self.cloud.is_some() {
            return self.hosted_worker().is_some_and(|worker| worker.origin == Origin::Handoff);
        }
        if self.text_handoff {
            self.text_origin()
        } else if self.dry_handoff {
            self.dry_origin()
        } else if self.background_handoff {
            self.background_origin()
        } else {
            self.visual_handoff && visual_handoff_profile(&self.invocation)
        }
    }

    /// Whether this task may take a change now.
    pub(super) fn steerable(&self, task: &Task) -> bool {
        self.takes_changes() && task.planning() && task.changes.count < CHANGES
    }

    /// The words of a change in its exact shape, without notes.
    pub(super) fn instructs<'a>(&self, msg: &'a Value) -> Option<&'a str> {
        // A request of an MCP client has no reply language of its own.
        let tag = match &self.local_bar {
            Some(_) => reply::language(&self.invocation)?.tag(),
            None => None,
        };
        instruction(tag, msg)
    }

    /// The words of a change that may be added, with the notes for them.
    fn checked<'a>(&self, msg: &'a mut Value) -> Option<(&'a str, Option<Box<Value>>)> {
        let selected = self.consume_notes(msg).ok()?;
        let text = self.instructs(msg)?;
        (self.scrubber.text(text) == text).then_some((text, selected))
    }

    pub(super) fn is_change(&self, msg: &Value) -> bool {
        self.checked(&mut msg.clone()).is_some()
    }

    pub(super) fn amend(&self, task: &mut Task, mut msg: Value) -> Option<()> {
        if !self.steerable(task) || task.id != msg["task"].as_str()? {
            return None;
        }
        let (text, selected) = self.checked(&mut msg)?;
        let goal = match &mut task.route {
            Route::PlannerConsent(goal, _) => goal,
            Route::Model(planner) => planner.editable()?.0,
            _ => return None,
        };
        // Match adoptedRequest in overlayState.ts. User text stays in the
        // JSON goal, never in a system instruction, approval or event.
        let revised = format!("{goal}\n\nChanged while it ran: {text}");
        if !preview_goal(&revised) || self.scrubber.text(&revised) != revised {
            return None;
        }
        // Until the model is asked with them, these words are no part of the request.
        let before = std::mem::replace(goal, revised);
        task.asked.get_or_insert(before);
        task.notes = selected;
        task.changes.add(text);
        Some(())
    }

    pub(super) fn change(&mut self, task: &mut Task, msg: Value, cancelled: &AtomicBool) -> bool {
        let words = msg["text"].clone();
        let taken = !interrupted(cancelled) && self.amend(task, msg).is_some();
        if !taken {
            self.steered(task, &words, false);
            return self.pause_for_review(task, NOT_APPLIED);
        }
        self.clear(task, "not_run", INTERRUPTED);
        // The step and the yes to its looks were for the task as it was.
        self.rest_walk(task);
        task.walk = None;
        self.steered(task, &words, true);
        task.paused || self.consent(task)
    }

    pub(super) fn change_question(&self, task: &Task) -> Option<String> {
        let (provider, name) = model(&self.invocation)?;
        if self.local_bar.is_none() || self.scrubber.text(name) != name {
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
        let app = self.only_app();
        if self.direct_hosted() {
            let question = self.hosted_question(task)?;
            return Some(format!("The requests already made count. {question}"));
        }
        let listed;
        let detail = if self.gives_lists() {
            listed = self.lists_detail(task);
            &listed
        } else if self.background_worker() {
            "Recent actions can include typed text. The latest approved image of the background window goes along even if covered. Each image and input needs separate approval."
        } else if self.private_bar() {
            "Only the selected Private app is used. The app name, recent actions with typed text and the latest approved image of it can go along. Each read and input needs separate approval."
        } else if self.visual() {
            "Recent actions can include typed text and the latest approved window image. Each read and input needs separate approval."
        } else if self.text_act() {
            "Recent actions can include typed text and short app captions. No screenshots or OCR. Each read and input needs separate approval."
        } else if self.local_guide(task) {
            "The steps shown and short app captions can go along. The next look needs separate approval. No input will be sent."
        } else {
            "Only short app captions may accompany recent actions. Each read needs approval. No input will be sent."
        };
        Some(format!("Share the updated task{prior} and up to {HISTORY} recent actions with {provider}/{name} on this PC? The local service may retain or forward data. The original limit of {MAX_TURNS} requests still applies.{app} {detail}"))
    }

    pub(super) fn review_change(&mut self, task: &mut Task, cancelled: &Arc<AtomicBool>) -> bool {
        task.changes.consented();
        let dry = self.dry_plan();
        let Route::Model(planner) = &mut task.route else {
            return false;
        };
        // The change replaces the notes too, also with none.
        if !dry {
            planner.set_notes(task.notes.take());
        } else {
            // A correction or resume starts the plan again under this new
            // yes. An earlier look at an app is not sent again.
            planner.plan_afresh();
            return self.plan(task, None, None, cancelled);
        }
        // Replace the discarded proposal. Even an approved correction
        // cannot send an old image or execute an earlier input.
        match planner.resume() {
            Ok(Resumed::Read(read)) => self.offer(task, None, None, read, cancelled),
            // No window was looked at yet, and this yes covers the request.
            Ok(Resumed::Ask) => self.plan(task, None, None, cancelled),
            Err(reason) => {
                self.end(task, reason);
                false
            }
        }
    }

    pub(super) fn read_changes(&self, task: &mut Task) {
        if task.changes.unread && !task.changes.consent {
            task.changes.unread = false;
            task.asked = None;
            self.event(task, "steer", json!({"state":"read"}));
        }
    }
}

#[cfg(all(test, any(feature = "qa-agent", not(feature = "qa-shell"))))]
mod profiles;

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
            assert!(!line.contains("Draft A") && !line.contains("Earlier task"));
            // Only the question about sharing the change shows its words.
            assert!(!line.contains("เปลี่ยน") || line.contains(r#""type":"confirm""#));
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
    fn a_long_change_is_shown_whole() {
        let events = Events::default();
        let mut e = local(&events, "dry");
        e.accept(start("dry"), &token());
        prompt(&events);
        let mut change = edit();
        // The task, the words between and this change fill the 16 KiB.
        let words = "x".repeat(REQUEST_BYTES - "Draft A\n\nChanged while it ran: ".len());
        change["text"] = json!(words);
        e.accept(change, &token());
        let trace = events.take();
        assert_eq!(trace[0]["state"], "taken");
        let question = trace.last().unwrap()["question"].as_str().unwrap();
        assert!(question.contains(&format!("“{words}”")), "{}", question.len());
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
            // With the task and the words between them it is one byte too long.
            ("text", json!("x".repeat(REQUEST_BYTES))),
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
