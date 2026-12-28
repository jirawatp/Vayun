//! The in-process worker receives origin capabilities from Agent, never
//! from a field on a command. Only a fresh direct request gets bar consent.
use super::{Engine, Invocation, Value};
use crate::native_agent;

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
    let handoff = launch.args.iter().any(|arg| arg == "--cloud-handoff");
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

    pub(super) fn valid_cloud_bar_start(&self, command: &Value) -> bool {
        if !self.cloud_bar() {
            return self.local_bar.is_none() || !self.invocation.args.iter().any(|flag| flag == "--cloud-handoff");
        }
        // Engine::new resolved only the built-in route. Do not read the
        // provider credential while preparing or displaying the prompt.
        self.cloud.is_some()
            && self.local_bar.is_some()
            && !self.dry_handoff
            && self.captures.is_none()
            && native_agent::visual_start(command)
            && self
                .invocation
                .env
                .get(1)
                .is_some_and(|(_, model)| self.scrubber.text(model) == model.as_str())
    }
}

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
        let mut worker = launch();
        worker.args[1] = "--realtime-bar".into();
        worker.env[0].1 = crate::brain::Brain::QwenOmni.id().into();
        worker.env[1].1 = crate::realtime::brain::QWEN_MODEL.into();
        assert!(admitted(&worker, true, false, false));
        assert!(!admitted(&worker, false, false, false));
        assert!(!admitted(&worker, true, true, false));
        assert!(!admitted(&worker, true, false, true));
        let name = format!("{}/{}", worker.env[0].1, worker.env[1].1);
        refusal(worker, &name);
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
        engine.local_bar = Some(Arc::new(|_| panic!("no cloud notes")));
        for (field, value) in [
            ("notes", json!({"A":["private note"]})),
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
        for part in [model_name, "16 paid requests", "typed text", "No screenshots or OCR"] {
            assert!(question.contains(part));
        }
        let decline = json!({"dir":"command","type":"answer","task":"t","id":prompt["id"],"allow":false});
        engine.accept(decline, &cancelled);
        assert_eq!(last()["type"], "stopped");
        engine.accept(request, &cancelled);
        assert_eq!(last()["type"], "confirm");
        assert_ne!(last()["id"], prompt["id"]);
        engine.accept(json!({"type":"input_settings","pause_on_input":false}), &cancelled);
        assert_eq!(last()["type"], "failed");
        assert!(engine.task.is_none() && engine.desktop.is_none());
    }
}
