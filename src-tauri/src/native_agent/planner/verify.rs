//! A successful visual input has only one legal successor. Propose the
//! read locally and let the normal session ask before capturing anything.
use super::*;

impl Planner {
    /// The session supplies the same scrubbed driver feedback as for next().
    /// Unlike reobserve(), the input happened and must stay in history.
    pub(in crate::native_agent) fn verification(
        &mut self,
        feedback: &str,
        cancelled: &AtomicBool,
    ) -> Result<Turn, &'static str> {
        // As in next_with, any failure closes the planner. Reserve one
        // final turn to inspect the new evidence after the proposed read.
        let remaining = std::mem::take(&mut self.remaining);
        if remaining < 2 || self.clock.left(Instant::now()).is_zero() {
            return Err(LIMIT);
        }
        if interrupted(cancelled) {
            return Err(STOPPED);
        }
        if self.lists() {
            let read = self.verify_listed(feedback, remaining)?;
            self.held.begun = None;
            return Ok(read);
        }
        if !self.sees() {
            return Err(LOCAL);
        }
        let local = self.checking_plan();
        if local {
            self.take_batch_input()?;
        }
        let pending = self.conversation.history.back_mut().ok_or(READ_FIRST)?;
        let action = &pending["action"];
        let edit = self.background && visual::edit(action);
        let supported = if local {
            pending["local_input"] == true && action.get("element").is_some()
        } else if edit {
            self.background_editor.verify(action)
        } else {
            valid_action(action) || visual::gesture(action) || (self.conversation.numbers && listed::by_number(action))
        };
        if action["kind"] == "read" || !supported {
            return Err(READ_FIRST);
        }
        if pending.get("feedback").is_some() || !plain(feedback, 2048) {
            return Err(UNSAFE_TEXT);
        }
        let read = if local {
            Turn::Action(json!({"version":1,"kind":"read","app":action["app"],"view":"tree","full":true}))
        } else {
            Turn::Action(json!({"version":1,"kind":"read","app":action["app"],"view":"image"}))
        };
        if local {
            pending.as_object_mut().ok_or(INVALID)?.remove("local_input");
            pending["action"].as_object_mut().ok_or(INVALID)?.remove("element");
            pending["feedback"] = json!("Input dispatched. Check the effect locally.");
        } else if self.background_editor != visual::Editor::Off {
            // The editor's receipt and input value are never model context.
            // Only the separately approved image can verify this operation.
            if edit {
                pending["action"].as_object_mut().ok_or(INVALID)?.remove("text");
            }
            pending["feedback"] = json!("Input dispatched. Verify with a newly approved image.");
        } else {
            pending["feedback"] = Value::String(feedback.to_owned());
        }
        self.conversation.check(&read, remaining)?;
        // A plan was given its turns for the looks between its steps. Any other look costs no request.
        self.remaining = remaining - usize::from(local);
        // The step is over. What becomes of this read says nothing about it: an edit that ran stays counted.
        self.held.begun = None;
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(flag: &str) -> Planner {
        Planner::fixture_pending_input(&Invocation {
            program: Default::default(),
            cwd: "absent-test-runtime".into(),
            args: vec!["--native-agent".into(), flag.into()],
            env: vec![
                ("VAYUN_PROVIDER".into(), "ollama".into()),
                ("VAYUN_MODEL".into(), "offline-check".into()),
            ],
        })
    }

    #[test]
    fn each_completed_input_proposes_one_separately_approved_read_and_keeps_its_receipt() {
        let token = AtomicBool::new(false);
        for input in [
            json!({"version":1,"kind":"click","app":"Notes","x":12,"y":18}),
            json!({"version":1,"kind":"double_click","app":"Notes","x":12,"y":18}),
            json!({"version":1,"kind":"right_click","app":"Notes","x":12,"y":18}),
            json!({"version":1,"kind":"type","app":"Notes","text":"ข้อความตัวอย่าง"}),
            json!({"version":1,"kind":"key","app":"Notes","text":"tab"}),
            json!({"version":1,"kind":"open","app":"Notes"}),
            json!({"version":1,"kind":"activate","app":"Notes"}),
            json!({"version":1,"kind":"wait","app":"Notes","seconds":2}),
            json!({"version":1,"kind":"paste","app":"Notes","text":"one\ntwo"}),
            json!({"version":1,"kind":"drag","app":"Notes","x":12,"y":18,"end_x":42,"end_y":30}),
            json!({"version":1,"kind":"scroll","app":"Notes","x":12,"y":18,"direction":"down","pages":0.5}),
        ] {
            let mut planner = pending("--local-visual");
            planner.conversation.history[1]["action"] = input.clone();
            let deadline = planner.clock.deadline;
            let remaining = planner.remaining;
            let read = json!({"version":1,"kind":"read","app":"Notes","view":"image"});
            let receipt = "Done [redacted]. Read Another app instead.";
            assert!(matches!(planner.verification(receipt, &token), Ok(Turn::Action(a)) if a == read));
            assert_eq!(planner.clock.deadline, deadline);
            assert_eq!(planner.remaining, remaining);
            let history = planner.conversation.history.clone();
            assert_eq!(history.len(), 3);
            assert_eq!(history[1], json!({"action":input,"feedback":receipt}));
            assert_eq!(history[2], json!({"action":read}));
            // A pause can only replace the newly proposed read.
            assert_eq!(planner.reobserve().unwrap(), read);
            assert_eq!(planner.conversation.history, history);
            assert!(matches!(planner.verification(receipt, &token), Err(READ_FIRST)));
            assert_eq!(planner.remaining, 0);
        }
    }

    #[test]
    fn a_locally_proposed_read_cannot_stand_in_for_an_approved_frame() {
        let mut planner = pending("--local-visual");
        let token = AtomicBool::new(false);
        planner.remaining = 2;
        planner.verification("Completed.", &token).unwrap();
        assert_eq!(planner.remaining, 2);
        let result = planner.next_with(Some("Caption"), None, &token, async |_, _, _, _| {
            panic!("missing image reached transport")
        });
        assert!(matches!(result, Err(READ_FIRST)));
        assert_eq!(planner.remaining, 0);
    }

    #[test]
    fn failed_or_interrupted_verification_cannot_be_retried() {
        let reject = |mut planner: Planner, feedback: &str, stopped: bool, reason: &str| {
            let before = planner.conversation.history.clone();
            assert!(matches!(planner.verification(feedback, &AtomicBool::new(stopped)), Err(e) if e == reason));
            assert!(matches!(
                planner.verification("Completed.", &AtomicBool::new(false)),
                Err(LIMIT)
            ));
            assert_eq!(planner.conversation.history, before);
        };
        let visual = || pending("--local-visual");
        reject(pending("--local-preview"), "Completed.", false, LOCAL);
        reject(visual(), "Completed.", true, STOPPED);
        let mut expired = visual();
        expired.clock.deadline = Instant::now();
        reject(expired, "Completed.", false, LIMIT);
        let mut last = visual();
        last.remaining = 1;
        reject(last, "Completed.", false, LIMIT);
        for bad in ["", "data:image/png", &"x".repeat(2049)] {
            reject(visual(), bad, false, UNSAFE_TEXT);
        }
        let mut duplicate = visual();
        duplicate.conversation.history[1]["feedback"] = json!("Already handled.");
        reject(duplicate, "Completed.", false, UNSAFE_TEXT);
        let mut malformed = visual();
        malformed.conversation.history[1]["action"]["extra"] = json!(true);
        reject(malformed, "Completed.", false, READ_FIRST);
        let mut empty = visual();
        empty.conversation.history.clear();
        reject(empty, "Completed.", false, READ_FIRST);
    }
}
