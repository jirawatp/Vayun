//! One authenticated MCP request. The marker stays on the worker, so
//! selecting the same local model never gives it bar or Drive permissions.
use super::*;
use crate::native_agent::{overlay_start, planner, text_handoff_profile};

impl<F: Fn(String)> Engine<F> {
    pub(super) fn text_origin(&self) -> bool {
        self.text_handoff
            && self.local_bar.is_none()
            && self.captures.is_none()
            && self.cloud.is_none()
            && !self.fake
            && !self.classic
            && !self.private
            && !self.scoped_drive
            && !self.background_read
            && !self.dry_handoff
            && !self.visual_handoff
            && !self.background_handoff
            && text_handoff_profile(&self.invocation)
    }

    pub(super) fn text_start(&self, command: &Value) -> bool {
        self.text_origin() && (overlay_start(command, "act") || overlay_start(command, "guide"))
    }

    pub(super) fn text_task(&self, task: &Task) -> bool {
        self.text_origin()
            && matches!(task.mode.as_str(), "act" | "guide")
            && task.notes.is_none()
            && match &task.route {
                Route::PlannerConsent(_, None) => true,
                Route::Model(planner) => !planner.has_recap() && !task.checking_plan(),
                _ => false,
            }
    }

    pub(super) fn text_question(&self, task: &Task) -> Option<String> {
        if !self.text_task(task) {
            return None;
        }
        let (provider, model) = planner::keyless_model(&self.invocation)?;
        if self.scrubber.text(model) != model {
            return None;
        }
        if self.gives_lists() {
            return self.lists_question(task);
        }
        if let Some(app) = &self.one_app {
            // Such a question stays on this PC. No client form shows it.
            let scope: String = if task.mode == "guide" {
                format!("Guide the person one step at a time. Up to {MAX_TURNS} requests may include the goal, the app name, the last {HISTORY} steps shown and short captions of its window. Reading it needs separate approval. No input.")
            } else {
                format!("Up to {MAX_TURNS} requests may include the goal, the app name, {HISTORY} recent actions with typed text and short captions of its window. Each read and input needs separate approval.")
            };
            let client = task.changes.client("The requesting MCP client receives step titles and the answer or summary.");
            return Some(format!(
                "Send this MCP task to {provider}/{model} on this PC and keep it to the selected Private app “{app}”? {scope} No images or OCR go to the model. The server may retain or forward data. {client}"
            ));
        }
        let scope = if task.mode == "guide" {
            format!("Guide the person one step at a time. Up to {MAX_TURNS} requests may include the goal, the last {HISTORY} steps shown and short foreground window captions. Reading an app needs separate approval. No input.")
        } else {
            format!("Up to {MAX_TURNS} requests may include the goal, {HISTORY} recent actions with typed text and short foreground window captions. Each read and input needs separate approval.")
        };
        let client = task.changes.client("The requesting MCP client receives step titles and the answer or summary. Client forms can show proposed text before approval.");
        Some(format!(
            "Send this MCP task to {provider}/{model} on this PC? {scope} No images or OCR go to the model. The server may retain or forward data. {client}"
        ))
    }

    // Core converts both an originating client form and a local button into
    // the same answer. The common handler still checks the task, random id,
    // expiry, cancellation and allow. No edit or alternate approval fields.
    // A change comes only from the bar, and voids the open question.
    pub(super) fn revoke_text_command(&mut self, msg: &Value) -> bool {
        let Some(task) = &self.task else { return false };
        let kind = msg["type"].as_str().unwrap_or_default();
        let allowed = match kind {
            "stop" | "pause" | "resume" => true,
            "follow_up" => msg["dir"] == "command" && msg["steer"] == true,
            "input_settings" => msg["background"] != true,
            "answer" => {
                msg["dir"] == "command"
                    && msg["allow"].is_boolean()
                    && msg.as_object().is_some_and(|obj| obj.len() == 5)
                    && (msg["allow"] == false || task.paused || task.walking() || input_monitor::armed())
            }
            _ => false,
        };
        if allowed && self.text_task(task) {
            return false;
        }
        if kind == "private_mode" {
            self.private = true;
        }
        if let Some(mut task) = self.task.take() {
            self.end(&mut task, RESTRICTED);
        }
        true
    }

    // Both offer and dispatch check this. The approved foreground read uses
    // image-only capture locally to establish a target, with no OCR. Only
    // its short scrubbed caption enters the conversation.
    pub(super) fn text_operation(&self, task: &Task, data: &Value) -> bool {
        // Only the session can put a read behind a step that gets to its app.
        if let Some(read) = data.get("then") {
            return data["kind"].as_str().is_some_and(reach::free)
                && data["app"] == read["app"]
                && read["kind"] == READ
                && self.text_operation(task, read);
        }
        self.text_task(task)
            && !task.changes.needs_consent()
            && matches!(task.route, Route::Model(_))
            && !task.paused
            && (planner::valid_action(data) || (self.gives_lists() && planner::listed_action(data)))
            && if data["kind"] == READ {
                let view = if self.gives_lists() { "tree" } else { "image" };
                data["view"] == view && (task.mode == "act" || task.steps == 0 || task.walk.is_some())
            } else {
                task.mode == "act"
            }
    }
}

#[cfg(all(
    test,
    windows,
    feature = "native-drive",
    any(feature = "qa-agent", not(feature = "qa-shell"))
))]
mod tests;
