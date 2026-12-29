//! The in-process worker receives origin capabilities from Agent, never
//! from a field on a command. A follow-up must match this worker's last
//! completed turn. The proof carries no prior permission or observation.
use super::{Engine, Invocation, Value};
#[cfg(all(windows, feature = "native-runtime"))]
use crate::native_agent::conversation::STOPPED;
use crate::native_agent::{self, hosted};

#[cfg(all(windows, feature = "native-runtime"))]
pub(super) struct Completion([u8; 32]);

#[cfg(all(windows, feature = "native-runtime"))]
impl Completion {
    // Retain a single digest rather than a second copy of the conversation.
    // Lengths make boundaries unambiguous, even for multiline summaries.
    fn new(launch: &Invocation, task: &str, request: &str, summary: &str) -> Option<Self> {
        native_agent::hosted_follow_up_model(launch)?;
        let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
        let mut add = |part: &str| {
            hash.update(&(part.len() as u64).to_be_bytes());
            hash.update(part.as_bytes());
        };
        // The mode is among the arguments. The address of a custom server is among the values.
        launch.args.iter().for_each(|part| add(part));
        launch.env.iter().for_each(|(_, part)| add(part));
        [task, request, summary].into_iter().for_each(add);
        Some(Self(hash.finish().as_ref().try_into().ok()?))
    }

    fn matches(&self, launch: &Invocation, command: &Value) -> Option<bool> {
        let (request, summary) = (
            command["previous_request"].as_str()?,
            command["previous_summary"].as_str()?,
        );
        // The page goes on from a stopped task under a new id. The Agent has
        // checked that it named the stopped one.
        let task = if summary == STOPPED {
            ""
        } else {
            command["task"].as_str()?
        };
        Some(self.0 == Self::new(launch, task, request, summary)?.0)
    }
}

// Check the complete invocation before the worker strips unused variables.
// Neither cloud origin has access to a Drive capture lease or Dry worker.
pub(in crate::native_agent) fn admitted(
    launch: &Invocation,
    local_bar: bool,
    dry_handoff: bool,
    captures: bool,
) -> bool {
    let bar = launch
        .args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--cloud-bar" | "--realtime-bar"));
    let handoff = launch
        .args
        .iter()
        .any(|arg| arg == "--cloud-handoff" || arg == hosted::REALTIME_HANDOFF);
    if !bar && !handoff {
        return true;
    }
    bar != handoff && bar == local_bar && !dry_handoff && !captures && native_agent::supports_cloud(launch)
}

impl<F: Fn(String)> Engine<F> {
    pub(super) fn cloud_bar(&self) -> bool {
        self.invocation
            .args
            .iter()
            .any(|flag| matches!(flag.as_str(), "--cloud-bar" | "--realtime-bar"))
    }

    pub(super) fn direct_hosted(&self) -> bool {
        self.cloud.is_some()
            && self.local_bar.is_some()
            && !self.dry_handoff
            && !self.visual_handoff
            && !self.background_handoff
            && !self.classic
            && !self.fake
            && !self.private
            && self.captures.is_none()
            && native_agent::hosted_follow_up_model(&self.invocation).is_some_and(|(id, _)| self.cloud == Some(id))
            && self.recipient().is_some()
    }

    pub(super) fn valid_cloud_bar_start(&self, command: &Value, mode: &str, hosted: bool) -> bool {
        let Some(worker) = self.hosted_worker() else {
            // A misplaced marker is refused, never ignored.
            return !self.invocation.args.iter().any(|flag| {
                matches!(
                    flag.as_str(),
                    "--cloud-bar"
                        | "--realtime-bar"
                        | "--cloud-handoff"
                        | hosted::REALTIME_HANDOFF
                        | hosted::GUIDE
                        | hosted::DRY
                        | hosted::PICTURES
                        | hosted::CONTROLS
                )
            });
        };
        if worker.mode.name() != mode {
            return false;
        }
        if worker.origin.remote() {
            // Agent removed the person's notes and the app in front. None of them may arrive another way.
            return self.cloud.is_some()
                && self.local_bar.is_none()
                && command["type"] == "start"
                && ["notes", "front_app", "language", "previous_request", "previous_summary"]
                    .iter()
                    .all(|key| command.get(key).is_none());
        }
        // Neither path resolves a credential. Check the entire command
        // after consuming the bar's verified language marker.
        self.direct_hosted()
            && (native_agent::overlay_start(command, mode) || (hosted && super::follow_up::fields(command).is_some()))
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    pub(super) fn completed_turn(&self, task: &super::Task, summary: &str) -> Option<Completion> {
        let request = task.asked()?;
        let same = self
            .hosted_worker()
            .is_some_and(|worker| worker.mode.name() == task.mode);
        if !same || task.waiting.is_some() || !self.direct_hosted() {
            return None;
        }
        let task = if summary == STOPPED { "" } else { &task.id };
        Completion::new(&self.invocation, task, request, summary)
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    pub(super) fn awaiting_hosted_follow_up(&self, msg: &Value) -> bool {
        // The only allowed sequence is the end -> set_mode(this worker's) -> follow_up.
        // Settings, a stop, another mode or an intervening command revoke it.
        let Some(worker) = self.hosted_worker() else {
            return false;
        };
        if self.task.is_some() || msg["dir"] != "command" {
            return false;
        }
        if self.follow_mode {
            return msg["type"] == "follow_up" && self.mode == worker.mode.name();
        }
        msg["type"] == "set_mode"
            && msg["mode"] == worker.mode.name()
            && msg
                .get("background")
                .is_none_or(|v| v == false || (v == true && worker.background.is_some()))
            && msg.as_object().is_some_and(|fields| {
                fields
                    .keys()
                    .all(|k| matches!(k.as_str(), "dir" | "type" | "mode" | "background"))
            })
    }

    pub(super) fn take_hosted_follow_up(&mut self, command: &Value) -> bool {
        #[cfg(all(windows, feature = "native-runtime"))]
        {
            self.completed.take().is_some_and(|proof| {
                self.follow_mode
                    && self.awaiting_hosted_follow_up(command)
                    && proof.matches(&self.invocation, command) == Some(true)
            })
        }
        #[cfg(not(all(windows, feature = "native-runtime")))]
        {
            let _ = command;
            false
        }
    }
}

#[cfg(all(test, windows, feature = "native-runtime"))]
mod recap;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_ref::ModelRef;

    fn launch() -> Invocation {
        Invocation {
            program: Default::default(),
            cwd: Default::default(),
            args: vec!["--native-agent".into(), "--cloud-bar".into()],
            env: ModelRef::parse("openai/chosen-model").unwrap().env().into(),
        }
    }

    #[test]
    fn cloud_bar_origin_is_disjoint_from_handoff_drive_and_dry() {
        let mut worker = launch();
        let enabled = cfg!(all(windows, feature = "native-runtime"));
        assert_eq!(admitted(&worker, true, false, false), enabled);
        assert!(!admitted(&worker, false, false, false));
        assert!(!admitted(&worker, true, true, false));
        assert!(!admitted(&worker, true, false, true));
        worker.args.push("--cloud-handoff".into());
        assert!(!admitted(&worker, true, false, false));
        assert!(!admitted(&worker, false, false, false));
        worker.args.remove(1);
        assert!(admitted(&worker, false, false, false));
        assert!(!admitted(&worker, true, false, false));
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn cloud_bar_decline_or_revocation_cannot_reuse_consent_or_read_a_key() {
        refusal(launch(), "openai/chosen-model");
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn realtime_bar_rechecks_approval_and_rejects_every_nonlocal_origin() {
        use crate::brain::Brain;
        for (brain, name) in [
            (Brain::QwenOmni, "qwen-omni/qwen3.8-omni-flash-realtime"),
            (Brain::GeminiLive, "gemini-live/gemini-4-live at Google"),
        ] {
            let mut worker = launch();
            worker.args[1] = "--realtime-bar".into();
            worker.env[0].1 = brain.id().into();
            worker.env[1].1 = native_agent::hosted::brain_model(brain).into();
            assert!(admitted(&worker, true, false, false));
            assert!(!admitted(&worker, false, false, false));
            assert!(!admitted(&worker, true, true, false));
            assert!(!admitted(&worker, true, false, true));
            // A brain never runs under the name of the other one's model.
            let mut swapped = worker.clone();
            swapped.env[1].1 = native_agent::hosted::brain_model(match brain {
                Brain::QwenOmni => Brain::GeminiLive,
                Brain::GeminiLive => Brain::QwenOmni,
            })
            .into();
            assert!(!admitted(&swapped, true, false, false));
            refusal(worker, name);
        }
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    fn refusal(worker: Invocation, model_name: &str) {
        use crate::mcp_native::scrub::Scrubber;
        use serde_json::json;
        use std::cell::RefCell;
        use std::sync::{atomic::AtomicBool, Arc, LazyLock};

        let cancelled = Arc::new(AtomicBool::new(false));
        let events = RefCell::new(Vec::<Value>::new());
        let mut engine = Engine::new(worker, |s| events.borrow_mut().push(serde_json::from_str(&s).unwrap()));
        engine.scrubber = LazyLock::new(Scrubber::fixture);
        engine.key_available = |_| panic!("approval must precede credential lookup");
        let last = || events.borrow().last().unwrap().clone();
        let request =
            json!({"dir":"command","type":"start","task":"t","mode":"act","text":"inspect A","ui":["confirm_picture"]});
        engine.accept(request.clone(), &cancelled);
        assert_eq!(last()["type"], "failed");
        engine.local_bar = Some(Arc::new(|_| panic!("no notes before approval")));
        for (field, value) in [
            ("notes", json!({"A":["private\nnote"]})),
            ("front_app", json!("A")),
            ("language", json!("th")),
            ("type", json!("drive")),
            ("type", json!("follow_up")),
            ("mode", json!("guide")),
            ("ui", json!([])),
            ("background", json!(true)),
            ("steer", json!(true)),
            ("previous_summary", json!("prior task")),
        ] {
            let mut invalid = request.clone();
            invalid[field] = value;
            events.borrow_mut().clear();
            engine.accept(invalid, &cancelled);
            assert_eq!(last()["type"], "failed");
            assert!(engine.task.is_none());
        }
        engine.accept(request.clone(), &cancelled);
        let prompt = last();
        assert_eq!(prompt["type"], "confirm");
        assert!(prompt["id"].as_str().unwrap().starts_with("native-private-"));
        let question = prompt["question"].as_str().unwrap();
        let requests = format!("{} paid requests", super::super::MAX_TURNS);
        for part in [model_name, &requests, "typed text", "No screenshots or OCR"] {
            assert!(question.contains(part));
        }
        let decline = json!({"dir":"command","type":"answer","task":"t","id":prompt["id"],"allow":false});
        engine.accept(decline, &cancelled);
        assert_eq!(last()["type"], "stopped");
        engine.accept(request, &cancelled);
        assert_eq!(last()["type"], "confirm");
        assert_ne!(last()["id"], prompt["id"]);
        // The switches change no destination. The question goes, and the task
        // waits for Resume, which asks again.
        let open = last();
        engine.accept(json!({"type":"input_settings","pause_on_input":false}), &cancelled);
        let stale = json!({"dir":"command","type":"answer","task":"t","id":open["id"],"allow":true});
        engine.accept(stale.clone(), &cancelled);
        assert!(events.borrow().iter().any(|event| event["type"] == "paused"));
        assert!(engine.task.as_ref().unwrap().paused);
        engine.accept(json!({"type":"resume","task":"t"}), &cancelled);
        assert_eq!(last()["type"], "confirm");
        assert!(last()["id"] != open["id"] && last()["question"].as_str().unwrap().contains(model_name));
        engine.accept(stale, &cancelled);
        assert_eq!(last()["type"], "confirm");
        engine.accept(json!({"type":"private_mode","on":true}), &cancelled);
        assert_eq!(last()["type"], "failed");
        assert!(engine.task.is_none() && engine.desktop.is_none());
    }
}
