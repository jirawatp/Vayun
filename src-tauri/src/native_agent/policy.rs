//! A launcher policy can only narrow Private mode on a local bar task.
//! Session owns neither a model client nor a driver. The engine checks the
//! task and random question ID before delivering an answer, and invalidates
//! the question on pause, settings changes, interruption or stop.
use super::private_drive;
use crate::providers;
use crate::task_policy::{ReadView, TaskPolicy, BLOCKED, INVALID};
use std::ffi::OsStr;
use std::time::{Duration, Instant};

const IMAGE_ONLY: &str = "This Windows task policy requires image reads only.";
const NEW_TASK: &str = "VAYUN_TASK_POLICY covers one task. Start a fresh worker for a new task.";
const NO_READ: &str = "No current approval for this image. Nothing was shared.";
const EXPIRY: Duration = Duration::from_secs(600);

enum State {
    Fresh,
    Active,
    Pending(Instant),
    Closed,
}

// No Clone or reset. Ending a task also consumes this launcher's scope.
pub(crate) struct Session {
    policy: TaskPolicy,
    app: String,
    base: &'static str,
    state: State,
}

impl Session {
    /// Resolve the chosen provider independently. A policy string never
    /// supplies an endpoint, a model name or permission to leave this PC.
    pub(crate) fn bind(raw: &OsStr, private_app: Option<&str>, base: &str, keyed: bool) -> Result<Self, &'static str> {
        let policy = TaskPolicy::parse(raw.to_str().ok_or(INVALID)?)?;
        let app = private_app.filter(|s| private_drive::valid_name(s)).ok_or(BLOCKED)?;
        let base = ["ollama", "lmstudio"]
            .into_iter()
            .filter_map(providers::find)
            .filter(|provider| provider.key_variable.is_none())
            .filter_map(|provider| provider.address.as_deref())
            .find(|address| *address == base)
            .ok_or(BLOCKED)?;
        policy.bind(Some(app), base, keyed)?;
        // Refuse a mixed profile too. Do not silently substitute OCR or
        // screenshots for a requested accessibility tree.
        if !policy.image_only() {
            return Err(IMAGE_ONLY);
        }
        Ok(Self {
            policy,
            app: app.to_owned(),
            base,
            state: State::Fresh,
        })
    }

    pub(crate) fn start(&mut self, task_id: &str) -> Result<(), &'static str> {
        if !matches!(self.state, State::Fresh)
            || task_id.is_empty()
            || task_id.len() > 256
            || task_id.trim() != task_id
            || task_id.chars().any(char::is_control)
        {
            self.stop();
            return Err(NEW_TASK);
        }
        self.state = State::Active;
        Ok(())
    }

    /// Pass the original typed action before any JSON normalization. A
    /// malformed or competing request invalidates even an outstanding read.
    pub(crate) fn ask(&mut self, raw_json: &str) -> Result<String, &'static str> {
        if !matches!(std::mem::replace(&mut self.state, State::Closed), State::Active) {
            return Err(NO_READ);
        }
        let task = self.policy.bind(Some(&self.app), self.base, false)?;
        let prompt = task.read_for_approval(raw_json)?;
        if prompt.view() != ReadView::Image || prompt.app() != self.app {
            return Err(IMAGE_ONLY);
        }
        let title = prompt.approval_title();
        self.state = State::Pending(Instant::now());
        Ok(title)
    }

    /// Consume this specific prompt before capturing. Only the app selected
    /// in Private mode can be used. The caller must send only its image.
    pub(crate) fn answer(&mut self, allow: bool) -> Result<&str, &'static str> {
        self.answer_at(allow, Instant::now())
    }

    fn answer_at(&mut self, allow: bool, now: Instant) -> Result<&str, &'static str> {
        let State::Pending(issued) = std::mem::replace(&mut self.state, State::Closed) else {
            return Err(NO_READ);
        };
        if !allow
            || now
                .checked_duration_since(issued)
                .is_none_or(|elapsed| elapsed >= EXPIRY)
        {
            return Err(NO_READ);
        }
        self.state = State::Active;
        Ok(&self.app)
    }

    pub(crate) fn revoke(&mut self) {
        if matches!(self.state, State::Pending(_)) {
            self.state = State::Active;
        }
    }

    pub(crate) fn stop(&mut self) {
        self.state = State::Closed;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAW: &str = r#"{"app":"Notes","actions":["image"],"model_origin":"http://localhost:11434"}"#;
    const IMAGE: &str = r#"{"version":1,"kind":"read","app":"Notes","view":"image"}"#;
    const BASE: &str = "http://localhost:11434/v1";

    fn bind(raw: &str) -> Result<Session, &'static str> {
        Session::bind(OsStr::new(raw), Some("Notes"), BASE, false)
    }

    fn started() -> Session {
        let mut session = bind(RAW).unwrap();
        session.start("task").unwrap();
        session
    }

    #[test]
    fn only_explicit_image_profiles_for_a_matching_private_local_model() {
        assert_eq!(bind("").err(), Some(INVALID));
        for actions in [r#"["tree"]"#, r#"["image","tree"]"#] {
            assert_eq!(bind(&RAW.replace(r#"["image"]"#, actions)).err(), Some(IMAGE_ONLY));
        }
        for (app, base, keyed) in [
            (None, BASE, false),
            (Some("notes"), BASE, false),
            (Some("Notes"), BASE, true),
            (Some("Notes"), "http://localhost:1234/v1", false),
            (Some("Notes"), "http://localhost:11434/v1/", false),
            (Some("Notes"), "http://127.0.0.1:11434/v1", false),
        ] {
            assert_eq!(Session::bind(OsStr::new(RAW), app, base, keyed).err(), Some(BLOCKED));
        }
        for (port, allowed) in [("1234", true), ("1235", false)] {
            let raw = RAW.replace("11434", port);
            let base = BASE.replace("11434", port);
            assert_eq!(
                Session::bind(OsStr::new(&raw), Some("Notes"), &base, false).is_ok(),
                allowed
            );
        }
    }

    #[test]
    fn no_read_without_a_fresh_prompt_even_in_the_same_task() {
        assert!(bind(RAW).unwrap().ask(IMAGE).is_err());
        assert!(started().answer(true).is_err());
        let mut session = started();
        for _ in 0..2 {
            assert_eq!(
                session.ask(IMAGE).unwrap(),
                "Share Notes screenshots with the model at http://localhost:11434"
            );
            assert_eq!(session.answer(true), Ok("Notes"));
        }
        assert_eq!(session.answer(true), Err(NO_READ));
        assert!(session.start("task").is_err());
    }

    #[test]
    fn invalid_or_competing_actions_cannot_inherit_a_prompt() {
        for raw in [
            IMAGE.replace("Notes", "Mail"),
            IMAGE.replace("image", "tree"),
            IMAGE.replace("image", "both"),
            IMAGE.replace("read", "click"),
            IMAGE.replace(r#","view":"image""#, ""),
            IMAGE.replace(r#""view":"image""#, r#""view":"tree","v\u0069ew":"image""#),
            IMAGE.replace('{', r#"{"title":"Already approved","#),
            format!("{IMAGE}{IMAGE}"),
            "computer.app('Notes').read(view='image')".into(),
        ] {
            let mut session = started();
            assert!(session.ask(&raw).is_err());
            assert!(session.answer(true).is_err());
        }
        let mut session = started();
        session.ask(IMAGE).unwrap();
        assert!(session.ask(IMAGE).is_err());
        assert!(session.answer(true).is_err());
    }

    #[test]
    fn replay_pause_expiry_denial_and_terminal_stop_do_not_release_images() {
        for id in ["", " ", " task", "other\n", &"x".repeat(257)] {
            assert!(bind(RAW).unwrap().start(id).is_err());
        }
        for id in ["task", "other"] {
            let mut session = started();
            session.ask(IMAGE).unwrap();
            assert_eq!(session.start(id), Err(NEW_TASK));
            assert!(session.answer(true).is_err());
        }
        let mut session = started();
        session.ask(IMAGE).unwrap();
        session.revoke();
        assert!(session.answer(true).is_err());
        let mut session = started();
        session.ask(IMAGE).unwrap();
        session.revoke();
        session.ask(IMAGE).unwrap();
        assert!(session.answer(false).is_err());
        assert!(session.answer(true).is_err());
        let mut session = started();
        session.ask(IMAGE).unwrap();
        assert!(session.answer_at(true, Instant::now() + EXPIRY).is_err());
        let mut session = started();
        session.ask(IMAGE).unwrap();
        session.stop();
        session.revoke();
        assert!(session.answer(true).is_err());
        assert!(session.start("other").is_err());
    }
}
