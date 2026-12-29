//! A step that names no app: one whole screen, or a click on something in its
//! picture. Each read asks for itself and says that everything visible there
//! goes along. Never in Private mode, for a task with one app, in the
//! background, in Guide or in a dry run, and never as part of another step.
use super::*;
use crate::native_agent::desktop::{self, whole};

const NOT_HERE: &str =
    "This task cannot see the whole screen. Read a window by the name of its app. No input was sent.";
const ALL: &str = "It shows every window there, the taskbar and any message that appears at that moment, not one app.";

impl<F: Fn(String)> Engine<F> {
    fn sees_screen(&self, task: &Task) -> bool {
        !self.private
            && !self.scoped_drive
            && self.private_scope().is_none()
            && !self.private_bar()
            && self.one_app.is_none()
            && !self.background_read
            && !self.background_planner()
            && !self.text_handoff
            && !self.gives_lists()
            && !self.preview_only()
            && !task.checking_plan()
            && (task.drive() || (task.mode == "act" && matches!(task.route, Route::Model(_)) && self.shows(task)))
    }

    /// The question for a step without the name of an app. None for every step that has one.
    pub(super) fn screen_question(
        &mut self,
        task: &Task,
        step: Option<&Value>,
        data: &Value,
    ) -> Option<Result<String, &'static str>> {
        let picture = whole(data);
        let kind = data["kind"].as_str()?;
        if self.fake || matches!(kind, LIST | reach::WAIT) || !(picture || data.get("app").is_none()) {
            return None;
        }
        // A client names nothing. The other name is only a planner's.
        if !self.sees_screen(task) || (task.drive() && data["app"] == desktop::WHOLE) {
            return Some(Err(NOT_HERE));
        }
        let seen = self
            .desktop
            .get_or_insert_with(|| Desktop::with_door(&self.invocation.cwd, self.door));
        if kind == READ {
            let about = match seen.ask_screen() {
                Ok(about) => self.scrubber.text(&about),
                Err(reason) => return Some(Err(reason)),
            };
            return Some(
                self.screen_share(task)
                    .ok_or(NOT_HERE)
                    .map(|[share, kept]| format!("Capture everything visible on {about} and {share}? {ALL}{kept}")),
            );
        }
        let (program, at) = match seen.under(data) {
            Ok((program, at)) => (self.scrubber.text(&program), at),
            Err(reason) => return Some(Err(reason)),
        };
        let mut shown = data.clone();
        if let (Some([x, y]), Some(fields)) = (at, shown.as_object_mut()) {
            // A planner counts in pixels of its picture. The person sees the place on the desktop.
            fields.remove("app");
            fields.insert("x".into(), x.into());
            fields.insert("y".into(), y.into());
        }
        let code = action::describe(&shown)?;
        let (point, unknown) = Desktop::at_point(self.desktop.as_ref(), data);
        let (risky, notes) = reach::details(data);
        let warning = caution(step, &code, point || risky);
        let place = match at {
            Some(_) => format!("on what is at this point of the screen now? {code} · goes to {program}"),
            None => format!("in the window in front? {code} · goes to {program}"),
        };
        let field = self.field_note(data);
        Some(Ok(format!(
            "{warning}Allow this one action {place}{unknown}{notes}{field}"
        )))
    }

    /// With whom the picture is shared, and what they may do with it.
    fn screen_share(&self, task: &Task) -> Option<[String; 2]> {
        if task.drive() {
            return Some(["share the picture with the MCP client".into(), String::new()]);
        }
        if self.hosted_pictures(task) {
            let to = self.recipient()?;
            let share = format!("send this one picture to {}{}", to.name, to.link());
            return Some([share, " The provider may keep it.".into()]);
        }
        let (provider, model) = crate::native_agent::visual_model(&self.invocation)?;
        let share = format!("send this one picture to {provider}/{model} on this PC");
        Some([share, " The server may retain or forward it.".into()])
    }
}
