//! Speech to text on this computer, for the bar's microphone.
//!
//! The webview's own speech recognition gives no text inside the app's WKWebView, so on macOS the app
//! listens itself: the microphone (or a recording, see [`frames`]) gives 16 kHz frames, and the system's
//! speech recogniser turns them into text, on this Mac only. The bar gets `voice-text` events with what was
//! heard so far and, at the end of a sentence, the final text; `voice-ended` says why listening stopped.

pub mod frames;
pub(crate) mod duplex;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(windows, test))]
mod windows;

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

/// Text heard so far in one sentence; `final` closes the sentence.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Heard {
    pub text: String,
    #[serde(rename = "final")]
    pub is_final: bool,
}

/// What listening reports to the bar.
#[derive(Debug, Clone, PartialEq)]
pub enum VoiceEvent {
    Text(Heard),
    /// Listening stopped on its own.
    Ended(Stopped),
}

/// Whether a stop lasts until the person changes something in System Settings, or may pass on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StopKind {
    /// A permission was refused, Dictation is off, or the language does not run on this Mac.
    Lasting,
    /// No microphone, an audio engine that would not start, a recognition that broke off: trying again may work.
    Passing,
}

/// Why listening stopped, sent to the bar as the `voice-ended` payload: the reason is for the person, the kind
/// tells the bar whether to keep the mic (it tries again the next time listening is asked for) or grey it out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stopped {
    pub reason: String,
    pub kind: StopKind,
}

impl Stopped {
    pub fn lasting(reason: impl Into<String>) -> Self {
        Self { reason: reason.into(), kind: StopKind::Lasting }
    }

    /// `what` went wrong this time; the reason adds how to try again.
    pub fn passing(what: &str) -> Self {
        let what = what.trim_end();
        let what = if what.ends_with('.') { what.to_string() } else { format!("{what}.") };
        Self {
            reason: format!("{what} Turn the mic off and on, or reopen the bar, to try again. You can type instead."),
            kind: StopKind::Passing,
        }
    }
}

pub type Events = Arc<dyn Fn(VoiceEvent) + Send + Sync>;

/// The macOS on-device recogniser's error domain, and its code for "Siri and Dictation are disabled".
const LSR_DOMAIN: &str = "kLSRErrorDomain";
const LSR_DICTATION_OFF: isize = 201;

/// Why recognition kept failing: Dictation off lasts until the person turns it on; anything else may pass, and is
/// told in the system's own words.
pub fn stopped_reason(domain: &str, code: isize, description: &str) -> Stopped {
    if domain == LSR_DOMAIN && code == LSR_DICTATION_OFF {
        return Stopped::lasting(
            "Dictation is off on this Mac. Turn it on in System Settings → Keyboard → Dictation, then reopen Vayun. You can type instead.",
        );
    }
    Stopped::passing(&format!("Speech recognition stopped: {description}"))
}

/// Whether voice works here, and if not, why.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    pub available: bool,
    pub reason: Option<String>,
}

impl Status {
    pub fn available() -> Self {
        Self { available: true, reason: None }
    }
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self { available: false, reason: Some(reason.into()) }
    }
}

/// The microphone permission is off: the only device failure whose text points to System Settings.
#[cfg(not(windows))]
pub(crate) const DENIED_MIC: &str =
    "The microphone is off for Vayun. Turn it on in System Settings → Privacy & Security → Microphone, or type instead.";
/// Windows asks no question for desktop apps: the privacy switch alone decides, and the capture is refused.
#[cfg(windows)]
pub(crate) const DENIED_MIC: &str =
    "The microphone is off for desktop apps. Turn on \"Let desktop apps access your microphone\" in Settings → Privacy & security → Microphone, or type instead.";

/// How long without new words ends a sentence when the recogniser has not said it is final.
pub const QUIET: Duration = Duration::from_millis(1500);

/// One sentence being heard: passes on new text, and closes the sentence on the recogniser's final result
/// or after [`QUIET`].
#[derive(Debug, Default)]
pub struct Utterance {
    text: String,
    last: Option<Instant>,
}

impl Utterance {
    /// A result from the recogniser. Returns what the bar should hear, if anything changed.
    pub fn result(&mut self, text: &str, is_final: bool, now: Instant) -> Option<Heard> {
        let text = text.trim();
        if is_final {
            self.text.clear();
            self.last = None;
            return (!text.is_empty()).then(|| Heard { text: text.to_string(), is_final: true });
        }
        if text.is_empty() || text == self.text {
            return None;
        }
        self.text = text.to_string();
        self.last = Some(now);
        Some(Heard { text: self.text.clone(), is_final: false })
    }

    /// Closes the sentence if nothing new was heard for [`QUIET`].
    pub fn quiet(&mut self, now: Instant) -> Option<Heard> {
        let last = self.last?;
        (now.duration_since(last) >= QUIET).then(|| self.flush()).flatten()
    }

    /// Closes the sentence now with what was heard, if anything.
    pub fn flush(&mut self) -> Option<Heard> {
        self.last = None;
        let text = std::mem::take(&mut self.text);
        (!text.is_empty()).then_some(Heard { text, is_final: true })
    }
}

/// The listener for this system, kept as app state.
#[derive(Default)]
pub struct Voice {
    #[cfg(target_os = "macos")]
    engine: macos::MacVoice,
}

impl Voice {
    pub fn status(&self, locale: &str) -> Status {
        #[cfg(target_os = "macos")]
        return self.engine.status(locale);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = locale;
            Status::unavailable("This system has no built-in listener in Vayun yet.")
        }
    }

    pub fn start(&self, locale: &str, events: Events) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        return self.engine.start(locale, events);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (locale, events);
            Err("This system has no built-in listener in Vayun yet.".into())
        }
    }

    pub fn stop(&self) {
        #[cfg(target_os = "macos")]
        self.engine.stop();
    }
}

#[tauri::command]
pub fn voice_status(voice: tauri::State<'_, Voice>, locale: String) -> Status {
    voice.status(&locale)
}

#[tauri::command]
pub fn voice_start(app: AppHandle, locale: String) -> Result<(), String> {
    let sender = app.clone();
    let events: Events = Arc::new(move |event| match event {
        VoiceEvent::Text(heard) => {
            let _ = sender.emit("voice-text", heard);
        }
        VoiceEvent::Ended(stopped) => {
            let _ = sender.emit("voice-ended", stopped);
        }
    });
    app.state::<Voice>().start(&locale, events)
}

#[tauri::command]
pub fn voice_stop(voice: tauri::State<'_, Voice>) {
    voice.stop();
}

#[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
mod tests {
    use super::*;

    fn heard(text: &str, is_final: bool) -> Option<Heard> {
        Some(Heard { text: text.into(), is_final })
    }

    #[test]
    fn dictation_off_lasts_and_says_where_to_turn_it_on() {
        let stopped = stopped_reason("kLSRErrorDomain", 201, "Siri and Dictation are disabled");
        assert_eq!(stopped.kind, StopKind::Lasting);
        assert!(stopped.reason.contains("System Settings → Keyboard → Dictation"), "{}", stopped.reason);
    }

    #[test]
    fn other_recognition_failures_pass_and_keep_the_system_words() {
        let stopped = stopped_reason("kLSRErrorDomain", 300, "No speech");
        assert_eq!(stopped.kind, StopKind::Passing);
        assert!(stopped.reason.starts_with("Speech recognition stopped: No speech. Turn the mic off and on"), "{}", stopped.reason);
        assert_eq!(stopped_reason("NSCocoaErrorDomain", 201, "x").kind, StopKind::Passing);
    }

    #[test]
    fn a_passing_stop_says_how_to_try_again_once() {
        assert_eq!(Stopped::passing("No microphone was found.").reason, Stopped::passing("No microphone was found").reason);
        assert!(Stopped::passing("No microphone was found.").reason.contains("to try again"));
    }

    #[test]
    fn the_bar_gets_the_reason_and_a_named_kind() {
        let json = serde_json::to_value(Stopped::lasting("Off.")).unwrap();
        assert_eq!(json, serde_json::json!({ "reason": "Off.", "kind": "lasting" }));
        let json = serde_json::to_value(Stopped::passing("Gone")).unwrap();
        assert_eq!(json["kind"], "passing");
    }

    #[test]
    fn new_words_pass_on_and_repeats_do_not() {
        let now = Instant::now();
        let mut u = Utterance::default();
        assert_eq!(u.result("打开", false, now), heard("打开", false));
        assert_eq!(u.result("打开 ", false, now), None);
        assert_eq!(u.result("打开备忘录", false, now), heard("打开备忘录", false));
        assert_eq!(u.result("打开备忘录。", true, now), heard("打开备忘录。", true));
        assert_eq!(u.quiet(now + QUIET * 2), None, "a closed sentence does not close again");
    }

    #[test]
    fn a_pause_closes_the_sentence_with_what_was_heard() {
        let start = Instant::now();
        let mut u = Utterance::default();
        u.result("open notes", false, start);
        assert_eq!(u.quiet(start + QUIET / 2), None);
        assert_eq!(u.quiet(start + QUIET), heard("open notes", true));
        assert_eq!(u.quiet(start + QUIET * 3), None);
    }

    #[test]
    fn silence_closes_nothing_and_an_empty_final_is_dropped() {
        let now = Instant::now();
        let mut u = Utterance::default();
        assert_eq!(u.quiet(now + QUIET * 2), None);
        assert_eq!(u.result("  ", true, now), None);
        assert_eq!(u.flush(), None);
    }

    #[test]
    fn heard_text_reaches_the_bar_with_a_final_flag() {
        let json = serde_json::to_value(Heard { text: "hi".into(), is_final: true }).unwrap();
        assert_eq!(json, serde_json::json!({ "text": "hi", "final": true }));
    }
}
