//! A launcher policy can only narrow Private mode on a local bar task.
//! Session owns neither a model client nor a driver. The engine checks the
//! task and random question ID before delivering an answer, and invalidates
//! the question on pause, settings changes, interruption or stop.
use super::private_drive;
use crate::task_policy::{ReadView, TaskPolicy, BLOCKED, INVALID};
use std::ffi::OsStr;
use std::time::{Duration, Instant};

pub(crate) const NEW_TASK: &str = "VAYUN_TASK_POLICY covers one task. Restart Vayun for a new one.";
const NO_READ: &str = "No current approval for this read. Nothing was shared.";
const EXPIRY: Duration = Duration::from_secs(600);

enum State {
    Fresh,
    Active,
    Pending(Instant),
    Closed,
}

// No Clone or reset. The first task uses up this launcher's scope, and only
// its own follow-ups go on in it.
pub(crate) struct Session {
    policy: TaskPolicy,
    app: String,
    base: String,
    task: String,
    state: State,
}

impl Session {
    /// Resolve the chosen provider independently. A policy string never
    /// supplies an endpoint, a model name or permission to leave this PC.
    pub(crate) fn bind(raw: &OsStr, private_app: Option<&str>, base: &str, keyed: bool) -> Result<Self, &'static str> {
        let policy = TaskPolicy::parse(raw.to_str().ok_or(INVALID)?)?;
        let app = private_app.filter(|s| private_drive::valid_name(s)).ok_or(BLOCKED)?;
        // The origin is a literal loopback host, and the base is that origin and nothing else.
        policy.bind(Some(app), base, keyed)?;
        Ok(Self {
            policy,
            app: app.to_owned(),
            base: base.to_owned(),
            task: String::new(),
            state: State::Fresh,
        })
    }

    pub(crate) fn app(&self) -> &str {
        &self.app
    }

    pub(crate) fn views(&self) -> &[ReadView] {
        self.policy.views()
    }

    pub(crate) fn origin(&self) -> &str {
        self.policy.origin()
    }

    /// The first task, and no other after it. A question that is still open ends with the attempt.
    pub(crate) fn start(&mut self, task_id: &str) -> Result<(), &'static str> {
        self.revoke();
        if !matches!(self.state, State::Fresh)
            || task_id.is_empty()
            || task_id.len() > 256
            || task_id.trim() != task_id
            || task_id.chars().any(char::is_control)
        {
            return Err(NEW_TASK);
        }
        self.task = task_id.to_owned();
        self.state = State::Active;
        Ok(())
    }

    /// A follow-up of that first task. It inherits no answer.
    pub(crate) fn follow(&mut self, task_id: &str) -> Result<(), &'static str> {
        self.revoke();
        if !matches!(self.state, State::Active) || task_id != self.task {
            return Err(NEW_TASK);
        }
        Ok(())
    }

    /// Pass the original typed action before any JSON normalization. What the
    /// policy does not list is refused and opens nothing. A request beside an
    /// outstanding one ends the session.
    pub(crate) fn ask(&mut self, raw_json: &str) -> Result<String, &'static str> {
        if !matches!(self.state, State::Active) {
            self.stop();
            return Err(NO_READ);
        }
        let task = self.policy.bind(Some(&self.app), &self.base, false)?;
        let prompt = task.read_for_approval(raw_json)?;
        if prompt.app() != self.app || !self.policy.views().contains(&prompt.view()) {
            return Err(NO_READ);
        }
        let title = prompt.approval_title();
        self.state = State::Pending(Instant::now());
        Ok(title)
    }

    /// What this call would read, if the policy lists it. It opens no question.
    #[cfg(all(windows, feature = "native-runtime"))]
    pub(crate) fn checked(&self, raw_json: &str) -> Result<ReadView, &'static str> {
        let task = self.policy.bind(Some(&self.app), &self.base, false)?;
        let prompt = task.read_for_approval(raw_json)?;
        Ok(prompt.view())
    }

    /// Consume this specific prompt before capturing. Only the app selected
    /// in Private mode can be used, and only for the view that was asked.
    pub(crate) fn answer(&mut self, allow: bool) -> Result<&str, &'static str> {
        self.answer_at(allow, Instant::now())
    }

    fn answer_at(&mut self, allow: bool, now: Instant) -> Result<&str, &'static str> {
        let State::Pending(issued) = self.state else {
            return Err(NO_READ);
        };
        self.state = State::Active;
        if !allow
            || now
                .checked_duration_since(issued)
                .is_none_or(|elapsed| elapsed >= EXPIRY)
        {
            return Err(NO_READ);
        }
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
    fn only_a_valid_profile_for_a_matching_private_local_model() {
        assert_eq!(bind("").err(), Some(INVALID));
        for (actions, views) in [
            (r#"["tree"]"#, &[ReadView::Tree][..]),
            (r#"["image"]"#, &[ReadView::Image]),
            (r#"["image","tree"]"#, &[ReadView::Tree, ReadView::Image]),
        ] {
            let session = bind(&RAW.replace(r#"["image"]"#, actions)).unwrap();
            assert_eq!(
                (session.views(), session.app(), session.origin()),
                (views, "Notes", "http://localhost:11434")
            );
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
        // Also a server of the person's own on this PC, by the address that the policy names and no other.
        for origin in [
            "http://localhost:1234",
            "http://127.0.0.1:8080",
            "https://localhost:8443",
        ] {
            let raw = RAW.replace("http://localhost:11434", origin);
            for (base, allowed) in [
                (format!("{origin}/v1"), true),
                (format!("{origin}/api/v1"), false),
                (origin.to_owned(), false),
                ("http://192.168.1.4:8080/v1".into(), false),
            ] {
                let bound = Session::bind(OsStr::new(&raw), Some("Notes"), &base, false);
                assert_eq!(bound.is_ok(), allowed, "{base}");
            }
        }
        let away = RAW.replace("http://localhost:11434", "http://192.168.1.4:8080");
        let bound = Session::bind(OsStr::new(&away), Some("Notes"), "http://192.168.1.4:8080/v1", false);
        assert_eq!(bound.err(), Some(INVALID));
    }

    #[test]
    fn each_listed_view_has_its_own_question_and_no_other_view_has_one() {
        let tree = IMAGE.replace("image", "tree");
        for (actions, open) in [
            (r#"["tree"]"#, [true, false]),
            (r#"["image"]"#, [false, true]),
            (r#"["tree","image"]"#, [true, true]),
        ] {
            let mut session = bind(&RAW.replace(r#"["image"]"#, actions)).unwrap();
            session.start("task").unwrap();
            for ((read, open), words) in [tree.as_str(), IMAGE]
                .into_iter()
                .zip(open)
                .zip(["accessibility text", "screenshots"])
            {
                let title = session.ask(read);
                assert_eq!(title.is_ok(), open, "{actions} {read}");
                if let Ok(title) = title {
                    assert_eq!(
                        title,
                        format!("Share Notes {words} with the model at http://localhost:11434")
                    );
                }
                assert_eq!(session.answer(true).is_ok(), open);
            }
            assert!(session.ask(&IMAGE.replace("image", "both")).is_err());
        }
    }

    #[test]
    fn only_follow_ups_of_the_first_task_go_on_and_none_brings_an_answer_along() {
        let mut fresh = bind(RAW).unwrap();
        assert_eq!(fresh.follow("task"), Err(NEW_TASK));
        let mut session = started();
        session.ask(IMAGE).unwrap();
        session.follow("task").unwrap();
        assert_eq!(session.answer(true), Err(NO_READ));
        for other in ["other", "", "task ", "Task"] {
            assert_eq!(session.follow(other), Err(NEW_TASK));
            assert_eq!(session.start(other), Err(NEW_TASK));
        }
        // What was refused for another task takes nothing from the first one.
        session.follow("task").unwrap();
        session.ask(IMAGE).unwrap();
        assert_eq!(session.answer(true), Ok("Notes"));
        session.stop();
        assert_eq!(session.follow("task"), Err(NEW_TASK));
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
