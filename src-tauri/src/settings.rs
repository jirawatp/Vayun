//! What a person has chosen. Stored as one JSON file; a file that cannot be read means defaults.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::brain::Brain;
use crate::language::{language_or_auto, Language};
use crate::model_ref::ModelRef;
use crate::providers::{self, ADDRESS_VARIABLE};

/// Where the bar opens: the top of the screen, or under the tray icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    /// A file with the old mascot style reads as this; an unknown name would reset the whole file.
    #[default]
    #[serde(alias = "mascot")]
    Pill,
    Popover,
}

/// Where a task goes once it is sent: the steady pill, or the full panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum View {
    #[default]
    Pill,
    Panel,
}

/// How the overlay runs a task. Background is Act that leaves the app where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum OverlayMode {
    #[default]
    Act,
    Background,
    Dry,
    Guide,
}

/// What decides desktop tasks: the configured `model`, or a realtime brain in its seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TaskModel {
    #[default]
    #[serde(rename = "configured")]
    Configured,
    #[serde(rename = "qwen-omni")]
    QwenOmni,
    /// "Streaming" in Settings.
    #[serde(rename = "gemini-live")]
    GeminiLive,
}

impl TaskModel {
    pub fn brain(self) -> Option<Brain> {
        match self {
            TaskModel::Configured => None,
            TaskModel::QwenOmni => Some(Brain::QwenOmni),
            TaskModel::GeminiLive => Some(Brain::GeminiLive),
        }
    }
}

/// How the person talks: dictation, or cloud voice through one provider. Picking a provider is also the consent to
/// use its key for voice. All providers wait for an explicit choice to turn cloud voice on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VoiceSource {
    Dictation,
    Gemini,
    OpenAi,
    OpenRouter,
    Qwen,
}

/// The pictures a cloud voice gets with each sentence: the task's window, and the screen while no task runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoicePictures {
    pub task: bool,
    pub idle: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub model: ModelRef,
    /// The Custom provider's server; none until one is entered. Kept while another provider is in use.
    pub custom_address: Option<String>,
    /// Off (`Configured`) until the person picks a brain here; never in effect in Private mode (`brain`).
    #[serde(deserialize_with = "known_or_default")]
    pub task_model: TaskModel,
    pub appearance: Appearance,
    pub show_mascot: bool,
    pub default_view: View,
    /// The mode the person last picked in the overlay, which starts in it.
    #[serde(deserialize_with = "known_or_default")]
    pub mode: OverlayMode,
    pub mic_on: bool,
    pub confirm_risky: bool,
    /// Ask before every step that clicks or types, not only the ones that look risky.
    pub confirm_all: bool,
    /// Pause before a click or keystroke when you have just used the mouse or keyboard.
    pub pause_on_input: bool,
    /// Allow spoken approvals only if the person explicitly enables them.
    pub voice_approvals: bool,
    /// The voice the person picked. No choice keeps cloud voice off, regardless of saved keys.
    #[serde(deserialize_with = "picked_voice")]
    pub voice_source: Option<VoiceSource>,
    /// Where the person left cloud voice's switch, for the voice in use; none until they click it.
    pub voice_on: Option<bool>,
    /// The picture boxes the person ticked, for each provider.
    #[serde(deserialize_with = "known_or_default")]
    pub voice_pictures: BTreeMap<VoiceSource, VoicePictures>,
    /// Start a spoken task on the first words of a sentence. Off by default: it can act on half-heard words.
    pub early_start: bool,
    /// "My language": the language the person speaks and writes in. Automatic (the default) lets each model guess.
    #[serde(deserialize_with = "language_or_auto")]
    pub language: Language,
    /// Windows only. Send input directly to supported app controls.
    pub background_input: bool,
    /// Windows only. Work from pictures of the window in front: no accessibility call and no background input.
    #[serde(deserialize_with = "known_or_default")]
    pub pixels_only: bool,
    /// Private mode: the agent sees and uses only `private_app`, and nothing is written to History.
    pub private_mode: bool,
    /// The app Private mode shares, as computer-use names it; none until the person picks one.
    pub private_app: Option<String>,
    pub keep_history: bool,
    pub mcp_enabled: bool,
    /// Only a trusted client with interactive forms may collect the user's answer for its own request.
    #[serde(deserialize_with = "known_or_default")]
    pub mcp_approvals: bool,
    /// The original opt-in switch. Existing profiles always use the offline classifier.
    #[serde(deserialize_with = "known_or_default")]
    pub local_decision_model: bool,
    /// Only the status adviser uses these settings. Credentials live in a separate vault entry.
    #[serde(deserialize_with = "known_or_default")]
    pub decision_provider: String,
    #[serde(deserialize_with = "known_or_default")]
    pub decision_model: String,
    #[serde(deserialize_with = "known_or_default")]
    pub decision_address: String,
    /// Separate explicit consent to share a plan window with the chosen model.
    #[serde(deserialize_with = "known_or_default")]
    pub decision_vision: bool,
    /// Only the shortcuts a person changed; the rest come from the platform defaults.
    pub shortcuts: BTreeMap<String, String>,
    /// Draw each button's shortcut on it in the overlay.
    pub show_shortcut_hints: bool,
    /// Ask GitHub once a day whether a newer release exists.
    pub check_updates: bool,
    /// Whether the setup window was shown. First launch explains the scripted Demo on every platform.
    pub setup_seen: bool,
}

/// A choice this version does not know (a file from a newer one) reads as the default, and the rest of the
/// file is kept: it never resets the other settings, Private mode among them.
fn known_or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// A voice only a newer version knows was still picked by the person: it reads as dictation, never as no pick.
fn picked_voice<'de, D>(deserializer: D) -> Result<Option<VoiceSource>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.map(|picked| serde_json::from_value(picked).unwrap_or(VoiceSource::Dictation)))
}

pub trait SettingsStore: Send + Sync {
    fn load(&self) -> Settings;
    fn save(&self, settings: &Settings) -> io::Result<()>;
}

pub struct FileStore {
    path: PathBuf,
}

impl FileStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

/// What a change of settings does to the windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LookChange {
    pub moves_bar: bool,
    pub mascot: bool,
}

/// Only the workers and the driver of the Windows app can keep to pixels. The bridge of macOS and Linux reads the
/// controls of a window.
pub const KEEPS_TO_PIXELS: bool = cfg!(windows);

impl Default for Settings {
    fn default() -> Self {
        Self {
            model: ModelRef::demo(),
            custom_address: None,
            task_model: TaskModel::default(),
            appearance: Appearance::default(),
            show_mascot: true,
            default_view: View::default(),
            mode: OverlayMode::default(),
            mic_on: false,
            confirm_risky: true,
            confirm_all: true,
            pause_on_input: true,
            voice_approvals: false,
            voice_source: None,
            voice_on: None,
            voice_pictures: BTreeMap::new(),
            early_start: false,
            language: Language::Auto,
            background_input: false,
            pixels_only: false,
            private_mode: false,
            private_app: None,
            keep_history: false,
            mcp_enabled: false,
            mcp_approvals: false,
            local_decision_model: false,
            decision_provider: "builtin".into(),
            decision_model: String::new(),
            decision_address: String::new(),
            decision_vision: false,
            shortcuts: BTreeMap::new(),
            show_shortcut_hints: true,
            check_updates: false,
            setup_seen: false,
        }
    }
}

impl Settings {
    /// **Visible pixels only**, in a build that keeps the promise.
    pub fn sees_pixels_only(&self) -> bool {
        self.pixels_only && KEEPS_TO_PIXELS
    }

    /// The one app the agent may see, while Private mode is on; empty when none is picked, which shares nothing.
    pub fn shared_app(&self) -> Option<&str> {
        self.private_mode.then(|| self.private_app.as_deref().unwrap_or(""))
    }

    /// The address the worker is given for a provider that has none of its own: the one entered in Settings, or else
    /// the shell's variable.
    pub fn address_env(&self, shell: &dyn Fn(&str) -> Option<String>) -> Option<(String, String)> {
        if providers::required_variable(&self.model.provider) != Some(ADDRESS_VARIABLE) {
            return None;
        }
        let address = self.custom_address.clone().or_else(|| shell(ADDRESS_VARIABLE))?;
        Some((ADDRESS_VARIABLE.into(), address))
    }

    /// The brain that decides the next task: the one chosen here, and none in Private mode.
    pub fn brain(&self) -> Option<Brain> {
        self.task_model.brain().filter(|_| !self.private_mode)
    }

    /// These settings as a window saves them, without what windows never change: it may have read them before setup was
    /// shown, before Private mode forgot the voice choices, or before the person picked another mode in the overlay.
    pub fn from_window(self, before: &Settings) -> Self {
        Self {
            setup_seen: self.setup_seen || before.setup_seen,
            mode: before.mode,
            voice_on: before.voice_on,
            voice_pictures: before.voice_pictures.clone(),
            ..self
        }
    }

    /// These settings without the voice choices that end with a change from `before`: Private mode forgets the pictures
    /// and a switch left on, and the switch was for the voice picked then.
    pub fn with_voice_consent_since(mut self, before: &Settings) -> Self {
        if self.private_mode {
            self.voice_pictures.clear();
            self.voice_on = self.voice_on.filter(|on| !on);
        }
        if self.cloud_voice() != before.cloud_voice() {
            self.voice_on = None;
        }
        self
    }

    /// The switch applies only to the explicitly selected cloud provider.
    fn cloud_voice(&self) -> VoiceSource {
        self.voice_source.unwrap_or(VoiceSource::Dictation)
    }

    /// Cloud voice as the person left its switch: on with `source`, or off. A voice that is not the saved one is
    /// refused: another one would start with the bar.
    pub fn with_voice_on(self, source: Option<VoiceSource>) -> Result<Self, String> {
        if source.is_some_and(|on| on == VoiceSource::Dictation || on != self.cloud_voice()) {
            return Err("another voice is saved. Pick this one again under Voice.".into());
        }
        Ok(Settings { voice_on: Some(source.is_some()), ..self })
    }

    /// What changes on screen when going to `after`. Only what changed is touched.
    pub fn look_change(&self, after: &Settings) -> LookChange {
        LookChange {
            moves_bar: self.appearance != after.appearance,
            mascot: self.show_mascot != after.show_mascot,
        }
    }

    /// Refresh the startup options once the worker is idle. Input switches are also delivered
    /// to the current task immediately. Other startup options apply from the next task.
    pub fn restarts_worker(&self, after: &Settings) -> bool {
        self.model != after.model
            || self.custom_address != after.custom_address
            || (self.brain(), self.voice_source, self.early_start) != (after.brain(), after.voice_source, after.early_start)
            || self.confirm_risky != after.confirm_risky
            || self.confirm_all != after.confirm_all
            || self.pause_on_input != after.pause_on_input
            || (cfg!(windows) && self.background_input != after.background_input)
            || self.sees_pixels_only() != after.sees_pixels_only()
            || self.shared_app() != after.shared_app()
    }
}

/// The key of the old "Work in the background" switch, now the overlay's Background mode.
const OLD_WORK_IN_BACKGROUND: &str = "workInBackground";

impl FileStore {
    /// Takes the old "Work in the background" switch out of the file, which is otherwise kept as written. Where it was
    /// on and no mode is kept yet, Background is. A missing or unreadable file, or one without the key, is left as it is.
    pub fn move_work_in_background(&self) {
        let Ok(text) = fs::read_to_string(&self.path) else { return };
        let Ok(mut fields) = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&text) else { return };
        let Some(old) = fields.remove(OLD_WORK_IN_BACKGROUND) else { return };
        if old == serde_json::Value::Bool(true) {
            fields.entry("mode").or_insert_with(|| "background".into());
        }
        let moved = serde_json::to_string_pretty(&fields).map_err(io::Error::from).and_then(|text| fs::write(&self.path, text));
        if let Err(error) = moved {
            diagnostic!("Vayun: could not take the old background switch out of the settings: {error}");
        }
    }

    /// Notes that the setup window was shown and keeps the rest of the file as written. A file that cannot be read is
    /// left as it is, for the person to repair.
    pub fn mark_setup_seen(&self) -> io::Result<()> {
        let mut fields = match fs::read_to_string(&self.path) {
            Ok(text) => serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&text)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => serde_json::Map::new(),
            Err(error) => return Err(error),
        };
        fields.insert("setupSeen".into(), true.into());
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&self.path, serde_json::to_string_pretty(&fields)?)
    }
}

impl SettingsStore for FileStore {
    fn load(&self) -> Settings {
        fs::read_to_string(&self.path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save(&self, settings: &Settings) -> io::Result<()> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&self.path, serde_json::to_string_pretty(settings)?)
    }
}

#[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, FileStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = FileStore::new(dir.path().join("nested").join("settings.json"));
        (dir, store)
    }

    #[test]
    fn showing_setup_is_noted_without_touching_the_rest_of_the_file() {
        let (_dir, store) = store();
        assert!(!store.load().setup_seen);
        store.mark_setup_seen().unwrap();
        assert_eq!(store.load(), Settings { setup_seen: true, ..Settings::default() });

        fs::write(&store.path, r#"{"keepHistory":false,"fromANewerVersion":1}"#).unwrap();
        assert!(!store.load().setup_seen);
        store.mark_setup_seen().unwrap();
        assert!(store.load().setup_seen && !store.load().keep_history);
        assert!(fs::read_to_string(&store.path).unwrap().contains("fromANewerVersion"));

        fs::write(&store.path, "{broken").unwrap();
        assert!(store.mark_setup_seen().is_err());
        assert_eq!(fs::read_to_string(&store.path).unwrap(), "{broken");
    }

    #[test]
    fn fresh_install_uses_demo_without_voice_history_remote_access_or_updates() {
        let settings = Settings::default();
        assert_eq!(settings.model, ModelRef::demo());
        assert_eq!(settings.appearance, Appearance::Pill);
        assert!(settings.confirm_risky && settings.confirm_all);
        assert!(!settings.mic_on && !settings.voice_approvals && !settings.early_start);
        assert_eq!((settings.voice_source, settings.voice_on), (None, None));
        assert!(!settings.mcp_enabled && !settings.private_mode);
        assert!(!settings.keep_history && !settings.check_updates);
        assert_eq!(settings.default_view, View::Pill);
        assert!(settings.pause_on_input);
    }

    #[test]
    fn the_mode_is_loaded_back_and_an_older_or_newer_file_starts_in_act() {
        let (_dir, store) = store();
        for (mode, name) in [
            (OverlayMode::Act, "act"),
            (OverlayMode::Background, "background"),
            (OverlayMode::Dry, "dry"),
            (OverlayMode::Guide, "guide"),
        ] {
            let settings = Settings { mode, ..Settings::default() };
            store.save(&settings).unwrap();
            assert_eq!(store.load(), settings);
            assert_eq!(serde_json::to_value(&settings).unwrap()["mode"], name);
        }
        fs::write(&store.path, r#"{"privateMode":true}"#).unwrap();
        assert_eq!((store.load().mode, store.load().private_mode), (OverlayMode::Act, true));
        fs::write(&store.path, r#"{"privateMode":true,"mode":"later"}"#).unwrap();
        assert_eq!((store.load().mode, store.load().private_mode), (OverlayMode::Act, true));
    }

    #[test]
    fn the_old_background_switch_becomes_the_kept_mode_and_the_rest_of_the_file_stays() {
        let (_dir, store) = store();
        store.save(&Settings::default()).unwrap();
        for (before, after) in [
            (
                serde_json::json!({"appearance":"popover","workInBackground":true,"fromNewerVersion":1}),
                serde_json::json!({"appearance":"popover","mode":"background","fromNewerVersion":1}),
            ),
            (serde_json::json!({"keepHistory":false,"workInBackground":false}), serde_json::json!({"keepHistory":false})),
            (serde_json::json!({"mode":"dry","workInBackground":true}), serde_json::json!({"mode":"dry"})),
        ] {
            fs::write(&store.path, before.to_string()).unwrap();
            store.move_work_in_background();
            let kept: serde_json::Value = serde_json::from_str(&fs::read_to_string(&store.path).unwrap()).unwrap();
            assert_eq!(kept, after);
        }
    }

    #[test]
    fn a_missing_newer_or_unreadable_file_is_left_alone_by_the_background_migration() {
        let (_dir, store) = store();
        store.move_work_in_background();
        assert!(!store.path.exists(), "no file is written where there was none");
        store.save(&Settings::default()).unwrap();
        for text in [r#"{"mode":"dry"}"#, "{not json"] {
            fs::write(&store.path, text).unwrap();
            store.move_work_in_background();
            assert_eq!(fs::read_to_string(&store.path).unwrap(), text);
        }
    }

    #[test]
    fn the_panel_can_be_chosen_and_is_stored_in_lowercase() {
        let settings = Settings {
            default_view: View::Panel,
            ..Settings::default()
        };
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["defaultView"], "panel");
    }

    #[test]
    fn a_missing_file_loads_defaults() {
        let (_dir, store) = store();
        assert_eq!(store.load(), Settings::default());
    }

    #[test]
    fn what_is_saved_is_loaded_back() {
        let (_dir, store) = store();
        let mut settings = Settings {
            appearance: Appearance::Popover,
            show_mascot: false,
            ..Settings::default()
        };
        settings.shortcuts.insert("pause".into(), "Ctrl+Alt+K".into());
        store.save(&settings).unwrap();
        assert_eq!(store.load(), settings);
    }

    #[test]
    fn a_file_with_the_mascot_style_keeps_its_other_settings_and_shows_the_bar_and_the_mascot() {
        let (_dir, store) = store();
        store.save(&Settings::default()).unwrap();
        fs::write(&store.path, r#"{"appearance":"mascot","defaultView":"panel","privateMode":true}"#).unwrap();
        let loaded = store.load();
        assert_eq!((loaded.appearance, loaded.show_mascot), (Appearance::Pill, true));
        assert_eq!((loaded.default_view, loaded.private_mode), (View::Panel, true));
    }

    #[test]
    fn a_file_from_before_the_mascot_switch_shows_the_mascot() {
        let (_dir, store) = store();
        store.save(&Settings::default()).unwrap();
        fs::write(&store.path, r#"{"appearance":"popover"}"#).unwrap();
        let loaded = store.load();
        assert_eq!((loaded.appearance, loaded.show_mascot), (Appearance::Popover, true));
    }

    #[test]
    fn the_bar_and_the_mascot_change_apart_from_each_other() {
        let before = Settings::default();
        let moved = Settings { appearance: Appearance::Popover, ..before.clone() };
        let alone = Settings { show_mascot: false, ..before.clone() };
        assert_eq!(before.look_change(&before), LookChange { moves_bar: false, mascot: false });
        assert_eq!(before.look_change(&moved), LookChange { moves_bar: true, mascot: false });
        assert_eq!(before.look_change(&alone), LookChange { moves_bar: false, mascot: true });
        assert_eq!(alone.look_change(&before), LookChange { moves_bar: false, mascot: true });
    }

    fn custom(address: Option<&str>) -> Settings {
        Settings {
            model: ModelRef::parse("custom/my-model").unwrap(),
            custom_address: address.map(String::from),
            ..Settings::default()
        }
    }

    #[test]
    fn a_custom_address_is_saved_and_a_file_from_before_it_has_none() {
        let (_dir, store) = store();
        let settings = custom(Some("https://my-server/v1"));
        store.save(&settings).unwrap();
        assert_eq!(store.load(), settings);
        assert_eq!(serde_json::to_value(&settings).unwrap()["customAddress"], "https://my-server/v1");
        fs::write(&store.path, r#"{"model":{"provider":"custom","model":"my-model"}}"#).unwrap();
        assert_eq!(store.load(), custom(None));
    }

    #[test]
    fn the_worker_gets_the_entered_address_before_the_shells_and_only_for_a_custom_server() {
        let shell = |name: &str| (name == ADDRESS_VARIABLE).then(|| "http://from-shell/v1".to_string());
        let given = |settings: &Settings, shell: &dyn Fn(&str) -> Option<String>| settings.address_env(shell).map(|(name, value)| {
            assert_eq!(name, "VAYUN_API_BASE");
            value
        });
        assert_eq!(given(&custom(Some("https://entered/v1")), &shell).as_deref(), Some("https://entered/v1"));
        assert_eq!(given(&custom(None), &shell).as_deref(), Some("http://from-shell/v1"));
        assert_eq!(given(&custom(None), &|_| None), None);
        let openrouter = Settings {
            model: ModelRef::parse("openrouter/example").unwrap(),
            ..custom(Some("https://entered/v1"))
        };
        assert_eq!(given(&openrouter, &shell), None);
    }

    #[test]
    fn a_new_address_or_another_voice_needs_a_new_worker() {
        let gemini = Settings {
            voice_source: Some(VoiceSource::Gemini),
            ..Settings::default()
        };
        assert!(Settings::default().restarts_worker(&gemini));
        assert!(!gemini.restarts_worker(&gemini.clone()));
        assert!(custom(Some("https://one/v1")).restarts_worker(&custom(Some("https://two/v1"))));
        assert!(!custom(Some("https://one/v1")).restarts_worker(&custom(Some("https://one/v1"))));
    }

    #[test]
    fn a_corrupt_file_loads_defaults() {
        let (_dir, store) = store();
        store.save(&Settings::default()).unwrap();
        fs::write(&store.path, "{ not json").unwrap();
        assert_eq!(store.load(), Settings::default());
    }

    #[test]
    fn a_file_from_an_older_version_keeps_what_it_has_and_fills_the_rest() {
        let (_dir, store) = store();
        store.save(&Settings::default()).unwrap();
        fs::write(&store.path, r#"{"appearance":"popover","someRemovedField":1}"#).unwrap();
        let loaded = store.load();
        assert_eq!(loaded.appearance, Appearance::Popover);
        assert_eq!(loaded.model, Settings::default().model);
    }

    #[test]
    fn shortcut_hints_are_shown_unless_switched_off_even_in_an_older_file() {
        let (_dir, store) = store();
        store.save(&Settings::default()).unwrap();
        fs::write(&store.path, r#"{"appearance":"popover"}"#).unwrap();
        assert!(store.load().show_shortcut_hints);
        let json = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(json["showShortcutHints"], true);
    }

    #[test]
    fn older_files_use_safe_defaults_and_explicit_choices_round_trip() {
        let (_dir, store) = store();
        store.save(&Settings::default()).unwrap();
        fs::write(&store.path, r#"{"appearance":"popover","showShortcutHints":false}"#).unwrap();
        let loaded = store.load();
        assert!(!loaded.show_shortcut_hints);
        assert_eq!(loaded.model, ModelRef::demo());
        assert!(!loaded.check_updates && !loaded.keep_history && !loaded.mic_on && !loaded.voice_approvals);
        assert!(loaded.confirm_all);
        let opted_in = Settings {
            model: ModelRef::parse("ollama/example").unwrap(),
            check_updates: true,
            keep_history: true,
            mic_on: true,
            voice_approvals: true,
            confirm_all: false,
            ..loaded
        };
        store.save(&opted_in).unwrap();
        assert_eq!(store.load(), opted_in);
        let json = serde_json::to_value(&opted_in).unwrap();
        assert_eq!(json["checkUpdates"], true);
        assert_eq!(json["voiceApprovals"], true);
    }

    fn talking_to_qwen() -> Settings {
        Settings {
            voice_source: Some(VoiceSource::Qwen),
            voice_on: Some(true),
            voice_pictures: BTreeMap::from([(VoiceSource::Qwen, VoicePictures { task: true, idle: false })]),
            ..Settings::default()
        }
    }

    #[test]
    fn cloud_voice_as_it_was_left_is_loaded_back_and_an_older_file_has_no_choice() {
        let (_dir, store) = store();
        store.save(&talking_to_qwen()).unwrap();
        assert_eq!(store.load(), talking_to_qwen());
        let json = serde_json::to_value(talking_to_qwen()).unwrap();
        assert_eq!(json["voiceOn"], true);
        assert_eq!(json["voicePictures"], serde_json::json!({"qwen": {"task": true, "idle": false}}));
        fs::write(&store.path, r#"{"voiceSource":"qwen","keepHistory":false}"#).unwrap();
        let older = store.load();
        assert_eq!((older.voice_source, older.voice_on, older.keep_history), (Some(VoiceSource::Qwen), None, false));
        assert!(older.voice_pictures.is_empty());
        fs::write(&store.path, r#"{"privateMode":true,"voicePictures":{"later":{"task":true,"idle":true}}}"#).unwrap();
        assert!(store.load().private_mode && store.load().voice_pictures.is_empty());
    }

    #[test]
    fn private_mode_and_another_voice_end_the_choices_for_cloud_voice() {
        let before = talking_to_qwen();
        assert_eq!(before.clone().with_voice_consent_since(&before), before);
        let private = Settings { private_mode: true, ..before.clone() }.with_voice_consent_since(&before);
        assert!(private.voice_on.is_none() && private.voice_pictures.is_empty());
        let off = Settings { private_mode: true, voice_on: Some(false), ..before.clone() };
        assert_eq!(off.with_voice_consent_since(&before).voice_on, Some(false), "turned off stays off");
        let other = Settings { voice_source: Some(VoiceSource::Gemini), ..before.clone() }.with_voice_consent_since(&before);
        assert_eq!((other.voice_on, other.voice_pictures), (None, before.voice_pictures));
    }

    #[test]
    fn the_switch_is_kept_for_the_voice_in_use_only() {
        let unset = Settings { voice_on: None, ..talking_to_qwen() };
        let on = |settings: Settings, source| settings.with_voice_on(source).map(|kept| kept.voice_on);
        assert_eq!(on(unset.clone(), Some(VoiceSource::Qwen)), Ok(Some(true)));
        assert!(on(unset, Some(VoiceSource::Gemini)).is_err());
        assert_eq!(on(talking_to_qwen(), None), Ok(Some(false)));
        assert!(on(Settings::default(), Some(VoiceSource::Gemini)).is_err());
        assert!(on(Settings::default(), Some(VoiceSource::Dictation)).is_err());
        assert!(on(Settings::default(), Some(VoiceSource::OpenAi)).is_err());
    }

    #[test]
    fn picking_gemini_where_it_is_the_voice_already_keeps_it_turned_off() {
        let off = Settings { voice_source: Some(VoiceSource::Gemini), voice_on: Some(false), ..Settings::default() };
        let picked = Settings { voice_source: Some(VoiceSource::Gemini), ..off.clone() };
        assert_eq!(picked.with_voice_consent_since(&off).voice_on, Some(false));
    }

    #[test]
    fn a_window_that_read_the_settings_earlier_brings_back_no_older_voice_choice_or_mode() {
        let stale = talking_to_qwen();
        let private = Settings { private_mode: true, ..stale.clone() }.from_window(&stale).with_voice_consent_since(&stale);
        let saved = Settings { keep_history: false, ..stale }.from_window(&private).with_voice_consent_since(&private);
        assert!(!saved.private_mode && !saved.keep_history);
        assert_eq!((saved.voice_on, saved.voice_pictures.len()), (None, 0));
        let dry = Settings { mode: OverlayMode::Dry, ..Settings::default() };
        assert_eq!(Settings::default().from_window(&dry).mode, OverlayMode::Dry);
        let seen = Settings { setup_seen: true, ..Settings::default() };
        assert!(Settings::default().from_window(&seen).setup_seen && seen.clone().from_window(&Settings::default()).setup_seen);
    }

    #[test]
    fn my_language_is_automatic_by_default_in_files_from_before_it_and_from_a_newer_version() {
        assert_eq!(Settings::default().language, Language::Auto);
        let older: Settings = serde_json::from_str(r#"{"privateMode":true}"#).unwrap();
        assert_eq!(older.language, Language::Auto);
        let newer: Settings = serde_json::from_str(r#"{"privateMode":true,"language":"tlh"}"#).unwrap();
        assert_eq!((newer.language, newer.private_mode), (Language::Auto, true));
        let picked: Settings = serde_json::from_str(r#"{"language":"zh-CN"}"#).unwrap();
        assert_eq!(picked.language, Language::SimplifiedChinese);
        assert_eq!(serde_json::to_value(&picked).unwrap()["language"], "zh-CN");
        assert_eq!(serde_json::to_value(Settings::default()).unwrap()["language"], "auto");
    }

    #[test]
    fn a_private_mode_file_from_before_the_shared_app_loads_into_private_mode_with_no_app_picked() {
        let (_dir, store) = store();
        store.save(&Settings::default()).unwrap();
        let older = r#"{
            "model": {"provider": "openrouter", "model": "anthropic/claude-haiku-5.5"},
            "appearance": "pill", "defaultView": "pill", "micOn": true, "confirmRisky": true,
            "confirmAll": false, "pauseOnInput": true, "privateMode": true, "keepHistory": true,
            "mcpEnabled": false, "shortcuts": {}, "showShortcutHints": true
        }"#;
        fs::write(&store.path, older).unwrap();
        let loaded = store.load();
        assert_eq!(loaded.model.to_string(), "openrouter/anthropic/claude-haiku-5.5");
        assert!(loaded.private_mode);
        assert_eq!(loaded.private_app, None);
        assert_eq!(loaded.shared_app(), Some(""));
    }

    #[test]
    fn only_private_mode_limits_the_agent_to_the_picked_app() {
        let picked = Settings {
            private_app: Some("Mail".into()),
            ..Settings::default()
        };
        assert_eq!(picked.shared_app(), None);
        let private = Settings {
            private_mode: true,
            ..picked
        };
        assert_eq!(private.shared_app(), Some("Mail"));
    }

    #[test]
    fn delegating_questions_is_explicit_and_does_not_restart_the_worker() {
        let mut chosen = Settings::default();
        assert!(!chosen.mcp_approvals);
        chosen.mcp_approvals = true;
        assert!(!Settings::default().restarts_worker(&chosen));
        assert_eq!(serde_json::to_value(&chosen).unwrap()["mcpApprovals"], true);
        for file in [r#"{"mcpEnabled":true}"#, r#"{"mcpApprovals":"yes"}"#] {
            assert!(!serde_json::from_str::<Settings>(file).unwrap().mcp_approvals);
        }
    }

    #[test]
    fn local_decision_model_is_opt_in_and_never_restarts_the_worker() {
        let before = Settings { mcp_enabled: true, ..Settings::default() };
        assert!(!before.local_decision_model);
        let chosen = Settings { local_decision_model: true, ..before.clone() };
        assert!(!before.restarts_worker(&chosen));
        assert!(!chosen.restarts_worker(&before));
        let value = serde_json::to_value(&chosen).unwrap();
        assert_eq!(value["localDecisionModel"], true);
        assert_eq!(serde_json::from_value::<Settings>(value).unwrap(), chosen);
        for file in [r#"{"privateMode":true}"#, r#"{"privateMode":true,"localDecisionModel":"yes"}"#] {
            let loaded = serde_json::from_str::<Settings>(file).unwrap();
            assert!(!loaded.local_decision_model);
            assert!(loaded.private_mode);
        }
    }

    #[test]
    fn a_change_the_worker_reads_at_start_restarts_it_and_others_do_not() {
        let before = Settings::default();
        let changed = [
            Settings {
                confirm_risky: false,
                ..before.clone()
            },
            Settings {
                confirm_all: false,
                ..before.clone()
            },
            Settings {
                pause_on_input: false,
                ..before.clone()
            },
            Settings {
                private_mode: true,
                ..before.clone()
            },
            Settings {
                model: ModelRef {
                    provider: "ollama".into(),
                    model: "qwen3-vl".into(),
                },
                ..before.clone()
            },
        ];
        for after in &changed {
            assert!(before.restarts_worker(after), "{after:?}");
        }
        let unpicked = Settings {
            private_mode: true,
            ..before.clone()
        };
        let picked = Settings {
            private_app: Some("Mail".into()),
            ..unpicked.clone()
        };
        assert!(unpicked.restarts_worker(&picked));
        let unread = [
            // It goes with each task.
            Settings {
                mode: OverlayMode::Dry,
                ..before.clone()
            },
            // Read when the person opens the bar.
            Settings {
                voice_on: Some(true),
                ..before.clone()
            },
            Settings {
                voice_pictures: talking_to_qwen().voice_pictures,
                ..before.clone()
            },
            Settings {
                show_mascot: false,
                ..before.clone()
            },
            Settings {
                private_app: Some("Mail".into()),
                ..before.clone()
            },
            // The overlay reads it, and gives it to the worker when cloud voice is turned on.
            Settings {
                voice_approvals: true,
                ..before.clone()
            },
            // The core puts it on each request and on cloud voice turned on, from the file as it is then.
            Settings {
                language: Language::English,
                ..before.clone()
            },
        ];
        for after in &unread {
            assert!(!before.restarts_worker(after), "{after:?}");
        }
    }

    #[test]
    fn background_input_defaults_off_and_restarts_the_worker_on_windows_only() {
        let older: Settings = serde_json::from_str(r#"{"privateMode":true}"#).unwrap();
        assert_eq!(serde_json::to_value(&older).unwrap()["backgroundInput"], false);
        let picked: Settings = serde_json::from_str(r#"{"privateMode":true,"backgroundInput":true}"#).unwrap();
        assert_eq!(serde_json::to_value(&picked).unwrap()["backgroundInput"], true);
        assert_eq!(older.restarts_worker(&picked), cfg!(windows));
        assert_eq!(picked.restarts_worker(&older), cfg!(windows));
    }

    #[test]
    fn early_start_is_off_in_older_files_and_a_change_restarts_the_worker() {
        let older: Settings = serde_json::from_str(r#"{"voiceSource":"gemini"}"#).unwrap();
        assert_eq!(serde_json::to_value(&older).unwrap()["earlyStart"], false);
        let picked: Settings = serde_json::from_str(r#"{"voiceSource":"gemini","earlyStart":true}"#).unwrap();
        assert_eq!(serde_json::to_value(&picked).unwrap()["earlyStart"], true);
        assert!(older.restarts_worker(&picked));
        assert!(picked.restarts_worker(&older));
        assert!(!picked.restarts_worker(&picked));
    }

    #[test]
    fn the_brain_is_off_by_default_and_never_in_private_mode() {
        let before = Settings::default();
        assert_eq!(before.task_model, TaskModel::Configured);
        assert_eq!(before.brain(), None);
        let chosen = Settings {
            task_model: TaskModel::QwenOmni,
            ..before.clone()
        };
        assert_eq!(chosen.brain(), Some(Brain::QwenOmni));
        assert!(before.restarts_worker(&chosen));
        let private = Settings {
            private_mode: true,
            ..chosen.clone()
        };
        assert_eq!(private.brain(), None);
        // Already in Private mode: picking the brain changes nothing the worker reads.
        let private_before = Settings {
            private_mode: true,
            ..before.clone()
        };
        assert!(!private_before.restarts_worker(&private));
    }

    #[test]
    fn every_switch_between_modes_needs_a_new_worker() {
        let with = |task_model| Settings { task_model, ..Settings::default() };
        let modes = [TaskModel::Configured, TaskModel::QwenOmni, TaskModel::GeminiLive];
        for from in modes {
            for to in modes {
                assert_eq!(with(from).restarts_worker(&with(to)), from != to, "{from:?} to {to:?}");
            }
        }
    }

    #[test]
    fn streaming_is_saved_under_the_bridges_own_name_and_loaded_back() {
        let (_dir, store) = store();
        let chosen = Settings { task_model: TaskModel::GeminiLive, ..Settings::default() };
        store.save(&chosen).unwrap();
        assert_eq!(serde_json::to_value(&chosen).unwrap()["taskModel"], Brain::GeminiLive.id());
        assert_eq!(store.load(), chosen);
    }

    #[test]
    fn the_task_model_is_stored_by_name_and_an_older_file_keeps_the_configured_model() {
        let (_dir, store) = store();
        let chosen = Settings {
            task_model: TaskModel::QwenOmni,
            ..Settings::default()
        };
        store.save(&chosen).unwrap();
        let text = fs::read_to_string(&store.path).unwrap();
        assert!(text.contains(r#""taskModel": "qwen-omni""#), "{text}");
        assert_eq!(store.load(), chosen);
        fs::write(&store.path, r#"{"micOn": false}"#).unwrap();
        assert_eq!(store.load().task_model, TaskModel::Configured);
        // A value from a newer version is the configured model, and the rest of the file is kept.
        fs::write(&store.path, r#"{"privateMode": true, "taskModel": "some-later-brain"}"#).unwrap();
        let later = store.load();
        assert_eq!(later.task_model, TaskModel::Configured);
        assert!(later.private_mode);
    }

    #[test]
    fn a_file_keeps_the_picked_voice_and_an_unknown_one_reads_as_dictation() {
        let picked = |voice| Settings {
            voice_source: Some(voice),
            ..Settings::default()
        };
        let read = |text: &str| serde_json::from_str::<Settings>(text).unwrap();
        assert_eq!(read(r#"{"privateMode":true}"#).voice_source, None);
        assert_eq!(
            read(r#"{"voiceSource":"dictation"}"#).voice_source,
            Some(VoiceSource::Dictation)
        );
        let unpicked = serde_json::to_string(&Settings::default()).unwrap();
        assert_eq!(read(&unpicked).voice_source, None);
        let newer = read(r#"{"voiceSource":"someday","privateMode":true}"#);
        assert_eq!(
            (newer.voice_source, newer.private_mode),
            (Some(VoiceSource::Dictation), true)
        );
        let kept = serde_json::to_string(&picked(VoiceSource::OpenAi)).unwrap();
        assert!(kept.contains(r#""voiceSource":"openai""#));
        assert_eq!(read(&kept).voice_source, Some(VoiceSource::OpenAi));
    }

    #[test]
    fn the_picked_app_is_saved_and_loaded_back() {
        let (_dir, store) = store();
        let settings = Settings {
            private_mode: true,
            private_app: Some("Mail".into()),
            ..Settings::default()
        };
        store.save(&settings).unwrap();
        assert_eq!(store.load(), settings);
        let json = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(json["privateApp"], serde_json::Value::Null);
    }

    #[test]
    fn the_file_never_holds_an_api_key() {
        let (_dir, store) = store();
        store.save(&Settings::default()).unwrap();
        let text = fs::read_to_string(&store.path).unwrap().to_lowercase();
        assert!(!text.contains("key"), "{text}");
    }
}
