//! The task policy permits one user-requested read. There is no proposal
//! loop, action parser, steering, follow-up, history, OCR or remote route.
use super::*;
use crate::task_policy::BLOCKED;

fn image_action(app: &str) -> Value {
    json!({"version":1,"kind":"read","app":app,"view":"image"})
}

impl<F: Fn(String)> Engine<F> {
    pub(super) fn close_policy(&mut self) {
        if let Some(mut policy) = self.policy.take() {
            policy.revoke();
            policy.stop();
        }
    }

    pub(super) fn policy_start(&mut self, task: &mut Task, msg: &Value, cancelled: &AtomicBool) -> bool {
        let result = (|| {
            if self.private
                || self.local_bar.is_none()
                || self.fake
                || self.cloud.is_some()
                || self.dry_handoff
                || self.captures.is_some()
                || self.desktop.is_some()
                || !super::super::visual_start(msg)
                || interrupted(cancelled)
            {
                return Err(BLOCKED);
            }
            let goal = msg["text"].as_str().ok_or(BLOCKED)?;
            let app = self.invocation.args.get(2).ok_or(BLOCKED)?;
            let model = &self.invocation.env.get(1).ok_or(BLOCKED)?.1;
            if self.scrubber.text(goal) != goal
                || self.scrubber.text(app) != *app
                || self.scrubber.text(model) != *model
            {
                return Err(BLOCKED);
            }
            let policy = self.policy.as_mut().ok_or(BLOCKED)?;
            policy.start(&task.id)?;
            let title = policy.ask(&image_action(app).to_string())?;
            let question = format!("{title}? Send one foreground window image and this request to {model} on this PC. The server may retain or forward them. Read only. No input or follow-up.");
            Ok((goal.to_owned(), question))
        })();
        match result {
            Ok((goal, question)) => {
                self.simple(task, "thinking");
                self.say_model(task);
                self.tell_voice(task, &msg["text"]);
                self.confirmation(task, Approval::Policy(goal), question)
            }
            Err(reason) => {
                self.close_policy();
                self.end(task, reason);
                false
            }
        }
    }

    pub(super) fn policy_command(&mut self, task: &mut Task, msg: &Value, cancelled: &Arc<AtomicBool>) -> bool {
        if msg["type"] == "answer" && task.waiting.as_ref().is_some_and(|p| msg["id"] != p.id) {
            return true;
        }
        if let Some(keep) = self.once_waits(task, msg, cancelled) {
            return keep;
        }
        let id = msg["id"].as_str().unwrap_or_default();
        let approved = task.waiting.as_ref().is_some_and(|prompt| {
            matches!(prompt.kind, Approval::Policy(_))
                && msg["dir"] == "command"
                && msg["type"] == "answer"
                && msg["allow"] == true
                && msg["task"] == task.id
                && !self.private
                && !task.paused
                && input_monitor::armed()
                && !interrupted(cancelled)
                && prompt.issued.elapsed() < Duration::from_secs(600)
        });
        if msg["type"] == "answer" && self.yes_is_void(id, msg["allow"] == true, approved) {
            if let Some(prompt) = task.waiting.take() {
                return self.held_back(task, hold::Deferred::Ask(prompt));
            }
        }
        let Some(Prompt {
            kind: Approval::Policy(goal),
            ..
        }) = task.waiting.take()
        else {
            self.close_policy();
            self.end(task, BLOCKED);
            return false;
        };
        if msg["type"] == "follow_up" && msg["steer"] == true {
            self.steered(task, &msg["text"], false);
        }
        let app = self
            .policy
            .as_mut()
            .and_then(|p| p.answer(approved).ok())
            .map(str::to_owned);
        self.close_policy();
        let Some(app) = app else {
            self.simple(task, "stopped");
            return false;
        };
        self.simple(task, "thinking");
        let result = (|| {
            Desktop::wait_for_bar(cancelled)?;
            let image = Desktop::policy_image(&self.invocation.cwd, &app, &image_action(&app), cancelled)?;
            if interrupted(cancelled) {
                return Err(INTERRUPTED);
            }
            super::super::planner::read_only(&self.invocation, &goal, &app, image, cancelled)
        })();
        match result {
            Ok(summary) if !interrupted(cancelled) => self.done(task, &summary),
            Ok(_) => self.end(task, INTERRUPTED),
            Err(reason) => self.end(task, reason),
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model_ref::ModelRef, native_agent::policy_image, settings::Settings};
    use std::{cell::RefCell, ffi::OsStr, path::Path};

    #[test]
    fn only_one_private_request_and_no_capture_on_a_late_or_declined_answer() {
        let settings = Settings {
            model: ModelRef::parse("ollama/offline").unwrap(),
            private_mode: true,
            private_app: Some("Notes".into()),
            ..Settings::default()
        };
        let start = json!({"dir":"command","type":"start","task":"one","mode":"act","text":"summarize","ui":["confirm_picture"]});
        let raw = OsStr::new(r#"{"app":"Notes","actions":["image"],"model_origin":"http://localhost:11434"}"#);
        assert!(policy_image::launch(
            Path::new(""),
            raw,
            &Settings {
                private_mode: false,
                ..settings.clone()
            },
            &start
        )
        .is_none());
        let launch = policy_image::launch(Path::new(""), raw, &settings, &start).unwrap();
        let mut altered = launch.clone();
        altered
            .env
            .push(("VAYUN_API_BASE".into(), "http://localhost:11434/v1".into()));
        assert!(policy_image::bind(&altered, raw).is_err());
        let mut unsafe_start = start.clone();
        unsafe_start["notes"] = json!({"Notes":["sample"]});
        assert!(policy_image::launch(Path::new(""), raw, &settings, &unsafe_start).is_none());
        let events = RefCell::new(Vec::<Value>::new());
        let mut engine = Engine::new(launch.clone(), |line| {
            events.borrow_mut().push(serde_json::from_str(&line).unwrap())
        });
        engine.policy = Some(policy_image::bind(&launch, raw).unwrap());
        engine.local_bar = Some(Arc::new(|_| false));
        let token = Arc::new(AtomicBool::new(false));
        engine.accept(start.clone(), &token);
        let question = events.borrow().last().unwrap().clone();
        assert_eq!(question["type"], "confirm");
        assert!(question["question"].as_str().unwrap().contains("Notes screenshots"));
        engine.accept(
            json!({"dir":"command","type":"answer","task":"one","id":"expired","allow":true}),
            &token,
        );
        assert_eq!(events.borrow().len(), 3);
        assert_eq!(events.borrow()[1]["type"], "task_model");
        engine.accept(
            json!({"dir":"command","type":"answer","task":"one","id":question["id"],"allow":false}),
            &token,
        );
        assert_eq!(events.borrow().last().unwrap()["type"], "stopped");
        engine.accept(start, &token);
        assert_eq!(events.borrow().last().unwrap()["type"], "failed");
        assert!(engine.desktop.is_none() && engine.policy.is_none());
    }
}
