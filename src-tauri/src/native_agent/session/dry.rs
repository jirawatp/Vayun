//! A Dry worker can display a proposal, never perform a step. It may look at
//! one app first, once, after a question of its own. Its model response is
//! reduced to words to show before reaching the UI.
use super::super::planner::Planned;
use super::*;

/// The first request, one with the look, and that one again if the model or its server cannot take it.
pub(super) const REQUESTS: usize = 3;
const LOOK: &str =
    " This is the only look of this dry run, and nothing is clicked or typed. If you say no, the plan is made without it.";

impl<F: Fn(String)> Engine<F> {
    pub(super) fn dry_plan(&self) -> bool {
        self.invocation
            .args
            .iter()
            .any(|flag| flag == "--local-dry" || flag == crate::native_agent::hosted::DRY)
    }

    pub(super) fn dry_origin(&self) -> bool {
        if self.dry_handoff {
            self.local_bar.is_none() && self.captures.is_none() && super::super::dry_handoff_config(&self.invocation)
        } else if let Some(worker) = self.hosted_worker() {
            let remote = worker.origin.remote();
            self.cloud.is_some() && self.captures.is_none() && remote == self.local_bar.is_none()
        } else {
            self.local_bar.is_some()
        }
    }

    pub(super) fn dry_model(&self) -> Option<String> {
        self.dry_origin().then_some(())?;
        if self.cloud.is_some() {
            return self.recipient().map(|to| to.name);
        }
        let (provider, model) = super::super::planner::overlay_model(&self.invocation, "--local-dry")?;
        let label = format!("{provider}/{model}");
        (self.scrubber.text(&label) == label).then_some(label)
    }

    /// The one thing a dry run may do on the desktop: a read, asked about like every other one.
    pub(super) fn dry_look(&self, task: &Task, id: Option<&str>, data: &Value) -> bool {
        self.dry_plan()
            && self.dry_origin()
            && !self.private
            && !self.fake
            && id.is_none()
            && task.mode == "dry"
            && !task.paused
            && !task.changes.needs_consent()
            && matches!(task.route, Route::Model(_))
            && data["kind"] == READ
            && data.get("then").is_none()
    }

    pub(super) fn dry_look_note(&self) -> &'static str {
        if self.dry_plan() {
            LOOK
        } else {
            ""
        }
    }

    /// What the question about the model says of that look, and what it would send.
    pub(super) fn dry_sends(&self, task: &Task) -> String {
        let what = if self.gives_lists() {
            format!("the text of its window: {}", self.list_text())
        } else if self.hosted_pictures(task) {
            "a picture of its window and a short caption".into()
        } else {
            "a short caption of its window and no picture".into()
        };
        format!("One look at an app may come first. It is asked about separately and would send {what}.")
    }

    /// The person said no to the look, or there is nothing to read. The yes for the model covers this request.
    pub(super) fn plan_unseen(&mut self, task: &mut Task, cancelled: &Arc<AtomicBool>) -> bool {
        self.invalidate(task);
        let Route::Model(planner) = &mut task.route else {
            return self.refuse(task, None, RESTRICTED);
        };
        planner.plan_unseen();
        self.simple(task, "thinking");
        self.plan(task, None, None, cancelled)
    }

    pub(super) fn dry_question(&self, task: &Task) -> Option<String> {
        let model = self.dry_model()?;
        let recap = match &task.route {
            Route::PlannerConsent(_, recap) => recap.is_some(),
            Route::Model(planner) => planner.has_recap(),
            _ => return None,
        };
        if self.dry_handoff {
            if recap || task.notes.is_some() {
                return None;
            }
            let client = task
                .changes
                .client("MCP can see the step titles and the requesting client receives the answer or summary.");
            return Some(format!(
                "Send this MCP request to {model} on this PC for one dry run? Up to {REQUESTS} requests. The service may retain or forward what it gets. {client} {} No input.{}",
                self.dry_sends(task),
                self.only_app()
            ));
        }
        let request = if task.changes.needs_consent() {
            "updated request"
        } else {
            "request"
        };
        let previous = if recap {
            " and the previous request and summary"
        } else {
            ""
        };
        Some(format!(
            "Send this {request}{previous} to {model} on this PC for one dry run? Up to {REQUESTS} requests. The local service may retain or forward what it gets. {} No input. Only the proposed steps or a text answer will be shown.{}",
            self.dry_sends(task),
            self.only_app()
        ))
    }

    /// The person at the bar reads the app, the kind and what each step is about. An MCP client, a voice and a task
    /// in Private mode get the title alone, as from the bridge.
    pub(super) fn display_plan(&mut self, task: &mut Task, steps: Vec<Planned>, cancelled: &AtomicBool) -> bool {
        if !self.dry_plan()
            || task.mode != "dry"
            || task.drive()
            || !self.dry_origin()
            || !(1..=16).contains(&steps.len())
        {
            self.end(task, RESTRICTED);
            return false;
        }
        let count = steps.len();
        let full = self.local_bar.is_some() && self.one_app.is_none() && !self.private;
        for step in steps {
            if interrupted(cancelled) {
                return true;
            }
            let clean = |text: &str| self.scrubber.text(text);
            let brief = step.brief(clean);
            task.steps += 1;
            self.follow_step(task, &brief);
            let title = if full { step.line(clean) } else { brief };
            self.show(task, "step", json!({"title":title,"n":task.steps,"dry":true}));
        }
        if interrupted(cancelled) {
            return true;
        }
        let noun = if count == 1 { "step" } else { "steps" };
        let unseen = matches!(&task.route, Route::Model(planner) if planner.unseen());
        let blind = if unseen {
            " The plan was made without a look at the app."
        } else {
            ""
        };
        self.done(task, &format!("Previewed {count} {noun}. No input was sent.{blind}"));
        false
    }
}
