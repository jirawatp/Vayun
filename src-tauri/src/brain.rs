//! The realtime models ("brains") a person can pick in Settings in place of their configured model
//! (`Settings::task_model`): what each needs, what the bridge is told, and when it may be picked. Only `save_settings`,
//! from the Settings window, changes the choice: no voice intent, MCP client or remote action reaches it. Private mode
//! keeps them off (`Settings::brain`).
//!
//! Their keys are read where the core reads a model's key: this process's environment, the login shell, then the
//! keychain. The bridge gets them only while their brain is in effect. On Windows the worker that asks the model looks
//! them up. This module writes them nowhere.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::settings::Settings;

/// The bridge's variable (`live_brain.BRAIN_VARIABLE`).
#[cfg(not(windows))]
pub const BRAIN_VARIABLE: &str = "VAYUN_BRAIN";
/// What the brain may spend in one life of the bridge, or of the Windows app, in dollars (`live_brain.CAP_VARIABLE`, `DEFAULT_CAP_USD`).
pub const CAP_VARIABLE: &str = "VAYUN_BRAIN_CAP_USD";
pub const DEFAULT_CAP_USD: f64 = 3.0;
/// What Qwen Omni needs to reach the person's Model Studio workspace.
pub const NEEDS: [&str; 3] = ["DASHSCOPE_API_KEY", "DASHSCOPE_REGION", "DASHSCOPE_WORKSPACE_ID"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Brain {
    QwenOmni,
    /// "Streaming" in Settings: one Gemini Live session hears the person and acts.
    GeminiLive,
}

impl Brain {
    const ALL: [Brain; 2] = [Brain::QwenOmni, Brain::GeminiLive];

    /// Its id, its name for the person, and the variables it needs. The id is a key of the bridge's `live_brain.BRAINS`,
    /// and the settings file and the Settings window use it too.
    const fn facts(self) -> (&'static str, &'static str, &'static [&'static str]) {
        match self {
            Brain::QwenOmni => ("qwen-omni", "Qwen Omni", &NEEDS),
            Brain::GeminiLive => ("gemini-live", "Streaming", &["GEMINI_API_KEY"]),
        }
    }

    pub fn id(self) -> &'static str {
        self.facts().0
    }

    fn label(self) -> &'static str {
        self.facts().1
    }

    pub fn needs(self) -> &'static [&'static str] {
        self.facts().2
    }

    /// Whether this system's package can connect to it: the Linux one leaves out what a Gemini session needs.
    fn runs_here(self, linux: bool) -> bool {
        !(linux && self == Brain::GeminiLive)
    }

    fn missing(self, lookup: &dyn Fn(&str) -> Option<String>) -> Vec<&'static str> {
        let unset = |name: &&str| lookup(name).is_none_or(|value| value.is_empty());
        self.needs().iter().copied().filter(unset).collect()
    }
}

/// The bridge's brain variable for these settings. Always set, empty unless a brain is in effect, so a value the app
/// itself was started with never turns one on: the Settings window is the only way.
#[cfg(not(windows))]
pub fn choice_env(settings: &Settings) -> (String, String) {
    (BRAIN_VARIABLE.into(), settings.brain().map_or("", Brain::id).into())
}

/// The variables to hand the bridge for the brain in effect, with the spending cap the Settings window shows (so a cap
/// set only in the login shell holds for the bridge too); none without a brain, or in Demo, which runs no model.
#[cfg(not(windows))]
pub fn credentials(settings: &Settings, lookup: &dyn Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    let Some(brain) = settings.brain().filter(|_| !settings.model.is_demo()) else {
        return vec![];
    };
    let mut env: Vec<(String, String)> = brain
        .needs()
        .iter()
        .filter_map(|name| lookup(name).filter(|value| !value.is_empty()).map(|value| ((*name).into(), value)))
        .collect();
    env.push((CAP_VARIABLE.into(), cap(lookup).to_string()));
    env
}

/// The spending cap: `VAYUN_BRAIN_CAP_USD` when it is a number of dollars, zero or more; the default otherwise.
pub fn cap(lookup: &dyn Fn(&str) -> Option<String>) -> f64 {
    lookup(CAP_VARIABLE)
        .and_then(|value| value.trim().parse::<f64>().ok())
        .filter(|cap| cap.is_finite() && *cap >= 0.0)
        .unwrap_or(DEFAULT_CAP_USD)
}

/// Whether going from `before` to `after` may be saved: picking a brain is refused in Private mode, where it cannot
/// run, and without its variables. Leaving it, or keeping an earlier pick, is always allowed.
pub fn check(
    before: &Settings,
    after: &Settings,
    linux: bool,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<(), String> {
    let Some(brain) = after.task_model.brain().filter(|_| after.task_model != before.task_model) else {
        return Ok(());
    };
    if after.private_mode {
        return Err(format!("{} is off in Private mode.", brain.label()));
    }
    if !brain.runs_here(linux) {
        return Err(format!("{} is not available on Linux yet.", brain.label()));
    }
    let missing = brain.missing(lookup);
    match brain {
        _ if missing.is_empty() => Ok(()),
        Brain::QwenOmni => Err(format!("Qwen Omni needs {} set in your shell.", missing.join(", "))),
        Brain::GeminiLive => Err("Streaming needs a Gemini API key.".into()),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// The brain can be picked: it runs on this system, and every variable it needs is set.
    pub available: bool,
    pub missing: Vec<&'static str>,
    pub cap_usd: f64,
}

fn status(brain: Brain, linux: bool, lookup: &dyn Fn(&str) -> Option<String>) -> Status {
    let missing = brain.missing(lookup);
    Status { available: missing.is_empty() && brain.runs_here(linux), missing, cap_usd: cap(lookup) }
}

/// What the Settings window shows next to each choice, by the brain's id. Only names, never a value.
pub fn statuses(linux: bool, lookup: &dyn Fn(&str) -> Option<String>) -> BTreeMap<&'static str, Status> {
    Brain::ALL.into_iter().map(|brain| (brain.id(), status(brain, linux, lookup))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_ref::ModelRef;
    use crate::settings::TaskModel;

    fn all(name: &str) -> Option<String> {
        Some(format!("fake-{name}"))
    }

    fn none(_: &str) -> Option<String> {
        None
    }

    fn brain() -> Settings {
        Settings {
            model: ModelRef::parse("ollama/example").unwrap(),
            task_model: TaskModel::QwenOmni,
            ..Settings::default()
        }
    }

    fn streaming() -> Settings {
        Settings {
            model: ModelRef::parse("ollama/example").unwrap(),
            task_model: TaskModel::GeminiLive,
            ..Settings::default()
        }
    }

    #[cfg(not(windows))]
    fn names(settings: &Settings) -> Vec<String> {
        credentials(settings, &all).into_iter().map(|(name, _)| name).collect()
    }

    #[cfg(not(windows))]
    #[test]
    fn streaming_reaches_the_bridge_with_the_gemini_key_and_the_cap_alone() {
        assert_eq!(choice_env(&streaming()), (BRAIN_VARIABLE.into(), "gemini-live".into()));
        assert_eq!(names(&streaming()), ["GEMINI_API_KEY", CAP_VARIABLE]);
        let private = Settings { private_mode: true, ..streaming() };
        assert_eq!(choice_env(&private), (BRAIN_VARIABLE.into(), String::new()));
        assert!(names(&private).is_empty());
    }

    #[cfg(not(windows))]
    #[test]
    fn demo_gets_no_key_whatever_is_picked() {
        let model = crate::model_ref::ModelRef::demo();
        assert!(names(&Settings { model: model.clone(), ..streaming() }).is_empty());
        assert!(names(&Settings { model, ..brain() }).is_empty());
    }

    #[test]
    fn streaming_is_refused_in_private_mode_and_without_a_gemini_key() {
        let before = Settings::default();
        assert_eq!(check(&before, &streaming(), false, &all), Ok(()));
        let private = |settings: Settings| Settings { private_mode: true, ..settings };
        let refused = check(&private(before.clone()), &private(streaming()), false, &all);
        assert_eq!(refused, Err("Streaming is off in Private mode.".into()));
        assert_eq!(check(&before, &streaming(), false, &none), Err("Streaming needs a Gemini API key.".into()));
        // One realtime model does not vouch for the other, and leaving one always works.
        assert_eq!(check(&brain(), &streaming(), false, &none), Err("Streaming needs a Gemini API key.".into()));
        assert_eq!(check(&streaming(), &before, false, &none), Ok(()));
        assert_eq!(check(&streaming(), &private(streaming()), false, &none), Ok(()));
    }

    #[test]
    fn streaming_is_not_offered_on_linux_and_qwen_omni_still_is() {
        let before = Settings::default();
        assert_eq!(check(&before, &streaming(), true, &all), Err("Streaming is not available on Linux yet.".into()));
        assert_eq!(check(&before, &brain(), true, &all), Ok(()));
        let found = statuses(true, &all);
        assert!(!found["gemini-live"].available && found["qwen-omni"].available);
    }

    #[test]
    fn each_brain_has_a_status_of_its_own() {
        let google = |name: &str| (name == "GEMINI_API_KEY").then(|| "fake-key".to_string());
        let found = statuses(false, &google);
        assert!(found["gemini-live"].available && !found["qwen-omni"].available);
        assert_eq!(statuses(false, &none)["gemini-live"].missing, ["GEMINI_API_KEY"]);
        assert!(!serde_json::to_string(&found).unwrap().contains("fake-key"));
    }

    #[cfg(not(windows))]
    #[test]
    fn the_bridge_is_told_the_brain_only_while_it_is_in_effect() {
        assert_eq!(choice_env(&Settings::default()), (BRAIN_VARIABLE.into(), String::new()));
        assert_eq!(choice_env(&brain()), (BRAIN_VARIABLE.into(), "qwen-omni".into()));
        let private = Settings { private_mode: true, ..brain() };
        assert_eq!(choice_env(&private), (BRAIN_VARIABLE.into(), String::new()));
    }

    #[cfg(not(windows))]
    #[test]
    fn dashscope_variables_go_to_the_bridge_only_with_the_brain() {
        assert!(credentials(&Settings::default(), &all).is_empty());
        assert!(credentials(&Settings { private_mode: true, ..brain() }, &all).is_empty());
        let given = credentials(&brain(), &all);
        let names: Vec<&str> = given.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, [&NEEDS[..], &[CAP_VARIABLE]].concat());
        // Nothing found: only the default cap, so the bridge enforces what Settings shows.
        assert_eq!(credentials(&brain(), &none), [(CAP_VARIABLE.to_string(), "3".to_string())]);
    }

    #[cfg(not(windows))]
    #[test]
    fn the_bridge_gets_the_cap_settings_shows_even_when_only_the_login_shell_sets_it() {
        let cap_of = |value: &'static str| {
            let lookup = move |name: &str| if name == CAP_VARIABLE { Some(value.to_string()) } else { all(name) };
            let given = credentials(&brain(), &lookup);
            let sent = given.iter().find(|(name, _)| name == CAP_VARIABLE).map(|(_, value)| value.clone());
            (sent, status(Brain::QwenOmni, false, &lookup).cap_usd)
        };
        assert_eq!(cap_of("2"), (Some("2".into()), 2.0));
        assert_eq!(cap_of(" 0.25 "), (Some("0.25".into()), 0.25));
        assert_eq!(cap_of("0"), (Some("0".into()), 0.0));
        for bad in ["-1", "NaN", "inf", "lots"] {
            assert_eq!(cap_of(bad), (Some("3".into()), DEFAULT_CAP_USD), "{bad}");
        }
        assert!(credentials(&Settings::default(), &|name: &str| (name == CAP_VARIABLE).then(|| "2".into())).is_empty());
    }

    #[test]
    fn picking_the_brain_is_refused_in_private_mode_and_without_credentials() {
        let before = Settings::default();
        assert_eq!(check(&before, &brain(), false, &all), Ok(()));
        let private_before = Settings { private_mode: true, ..before.clone() };
        let private_after = Settings { private_mode: true, ..brain() };
        assert_eq!(check(&private_before, &private_after, false, &all), Err("Qwen Omni is off in Private mode.".into()));
        let error = check(&before, &brain(), false, &none).unwrap_err();
        assert!(error.contains("DASHSCOPE_API_KEY, DASHSCOPE_REGION, DASHSCOPE_WORKSPACE_ID"), "{error}");
        // Turning it off, and saving other settings with an earlier pick, always works.
        assert_eq!(check(&brain(), &before, false, &none), Ok(()));
        assert_eq!(check(&brain(), &Settings { private_mode: true, ..brain() }, false, &none), Ok(()));
    }

    #[test]
    fn the_status_names_what_is_missing_and_never_a_value() {
        let only_key = |name: &str| (name == "DASHSCOPE_API_KEY").then(|| "fake-key".to_string());
        let status = status(Brain::QwenOmni, false, &only_key);
        assert!(!status.available);
        assert_eq!(status.missing, ["DASHSCOPE_REGION", "DASHSCOPE_WORKSPACE_ID"]);
        assert_eq!(status.cap_usd, DEFAULT_CAP_USD);
        assert!(!serde_json::to_string(&status).unwrap().contains("fake-key"));
        let capped = |name: &str| if name == CAP_VARIABLE { Some("0.2".into()) } else { all(name) };
        assert_eq!(status_of(&capped), (true, 0.2));
        let bad = |name: &str| if name == CAP_VARIABLE { Some("-1".into()) } else { all(name) };
        assert_eq!(status_of(&bad), (true, DEFAULT_CAP_USD));
    }

    fn status_of(lookup: &dyn Fn(&str) -> Option<String>) -> (bool, f64) {
        let found = status(Brain::QwenOmni, false, lookup);
        (found.available, found.cap_usd)
    }
}
