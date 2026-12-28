//! The global shortcuts: one table of defaults per platform, plus what a person changed.

use std::collections::BTreeMap;

pub const ACTIONS: [&str; 12] = [
    "toggle",
    "pause",
    "mic",
    "modeAct",
    "modeDry",
    "modeGuide",
    "modeBackground",
    "allow",
    "skip",
    "rerun",
    "history",
    "settings",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Mac,
    Windows,
    Linux,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Platform::Mac
        } else if cfg!(target_os = "linux") {
            Platform::Linux
        } else {
            Platform::Windows
        }
    }

    /// The name the overlay uses for this platform.
    pub fn name(self) -> &'static str {
        match self {
            Platform::Mac => "mac",
            Platform::Windows => "windows",
            Platform::Linux => "linux",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clash {
    pub keys: String,
    pub actions: Vec<String>,
}

pub type Bindings = BTreeMap<String, String>;

/// Each action's key after the platform's modifier. `src/core/shortcuts.ts` keeps a copy for the browser preview.
const PANEL_KEYS: [(&str, &str, &str); 11] = [
    // (action, Mac and Windows key, Linux key)
    ("pause", "P", "P"),
    ("mic", "D", "D"),
    // In the order of the panel's mode buttons.
    ("modeAct", "1", "1"),
    ("modeBackground", "2", "2"),
    ("modeDry", "3", "3"),
    ("modeGuide", "4", "4"),
    ("allow", "Enter", "Enter"),
    ("skip", "Backspace", "Backspace"),
    ("rerun", "R", "R"),
    ("history", "Y", "H"),
    ("settings", ",", ","),
];

/// Opened the panel on Windows before Alt+Space did, and still does on Linux.
const OLDER_OPEN_KEY: &str = "Ctrl+Shift+Space";

pub fn defaults(platform: Platform) -> Bindings {
    // The Mac's keys on Windows too, with Ctrl for ⌘. In GNOME and KDE Alt+Space opens the window menu.
    let (toggle, modifier) = match platform {
        Platform::Mac => ("Alt+Space", "Cmd"),
        Platform::Windows => ("Alt+Space", "Ctrl"),
        Platform::Linux => (OLDER_OPEN_KEY, "Ctrl"),
    };
    let mut bindings = Bindings::from([("toggle".to_string(), toggle.to_string())]);
    for (action, shared, linux) in PANEL_KEYS {
        let key = if platform == Platform::Linux { linux } else { shared };
        bindings.insert(action.to_string(), format!("{modifier}+{key}"));
    }
    bindings
}

/// A second key that opens the panel on Windows: other launchers take Alt+Space there, and a person may be used to
/// the older key. None once the person picked their own open key or gave the older one to another action.
pub fn second_open_key(platform: Platform, bindings: &Bindings) -> Option<&'static str> {
    let is_default = bindings.get("toggle") == defaults(platform).get("toggle");
    let taken = bindings.values().any(|keys| normalize(keys) == normalize(OLDER_OPEN_KEY));
    (platform == Platform::Windows && is_default && !taken).then_some(OLDER_OPEN_KEY)
}

/// The bindings registered with the system; the rest work only while the panel has the keyboard.
pub fn global_bindings(bindings: &Bindings) -> Bindings {
    bindings
        .iter()
        .filter(|(action, _)| *action == "toggle")
        .map(|(a, k)| (a.clone(), k.clone()))
        .collect()
}

/// Defaults added or moved after people could set their own keys (Background took ⌘/Ctrl+2; Dry run and Guide moved
/// to 3 and 4; History on Windows moved to Ctrl+Y). One of them whose keys a person already gave to another action gives way.
const NEWER_DEFAULTS: [&str; 4] = ["modeBackground", "modeDry", "modeGuide", "history"];

/// The defaults with a person's changes on top. Changes for unknown actions are dropped. A newer default whose keys
/// the person gave to another action is left unset (""), so it never blocks saving their settings; Settings shows
/// it as not set. Any other clash stays, and saving refuses it.
pub fn resolve(platform: Platform, changed: &BTreeMap<String, String>) -> Bindings {
    let mut bindings = defaults(platform);
    for (action, keys) in changed {
        if let Some(slot) = bindings.get_mut(action) {
            *slot = keys.clone();
        }
    }
    for action in taken_defaults(platform, changed) {
        bindings.insert(action, String::new());
    }
    bindings
}

/// The newer defaults (NEWER_DEFAULTS) left as they are whose keys the person gave to another action.
pub fn taken_defaults(platform: Platform, changed: &BTreeMap<String, String>) -> Vec<String> {
    let taken: Vec<String> = changed
        .iter()
        .filter(|(action, _)| ACTIONS.contains(&action.as_str()))
        .map(|(_, keys)| normalize(keys))
        .collect();
    defaults(platform)
        .into_iter()
        .filter(|(action, keys)| {
            NEWER_DEFAULTS.contains(&action.as_str())
                && !changed.contains_key(action)
                && taken.contains(&normalize(keys))
        })
        .map(|(action, _)| action)
        .collect()
}

fn normalize(keys: &str) -> String {
    let mut parts: Vec<String> = keys.split('+').map(|part| part.trim().to_lowercase()).collect();
    let key = parts.pop().unwrap_or_default();
    parts.sort();
    parts.push(key);
    parts.join("+")
}

/// Every set of keys that more than one action is bound to.
pub fn find_clashes(bindings: &Bindings) -> Vec<Clash> {
    let mut by_keys: BTreeMap<String, Clash> = BTreeMap::new();
    for (action, keys) in bindings.iter().filter(|(_, keys)| !keys.is_empty()) {
        let clash = by_keys.entry(normalize(keys)).or_insert_with(|| Clash {
            keys: keys.clone(),
            actions: vec![],
        });
        clash.actions.push(action.clone());
    }
    by_keys.into_values().filter(|clash| clash.actions.len() > 1).collect()
}

#[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
mod tests {
    use super::*;

    #[test]
    fn opens_with_alt_space_on_mac() {
        assert_eq!(defaults(Platform::Mac)["toggle"], "Alt+Space");
    }

    #[test]
    fn windows_uses_the_mac_keys_with_ctrl_for_cmd() {
        let as_on_mac: Bindings =
            defaults(Platform::Mac).into_iter().map(|(action, keys)| (action, keys.replace("Cmd", "Ctrl"))).collect();
        assert_eq!(defaults(Platform::Windows), as_on_mac);
    }

    #[test]
    fn linux_keeps_its_own_open_key_because_alt_space_opens_the_window_menu() {
        assert_eq!(defaults(Platform::Linux)["toggle"], "Ctrl+Shift+Space");
        assert_eq!(defaults(Platform::Linux)["history"], "Ctrl+H");
    }

    #[test]
    fn the_older_open_key_still_opens_the_panel_on_windows_only() {
        let second = |platform| second_open_key(platform, &defaults(platform));
        assert_eq!(second(Platform::Windows), Some("Ctrl+Shift+Space"));
        assert_eq!(second(Platform::Mac), None);
        assert_eq!(second(Platform::Linux), None);
    }

    #[test]
    fn the_older_open_key_is_let_go_once_the_person_picks_a_key_or_uses_it_elsewhere() {
        for (action, keys) in [("toggle", "Ctrl+Alt+O"), ("mic", "shift+ctrl+space")] {
            let changed = BTreeMap::from([(action.to_string(), keys.to_string())]);
            assert_eq!(second_open_key(Platform::Windows, &resolve(Platform::Windows, &changed)), None, "{action}");
        }
    }

    #[test]
    fn a_person_who_gave_ctrl_y_to_another_action_keeps_it() {
        let changed = BTreeMap::from([("rerun".to_string(), "Ctrl+Y".to_string())]);
        let bindings = resolve(Platform::Windows, &changed);
        assert_eq!((bindings["rerun"].as_str(), bindings["history"].as_str()), ("Ctrl+Y", ""));
    }

    #[test]
    fn each_platform_is_named_as_the_overlay_names_it() {
        assert_eq!(Platform::Mac.name(), "mac");
        assert_eq!(Platform::Windows.name(), "windows");
        assert_eq!(Platform::Linux.name(), "linux");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_is_detected_on_linux() {
        assert_eq!(Platform::current(), Platform::Linux);
    }

    #[test]
    fn panel_keys_use_cmd_on_mac_and_ctrl_on_windows() {
        assert_eq!(defaults(Platform::Mac)["pause"], "Cmd+P");
        assert_eq!(defaults(Platform::Windows)["pause"], "Ctrl+P");
        assert_eq!(defaults(Platform::Mac)["history"], "Cmd+Y");
        assert_eq!(defaults(Platform::Windows)["history"], "Ctrl+Y");
    }

    #[test]
    fn mode_keys_follow_the_order_of_the_mode_buttons() {
        for (platform, modifier) in [
            (Platform::Mac, "Cmd"),
            (Platform::Windows, "Ctrl"),
            (Platform::Linux, "Ctrl"),
        ] {
            let bindings = defaults(platform);
            for (n, mode) in ["modeAct", "modeBackground", "modeDry", "modeGuide"].iter().enumerate() {
                assert_eq!(bindings[*mode], format!("{modifier}+{}", n + 1), "{mode}");
            }
        }
    }

    #[test]
    fn every_action_has_a_default_and_none_clash() {
        for platform in [Platform::Mac, Platform::Windows, Platform::Linux] {
            let bindings = defaults(platform);
            assert_eq!(bindings.len(), ACTIONS.len());
            assert!(find_clashes(&bindings).is_empty());
        }
    }

    #[test]
    fn only_the_open_shortcut_is_global() {
        let global: Vec<_> = global_bindings(&defaults(Platform::Mac)).into_keys().collect();
        assert_eq!(global, ["toggle"]);
    }

    #[test]
    fn a_new_default_another_action_was_given_is_left_unset_and_saving_is_not_blocked() {
        // Review, 2026-12-21: a person who bound ⌘4 before Guide had a default kept it; Guide's new ⌘4 gave way.
        let changed = BTreeMap::from([("history".to_string(), "Cmd+4".to_string())]);
        let bindings = resolve(Platform::Mac, &changed);
        assert_eq!(bindings["history"], "Cmd+4");
        assert_eq!(bindings["modeGuide"], "");
        assert_eq!(taken_defaults(Platform::Mac, &changed), vec!["modeGuide".to_string()]);
        assert!(find_clashes(&bindings).is_empty());
    }

    #[test]
    fn two_changed_shortcuts_on_the_same_keys_still_clash() {
        let changed = BTreeMap::from([
            ("history".to_string(), "Cmd+9".to_string()),
            ("rerun".to_string(), "Cmd+9".to_string()),
        ]);
        assert_eq!(find_clashes(&resolve(Platform::Mac, &changed)).len(), 1);
    }

    #[test]
    fn a_changed_shortcut_replaces_its_default() {
        let changed = BTreeMap::from([("pause".to_string(), "Ctrl+Alt+K".to_string())]);
        let bindings = resolve(Platform::Mac, &changed);
        assert_eq!(bindings["pause"], "Ctrl+Alt+K");
        assert_eq!(bindings["mic"], "Cmd+D");
    }

    #[test]
    fn a_change_for_an_unknown_action_is_ignored() {
        let changed = BTreeMap::from([("steps".to_string(), "Ctrl+Alt+S".to_string())]);
        assert_eq!(resolve(Platform::Mac, &changed).len(), ACTIONS.len());
    }

    #[test]
    fn two_actions_on_the_same_keys_clash() {
        let changed = BTreeMap::from([("mic".to_string(), "cmd+p".to_string())]);
        let clashes = find_clashes(&resolve(Platform::Mac, &changed));
        assert_eq!(clashes.len(), 1);
        assert_eq!(clashes[0].actions, ["mic", "pause"]);
    }
}
