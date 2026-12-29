//! A pause, a change or the person's hands can cut a model request, a read or
//! an input. Keep the conversation and charge what may have been received.
//! The planner goes on only from a fresh read, or from the person's yes to
//! ask the model again when it has not looked at any window yet.
use super::*;

const UNSURE: &str = "Interrupted. The input may already have been sent. Do not repeat it. Check the window first.";
const UNREAD: &str = "Interrupted before the result was read. Check the window first.";
/// For the model, whose answer proposed nothing.
const NOT_USED: &str =
    "Not used, and nothing was done. It was not one JSON object as the rules describe. Answer with that object alone.";

#[derive(Default)]
pub(super) struct Held {
    /// The budget before the request under way.
    pub(super) before: usize,
    /// It may have reached the model.
    pub(super) sent: bool,
    // A request was cut since the person last agreed to one.
    cut: bool,
    /// Its answer proposed nothing at all.
    pub(super) garbled: bool,
    /// When the last request left and how long it took, until the session has written it down.
    pub(super) call: Option<(Instant, Duration)>,
    // The approved step that began, so it never passes for a proposal.
    pub(super) begun: Option<Value>,
}

pub(in crate::native_agent) enum Resumed {
    Read(Value),
    /// Nothing was read yet. Ask the person before the model is asked again.
    Ask,
}

impl Planner {
    /// A request ended without an answer this task may act on. A paid model
    /// may have received it, so it counts. `next` leaves no budget otherwise.
    pub(in crate::native_agent) fn cut_off(&mut self) {
        let sent = std::mem::take(&mut self.held.sent);
        let before = std::mem::take(&mut self.held.before);
        if self.remaining == 0 {
            self.remaining = before.saturating_sub(usize::from(sent));
        }
        self.held.cut |= sent;
    }

    pub(in crate::native_agent) fn take_call(&mut self) -> Option<(Instant, Duration)> {
        self.held.call.take()
    }

    /// Said before the question that lets the model be asked again.
    pub(in crate::native_agent) fn cut_note(&self) -> Option<String> {
        if !self.held.cut {
            return None;
        }
        Some(format!(
            "The last request was interrupted and may have been received. It counts, so {} of {MAX_TURNS} requests are \
             left. ",
            self.remaining
        ))
    }

    /// The model answered, but proposed nothing, and nothing was done. The bridge told its models so and went on, so
    /// this does too: from a new look at the app, or after a new yes if there was none yet. The request counts. None
    /// for everything else, also for a step that is not allowed: that ends the task.
    pub(in crate::native_agent) fn answer_again(&mut self) -> Option<Resumed> {
        if self.dry || !std::mem::take(&mut self.held.garbled) {
            return None;
        }
        let cut = self.held.cut;
        self.cut_off();
        self.held.cut = cut;
        let next = self.resume().ok()?;
        self.conversation.unused = Some(NOT_USED);
        Some(next)
    }

    /// Said before the question that lets the model be asked again after such an answer.
    pub(in crate::native_agent) fn unused_note(&self) -> String {
        format!(
            "Vayun could not use the model's last answer. It counts, so {} of {MAX_TURNS} requests are left. ",
            self.remaining
        )
    }

    pub(in crate::native_agent) fn ask_agreed(&mut self) {
        self.held.cut = false;
    }

    /// Called just before the desktop runs an approved step.
    pub(in crate::native_agent) fn begin_step(&mut self, action: &Value) {
        self.held.begun = Some(action.clone());
    }

    /// The step was refused before any input. Tell the model why and look
    /// again. A step in a background window is dropped instead, and an edit is
    /// then no part of the promise about how many edits there are.
    pub(in crate::native_agent) fn step_not_sent(&mut self, reason: &str) -> Result<Resumed, &'static str> {
        let begun = self.held.begun.take();
        if self.background {
            if let Some(edit) = begun.filter(visual::edit) {
                self.background_editor.never_began(&listed::unplaced(&edit));
            }
        } else {
            if let Some(last) = self.conversation.history.back_mut() {
                if last["action"]["kind"] != "read" && last.get("feedback").is_none() {
                    last["feedback"] = json!(format!("Not run. No input was sent. {reason}"));
                }
            }
        }
        self.resume()
    }

    /// An edit in a background window may be left half done.
    pub(in crate::native_agent) fn editing(&self) -> bool {
        self.background && self.held.begun.as_ref().is_some_and(visual::edit)
    }

    pub(in crate::native_agent) fn take_notes(&mut self) -> Option<Box<Value>> {
        self.conversation.notes.take()
    }

    pub(in crate::native_agent) fn request_again(&self) -> (String, Option<Box<Recap>>) {
        let recap = self.conversation.previous.as_deref();
        (
            self.conversation.goal.clone(),
            recap.map(|recap| {
                Box::new(Recap {
                    request: recap.request.clone(),
                    summary: recap.summary.clone(),
                })
            }),
        )
    }

    /// Only for a planner whose steps were all reads. A guide starts over.
    pub(in crate::native_agent) fn forget_steps(&mut self) {
        if self.guide {
            self.conversation.history.clear();
        }
    }

    /// The next proposal after a hold: always a new read of the same app. An
    /// input that ran, or may have, stays in the history and is never offered
    /// again by itself. An earlier look at the window is taken again.
    pub(in crate::native_agent) fn resume(&mut self) -> Result<Resumed, &'static str> {
        self.check_budget()?;
        self.cancel_batch();
        let begun = self.held.begun.take();
        // Without an app there is nothing to read again. The names of running
        // apps may be old by now, and the model can ask for them again.
        if self.conversation.last_app().is_none() {
            self.conversation.history.clear();
        }
        let Some(last) = self.conversation.history.back_mut() else {
            return Ok(Resumed::Ask);
        };
        let action = &last["action"];
        let ran = last.get("feedback").is_some() || begun.as_ref() == Some(action);
        if action["kind"] == "guide" {
            return self.step_left().map(Resumed::Read);
        }
        if action["kind"] == "read" {
            if let Some(item) = last.as_object_mut() {
                item.remove("feedback");
            }
        } else if ran {
            return self.look_after_input();
        }
        self.reobserve().map(Resumed::Read)
    }

    // As in verification(): the input stays, its values and the editor's
    // receipt do not, and one turn is kept for the model to see the result.
    fn look_after_input(&mut self) -> Result<Resumed, &'static str> {
        let remaining = std::mem::take(&mut self.remaining);
        let last = self.conversation.history.back_mut().ok_or(READ_FIRST)?;
        let known = last.get("feedback").is_some();
        if last["local_input"] == true || (self.background && visual::edit(&last["action"])) {
            last.as_object_mut().ok_or(INVALID)?.remove("local_input");
            let action = last["action"].as_object_mut().ok_or(INVALID)?;
            action.remove("element");
            if self.background {
                action.remove("text");
            }
            let unsent = last["feedback"]
                .as_str()
                .is_some_and(|text| text.starts_with("Not run."));
            if !unsent {
                last["feedback"] = json!(if known { UNREAD } else { UNSURE });
            }
        } else if !known {
            last["feedback"] = json!(UNSURE);
        }
        let app = self.conversation.last_app().ok_or(READ_FIRST)?;
        let read = self.conversation.look(&app);
        self.conversation.check(&Turn::Action(read.clone()), remaining)?;
        self.remaining = remaining - 1;
        Ok(Resumed::Read(read))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planner(flag: &str) -> Planner {
        let launch = Invocation {
            program: Default::default(),
            cwd: "absent-test-runtime".into(),
            args: vec!["--native-agent".into(), flag.into()],
            env: vec![
                ("VAYUN_PROVIDER".into(), "ollama".into()),
                ("VAYUN_MODEL".into(), "offline-check".into()),
            ],
        };
        Planner::new(&launch, "Check Notes").unwrap()
    }

    fn read() -> Value {
        json!({"version":1,"kind":"read","app":"Notes","view":"image"})
    }

    fn click() -> Value {
        json!({"version":1,"kind":"click","app":"Notes","x":12,"y":18})
    }

    fn fresh(planner: &mut Planner) -> bool {
        matches!(planner.resume(), Ok(Resumed::Read(action)) if action == read())
    }

    #[test]
    fn a_cut_request_is_charged_and_its_late_reply_is_not_used() {
        for reply in [true, false] {
            let mut planner = planner("--local-visual");
            let deadline = planner.deadline();
            let token = AtomicBool::new(false);
            let cut = planner.next_with(None, None, &token, async |_, _, _, stop| {
                stop.store(true, std::sync::atomic::Ordering::Release);
                if reply {
                    return Ok(Turn::Done("Done in the meantime".into()));
                }
                std::future::pending().await
            });
            assert!(matches!(cut, Err(STOPPED)));
            planner.cut_off();
            assert_eq!(planner.remaining, MAX_TURNS - 1);
            assert_eq!(planner.deadline(), deadline);
            let note = planner.cut_note().unwrap();
            assert!(note.contains(&format!("{} of {MAX_TURNS} requests are left", MAX_TURNS - 1)) && planner.conversation.history.is_empty());
            assert!(matches!(planner.resume(), Ok(Resumed::Ask)));
            assert_eq!(planner.remaining, MAX_TURNS - 1);
        }
    }

    #[test]
    fn the_last_cut_request_leaves_nothing_to_resume() {
        let mut planner = planner("--local-act");
        planner.remaining = 1;
        planner.held.before = std::mem::take(&mut planner.remaining);
        planner.held.sent = true;
        planner.cut_off();
        assert_eq!(planner.remaining, 0);
        assert!(matches!(planner.resume(), Err(LIMIT)));
    }

    #[test]
    fn a_pause_before_the_request_left_costs_nothing() {
        let mut planner = planner("--local-visual");
        let token = AtomicBool::new(true);
        let result = planner.next_with(None, None, &token, async |_, _, _, _| panic!("nothing may be sent"));
        assert!(matches!(result, Err(STOPPED)));
        planner.cut_off();
        assert_eq!(planner.remaining, MAX_TURNS);
        assert!(planner.cut_note().is_none() && matches!(planner.resume(), Ok(Resumed::Ask)));
    }

    #[test]
    fn an_earlier_look_is_taken_again_and_an_unsent_step_is_dropped() {
        for last in [
            json!({"action":read()}),
            json!({"action":read(),"feedback":"Old caption"}),
            json!({"action":click()}),
        ] {
            let mut planner = planner("--local-visual");
            planner.conversation.history.push_back(last);
            assert!(fresh(&mut planner) && fresh(&mut planner));
            assert_eq!(planner.conversation.history, [json!({"action":read()})]);
            assert_eq!(planner.remaining, MAX_TURNS);
        }
        let mut planner = planner("--local-visual");
        planner.conversation.history.push_back(json!({"action":click()}));
        planner.begin_step(&click());
        assert!(matches!(planner.step_not_sent("Window moved."), Ok(Resumed::Read(next)) if next == read()));
        let told = json!({"action":click(),"feedback":"Not run. No input was sent. Window moved."});
        assert_eq!(planner.conversation.history, [told, json!({"action":read()})]);
    }

    #[test]
    fn an_input_that_may_have_run_stays_and_only_a_new_read_follows_it() {
        for (feedback, note) in [(None, UNSURE), (Some("Clicked."), "Clicked.")] {
            let mut planner = planner("--local-visual");
            let mut last = json!({"action":click()});
            if let Some(text) = feedback {
                last["feedback"] = json!(text);
            }
            planner.conversation.history.push_back(last);
            planner.begin_step(&click());
            assert!(fresh(&mut planner));
            let expected = [json!({"action":click(),"feedback":note}), json!({"action":read()})];
            assert_eq!(planner.conversation.history, expected);
            assert_eq!(planner.remaining, MAX_TURNS - 1);
            assert!(fresh(&mut planner), "a second pause replaces only the read");
            assert_eq!(planner.conversation.history, expected);
        }
    }

    #[test]
    fn a_list_or_an_opened_app_leads_to_a_read_only_of_a_known_app() {
        let list = json!({"version":1,"kind":"list_apps"});
        let seen = json!({"action":read(),"feedback":"Old caption"});
        let run = |history: Vec<Value>, begun: Option<&Value>| {
            let mut planner = planner("--local-visual");
            planner.conversation.history.extend(history);
            if let Some(action) = begun {
                planner.begin_step(action);
            }
            let next = planner.resume().unwrap();
            (matches!(next, Resumed::Ask), planner.conversation.history)
        };
        // Names alone are no reason to read anything. The person is asked first.
        for item in [json!({"action":list}), json!({"action":list,"feedback":"Running apps: \"Notes\""})] {
            assert_eq!(run(vec![item], None), (true, [].into()));
        }
        let (ask, history) = run(vec![seen.clone(), json!({"action":list})], None);
        assert!(!ask && history == [seen.clone(), json!({"action":read()})]);
        let listed = json!({"action":list,"feedback":"Running apps: \"Notes\""});
        let (ask, history) = run(vec![seen.clone(), listed.clone()], None);
        assert!(!ask && history == [seen, listed, json!({"action":read()})]);
        // An app that may be opening is not opened a second time by itself.
        let open = json!({"version":1,"kind":"open","app":"Notes"});
        let (ask, history) = run(vec![json!({"action":open})], Some(&open));
        assert!(!ask && history == [json!({"action":open,"feedback":UNSURE}), json!({"action":read()})]);
    }

    #[test]
    fn a_plan_step_leaves_no_label_or_queue_behind() {
        let mut planner = planner("--local-visual");
        let input = json!({"version":1,"kind":"click","app":"Notes","element":3});
        planner
            .conversation
            .history
            .push_back(json!({"action":input,"local_input":true}));
        planner.begin_step(&input);
        assert!(fresh(&mut planner) && !planner.checking_plan());
        assert_eq!(
            planner.conversation.history[0],
            json!({"action":{"version":1,"kind":"click","app":"Notes"},"feedback":UNSURE})
        );
    }
}
