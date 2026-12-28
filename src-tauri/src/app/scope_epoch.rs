//! A bridge reply identifies its step, not the task, socket or settings.
//! Namespace the bridge id after revocation so that reusing even the same
//! client task and step cannot claim an old reply, form or capture lease.
use super::Settings;
use std::collections::HashMap;

pub(super) fn changed(before: &Settings, after: &Settings) -> bool {
    // A covered window and a foreground window grant different access.
    // Revoke both pending questions and replies before saving either change.
    before.shared_app() != after.shared_app()
        || before.mcp_enabled != after.mcp_enabled
        || (cfg!(windows) && before.background_input != after.background_input)
        // What a worker may ask of other programs is fixed when it starts.
        || before.sees_pixels_only() != after.sees_pixels_only()
}

// Without the bridge a conversation has a worker of its own. No task is chosen
// by these settings, so a change of them ends the conversation and no task.
#[cfg(all(windows, feature = "native-runtime"))]
fn apart_from_voice(before: &Settings, after: &Settings) -> Settings {
    Settings {
        voice_on: before.voice_on, voice_source: before.voice_source,
        voice_approvals: before.voice_approvals, early_start: before.early_start,
        ..after.clone()
    }
}

// The same conditions fence an unclaimed request and revoke an admitted
// worker. A change followed by a quick switch back still expires the claim.
pub(super) fn planner_changed(before: &Settings, after: &Settings) -> bool {
    #[cfg(all(windows, feature = "native-runtime"))]
    let after = &apart_from_voice(before, after);
    before.model != after.model || before.private_mode != after.private_mode
        // The consent named this server. A new address is a new recipient, and gets no key by an old approval.
        || (after.model.provider == "custom" && before.custom_address != after.custom_address)
        || before.shared_app() != after.shared_app()
        || before.background_input != after.background_input || before.language != after.language
        || before.sees_pixels_only() != after.sees_pixels_only()
        || before.brain() != after.brain() || before.early_start != after.early_start
        || before.mic_on != after.mic_on || before.voice_on != after.voice_on
        || before.voice_source != after.voice_source || before.voice_approvals != after.voice_approvals
        || (before.pause_on_input && !after.pause_on_input)
}

pub(super) fn handoff_changed(before: &Settings, after: &Settings) -> bool {
    #[cfg(all(windows, feature = "native-runtime"))]
    let after = &apart_from_voice(before, after);
    planner_changed(before, after) || before.restarts_bridge(after)
        || before.mcp_enabled != after.mcp_enabled
        || super::client_forms_enabled(before) != super::client_forms_enabled(after)
}

/// A conversation keeps the provider, language and key it began with. Voice has
/// a worker of its own, so a restart for the next task no longer ends it. It
/// ends here, and only the person's own switch starts another one.
#[cfg(all(windows, feature = "native-runtime"))]
pub(super) fn voice_changed(before: &Settings, after: &Settings) -> bool {
    before.voice_source != after.voice_source || before.language != after.language
        || before.private_mode != after.private_mode || before.voice_approvals != after.voice_approvals
        || before.voice_pictures != after.voice_pictures
        || before.model.is_demo() != after.model.is_demo()
        || (before.voice_on != after.voice_on && after.voice_on != Some(true))
}

/// Whether the voice in use was started with this key or address.
#[cfg(all(windows, feature = "native-runtime"))]
pub(super) fn voice_reads(settings: &Settings, variable: &str) -> bool {
    use crate::voice_setup::{in_use, needs};
    needs(in_use(settings)).contains(&variable)
}

// The authenticated request may wait for both the overlay and the
// worker queue. A request that crossed a settings change cannot switch
// between a covered and a foreground window, even after a second toggle.
// Only hold this gate for in-process admission or the actual settings
// commit. Neither a model call nor a user prompt runs under the guard.
#[derive(Default)]
pub(super) struct HandoffScope(std::sync::RwLock<u64>);

impl HandoffScope {
    pub fn revision(&self) -> u64 {
        *self.0.read().unwrap()
    }

    pub fn change(&self) -> std::sync::RwLockWriteGuard<'_, u64> {
        let mut value = self.0.write().unwrap();
        *value = value.checked_add(1).expect("handoff revision exhausted");
        value
    }

    pub fn current(&self, revision: u64) -> Option<std::sync::RwLockReadGuard<'_, u64>> {
        self.0.try_read().ok().filter(|value| **value == revision)
    }

    pub fn admit(&self, revision: u64, start: impl FnOnce()) -> bool {
        let Some(_guard) = self.current(revision) else { return false };
        start();
        true
    }
}

pub(super) struct Steps<T> {
    epoch: u64,
    // Until a step has actually crossed a scope boundary there is no old
    // namespace to protect. In particular, first enabling MCP is free.
    issued: bool,
    scoped: bool,
    task: Option<String>,
    entries: HashMap<String, Step<T>>,
}

impl<T> Default for Steps<T> {
    fn default() -> Self {
        Self {
            epoch: 0,
            issued: false,
            scoped: false,
            task: None,
            entries: HashMap::new(),
        }
    }
}

pub(super) struct Step<T> {
    original: Option<String>,
    pub origin: T,
}

impl<T> Step<T> {
    pub fn id<'a>(&'a self, bridge: &'a str) -> &'a str {
        self.original.as_deref().unwrap_or(bridge)
    }

    /// Change only the top-level reply id. Never replace text in a screenshot
    /// or in a label. An unmodified id needs no extra parsing or allocation.
    pub fn restore(&self, bridge: &str, line: &mut String) -> Option<()> {
        let Some(id) = &self.original else { return Some(()) };
        #[derive(serde::Deserialize)]
        struct Borrowed<'a> {
            id: &'a str,
        }
        let field = serde_json::from_str::<Borrowed<'_>>(line).ok()?.id;
        if field != bridge {
            return None;
        }
        let offset = field.as_ptr() as usize - line.as_ptr() as usize;
        let original = serde_json::to_string(id).ok()?;
        line.replace_range(offset - 1..offset + field.len() + 1, &original);
        Some(())
    }
}

impl<T> Steps<T> {
    pub fn begin(&mut self, task: Option<&str>) -> Option<u64> {
        self.task = task.map(str::to_owned);
        task.map(|_| self.epoch)
    }

    pub fn active(&self, task: &str) -> bool {
        self.task.as_deref() == Some(task)
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Keep a stable id within an epoch for the worker's duplicate check.
    /// Reserve the entire internal namespace even before the first change.
    fn bridge_id(&self, id: &str) -> Option<String> {
        if !self.scoped && !id.starts_with("scope-") {
            return None;
        }
        let digest = ring::digest::digest(&ring::digest::SHA256, id.as_bytes());
        let key = u128::from_be_bytes(digest.as_ref()[..16].try_into().unwrap());
        Some(format!("scope-{:016x}-{key:032x}", self.epoch))
    }

    /// Outer None means a duplicate. Inner None keeps the original id.
    pub fn insert(&mut self, id: &str, origin: T) -> Option<Option<String>> {
        let wire = self.bridge_id(id);
        let key = wire.as_deref().unwrap_or(id);
        if self.entries.contains_key(key) {
            return None;
        }
        self.issued = true;
        self.entries.insert(
            key.to_owned(),
            Step {
                original: wire.as_ref().map(|_| id.to_owned()),
                origin,
            },
        );
        Some(wire)
    }

    pub fn get(&self, wire: &str) -> Option<&Step<T>> {
        self.entries.get(wire)
    }

    pub fn take(&mut self, wire: &str) -> Option<Step<T>> {
        self.entries.remove(wire)
    }

    pub fn revoke(&mut self) -> (Option<String>, HashMap<String, Step<T>>) {
        self.epoch = self.epoch.checked_add(1).expect("scope epoch exhausted");
        self.scoped = self.issued;
        (self.task.take(), std::mem::take(&mut self.entries))
    }
}

pub(super) fn stopped(id: &str) -> String {
    serde_json::json!({"dir":"reply","type":"step_result","id":id,"outcome":"stopped",
        "note":"Sharing changed. Start a new Drive task.","is_error":true,"content":[]})
    .to_string()
}

#[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn changing_windows_background_access_revokes_pending_steps_in_both_directions() {
        let foreground = Settings { mcp_enabled: true, background_input: false, ..Settings::default() };
        let background = Settings { background_input: true, ..foreground.clone() };
        for (from, to) in [(&foreground, &background), (&background, &foreground)] {
            assert_eq!(changed(from, to), cfg!(windows));
            assert!(!changed(from, from));
        }
    }

    /// A worker is told once, when it starts, whether it may ask programs for
    /// their controls. So no worker, question or request may outlive a change.
    #[test]
    fn visible_pixels_only_revokes_every_worker_in_both_directions() {
        let off = Settings { mcp_enabled: true, ..Settings::default() };
        let on = Settings { pixels_only: true, ..off.clone() };
        for (from, to) in [(&off, &on), (&on, &off)] {
            // Nothing changes in a build that cannot keep to pixels.
            let kept = crate::settings::KEEPS_TO_PIXELS;
            assert_eq!(kept, cfg!(all(windows, feature = "native-runtime")));
            assert_eq!(changed(from, to), kept);
            assert_eq!(planner_changed(from, to), kept);
            assert_eq!(handoff_changed(from, to), kept);
            assert_eq!(from.restarts_bridge(to), kept);
            assert!(!changed(from, from) && !planner_changed(from, from) && !from.restarts_bridge(from));
        }
    }

    #[test]
    fn queued_handoffs_cannot_move_between_models_voice_or_approval_routes() {
        let saved = Settings {
            model: crate::model_ref::ModelRef::parse("ollama/first").unwrap(),
            mcp_enabled: true, pause_on_input: true, ..Settings::default()
        };
        assert!(!handoff_changed(&saved, &saved));
        for other in [
            Settings { model: crate::model_ref::ModelRef::parse("lmstudio/second").unwrap(), ..saved.clone() },
            #[cfg(not(all(windows, feature = "native-runtime")))]
            Settings { voice_approvals: !saved.voice_approvals, ..saved.clone() },
            Settings { mic_on: !saved.mic_on, ..saved.clone() },
            Settings { mcp_approvals: !saved.mcp_approvals, ..saved.clone() },
            Settings { mcp_enabled: false, ..saved.clone() },
            Settings { pause_on_input: false, ..saved.clone() },
            Settings { private_mode: !saved.private_mode, ..saved.clone() },
        ] {
            let scope = HandoffScope::default();
            let queued = scope.revision();
            for (from, to) in [(&saved, &other), (&other, &saved)] {
                assert!(handoff_changed(from, to));
                drop(scope.change());
            }
            assert!(!scope.admit(queued, || panic!("stale request")));
            assert!(scope.admit(scope.revision(), || {}));
        }
    }

    // The conversation ends with them, see `voice_changed`. The task goes on.
    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn voice_settings_end_no_task_and_everything_else_still_does() {
        use crate::settings::{TaskModel, VoiceSource};
        let saved = Settings {
            model: crate::model_ref::ModelRef::parse("ollama/first").unwrap(),
            mcp_enabled: true, voice_on: Some(true), voice_source: Some(VoiceSource::OpenAi), ..Settings::default()
        };
        for other in [
            Settings { voice_on: Some(false), ..saved.clone() },
            Settings { voice_source: Some(VoiceSource::Gemini), ..saved.clone() },
            Settings { voice_approvals: !saved.voice_approvals, ..saved.clone() },
            Settings { early_start: !saved.early_start, ..saved.clone() },
        ] {
            assert!(!planner_changed(&saved, &other) && !handoff_changed(&saved, &other));
            assert!(voice_changed(&saved, &other) || other.early_start != saved.early_start);
            // A voice setting saved together with another one hides nothing.
            for (both, plans) in [
                (Settings { mic_on: !saved.mic_on, ..other.clone() }, true),
                (Settings { task_model: TaskModel::GeminiLive, ..other.clone() }, true),
                (Settings { confirm_all: !saved.confirm_all, ..other.clone() }, false),
            ] {
                assert_eq!(planner_changed(&saved, &both), plans);
                assert!(handoff_changed(&saved, &both));
            }
        }
    }

    #[test]
    fn a_new_address_revokes_a_plan_for_the_persons_own_server_only() {
        let at = |model: &str, address: &str| Settings {
            model: crate::model_ref::ModelRef::parse(model).unwrap(),
            custom_address: Some(address.into()),
            ..Settings::default()
        };
        let [first, second] = ["https://one.example.test/v1", "https://two.example.test/v1"];
        assert!(planner_changed(&at("custom/m", first), &at("custom/m", second)));
        assert!(!planner_changed(&at("custom/m", first), &at("custom/m", first)));
        assert!(!planner_changed(&at("openai/m", first), &at("openai/m", second)));
    }

    #[test]
    fn a_queued_handoff_must_keep_its_scope_through_admission() {
        let scope = HandoffScope::default();
        let queued = scope.revision();
        let mut starts = 0;
        {
            let saving = scope.change();
            assert!(!scope.admit(queued, || starts += 1));
            assert!(!scope.admit(*saving, || starts += 1));
        }
        assert!(!scope.admit(queued, || starts += 1));
        let covered = scope.revision();
        drop(scope.change());
        assert!(!scope.admit(queued, || starts += 1));
        assert!(!scope.admit(covered, || starts += 1));
        assert!(scope.admit(scope.revision(), || {
            assert!(scope.0.try_write().is_err());
            starts += 1;
        }));
        assert_eq!(starts, 1);
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn a_conversation_ends_with_what_it_was_started_with_and_with_nothing_else() {
        use crate::{language::Language, model_ref::ModelRef, settings::{VoicePictures, VoiceSource}};
        let model = |name: &str| ModelRef::parse(name).unwrap();
        let saved = Settings {
            model: model("ollama/first"), voice_source: Some(VoiceSource::OpenAi), voice_on: Some(true),
            ..Settings::default()
        };
        let mut pictures = saved.clone();
        pictures.voice_pictures.insert(VoiceSource::OpenAi, VoicePictures { task: true, idle: false });
        for other in [
            // Demo has no voice, and a switch to it leaves no worker that would say so.
            Settings { model: model("demo/scripted"), ..saved.clone() },
            Settings { voice_source: Some(VoiceSource::Gemini), ..saved.clone() },
            Settings { language: Language::Thai, ..saved.clone() },
            Settings { private_mode: true, ..saved.clone() },
            Settings { voice_approvals: !saved.voice_approvals, ..saved.clone() },
            Settings { voice_on: Some(false), ..saved.clone() },
            pictures,
        ] {
            assert!(voice_changed(&saved, &other));
        }
        // These belong to the next task. The conversation never uses them.
        for other in [
            saved.clone(),
            Settings { model: model("lmstudio/second"), ..saved.clone() },
            Settings { mcp_enabled: !saved.mcp_enabled, ..saved.clone() },
            Settings { background_input: !saved.background_input, ..saved.clone() },
        ] {
            assert!(!voice_changed(&saved, &other));
        }
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn a_new_key_ends_only_the_conversation_that_reads_it() {
        use crate::settings::VoiceSource;
        // The task model is local, so its own key says nothing about voice.
        let saved = |source| Settings {
            model: crate::model_ref::ModelRef::parse("ollama/first").unwrap(), voice_source: source, ..Settings::default()
        };
        for (source, variables) in [
            (VoiceSource::OpenAi, &["OPENAI_API_KEY"][..]),
            (VoiceSource::Gemini, &["GEMINI_API_KEY"]),
            (VoiceSource::OpenRouter, &["OPENROUTER_API_KEY"]),
            (VoiceSource::Qwen, &crate::brain::NEEDS),
        ] {
            for variable in variables {
                assert!(voice_reads(&saved(Some(source)), variable), "{variable}");
            }
            assert!(!voice_reads(&saved(Some(source)), "ANTHROPIC_API_KEY"));
        }
        for source in [None, Some(VoiceSource::Dictation)] {
            assert!(!voice_reads(&saved(source), "OPENAI_API_KEY"));
        }
    }

    #[test]
    fn changing_only_the_selected_app_also_revokes() {
        let s = Settings {
            mcp_enabled: true,
            private_mode: true,
            private_app: Some("A".into()),
            ..Settings::default()
        };
        assert!(changed(
            &s,
            &Settings {
                private_app: Some("B".into()),
                ..s.clone()
            }
        ));
        assert!(changed(
            &s,
            &Settings {
                private_mode: false,
                ..s.clone()
            }
        ));
        assert!(changed(
            &s,
            &Settings {
                mcp_enabled: false,
                ..s.clone()
            }
        ));
        assert!(!changed(
            &s,
            &Settings {
                confirm_all: !s.confirm_all,
                ..s.clone()
            }
        ));
        let public = Settings {
            private_mode: false,
            ..s
        };
        assert!(!changed(
            &public,
            &Settings {
                private_app: Some("B".into()),
                ..public.clone()
            }
        ));
    }

    #[test]
    fn queued_begin_expires_before_any_step_and_a_new_begin_is_independent() {
        let mut steps = Steps::default();
        let queued = steps.begin(Some("task")).unwrap();
        steps.revoke();
        assert_ne!(queued, steps.epoch());
        assert!(!steps.active("task"));
        assert_eq!(steps.begin(Some("task")), Some(steps.epoch()));
        assert_eq!(steps.insert("id", 1), Some(None));
        assert_eq!(steps.begin(None), None);
        assert!(!steps.active("task"));
    }

    #[test]
    fn reused_ids_cannot_route_old_answers_forms_or_leases() {
        let mut steps = Steps::default();
        steps.begin(Some("task"));
        assert_eq!(steps.insert("step", 1), Some(None));
        assert_eq!(steps.insert("step", 2), None);
        let (task, entries) = steps.revoke();
        assert_eq!(task.as_deref(), Some("task"));
        assert_eq!(entries["step"].origin, 1);
        assert!(!steps.active("task"));
        steps.begin(Some("task"));
        let wire = steps.insert("step", 3).unwrap().unwrap();
        assert!(steps.get("step").is_none());
        assert!(steps.take("step").is_none());
        assert_eq!(steps.get(&wire).unwrap().origin, 3);
        steps.revoke();
        steps.begin(Some("task"));
        let next = steps.insert("step", 4).unwrap().unwrap();
        assert_ne!(wire, next);
        assert!(steps.take(&wire).is_none());
        assert_eq!(steps.take(&next).unwrap().origin, 4);
    }

    #[test]
    fn internal_ids_are_reserved_and_only_the_routing_field_changes() {
        let mut steps = Steps::default();
        steps.begin(Some("task"));
        let id = "scope-test\"quoted";
        let wire = steps.insert(id, 1).unwrap().unwrap();
        let step = steps.take(&wire).unwrap();
        let mut line = json!({"content":[{"id":wire,"text":wire}], "id":wire}).to_string();
        step.restore(&wire, &mut line).unwrap();
        let result: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(result["id"], id);
        assert_eq!(result["content"][0]["id"], wire);
        assert_eq!(result["content"][0]["text"], wire);
        assert!(step.restore(&wire, &mut line).is_none());
        assert_eq!(
            serde_json::from_str::<Value>(&stopped(id)).unwrap()["content"],
            json!([])
        );
    }
}
