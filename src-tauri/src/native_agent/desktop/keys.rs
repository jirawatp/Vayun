//! Key chords for the Windows driver. One place names every key it takes,
//! says why a shortcut needs a warning, and which ones can leave the window.
use super::Result;

pub(in crate::native_agent) const UNKNOWN_KEY: &str =
    "Unsupported key. Use one key or one chord such as ctrl+a. No input was sent.";
const SECURE: &str = "Windows takes Ctrl+Alt+Delete only from the keyboard. Press it yourself. No input was sent.";

// The order of the names in a warning. The driver takes them in any order.
const ORDER: [&str; 4] = ["super", "ctrl", "alt", "shift"];

/// One chord in the driver's spelling, for example `ctrl+shift+Left`.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::native_agent) struct Chord {
    modifiers: [bool; 4],
    key: Option<String>,
}

// Modifiers from the chord table in bridge plan_steps.py. On Windows a
// client may still send the macOS names for the same physical key.
fn modifier(name: &str) -> Option<usize> {
    Some(match name {
        "super" | "win" | "windows" | "cmd" | "command" | "meta" => 0,
        "ctrl" | "control" => 1,
        "alt" | "option" | "opt" => 2,
        "shift" => 3,
        _ => return None,
    })
}

fn named(key: &str) -> Option<&'static str> {
    Some(match key {
        "enter" | "return" => "Return",
        "escape" | "esc" => "Escape",
        "backspace" => "BackSpace",
        "delete" | "del" => "Delete",
        "insert" | "ins" => "Insert",
        "apps" | "contextmenu" => "Apps",
        "tab" => "Tab",
        "space" | "spacebar" => "space",
        "left" | "arrowleft" => "Left",
        "right" | "arrowright" => "Right",
        "up" | "arrowup" => "Up",
        "down" | "arrowdown" => "Down",
        "home" => "Home",
        "end" => "End",
        "pageup" | "page_up" | "page up" | "pgup" => "Page_Up",
        "pagedown" | "page_down" | "page down" | "pgdown" | "pgdn" => "Page_Down",
        "minus" => "-",
        "equal" | "equals" => "=",
        _ => return None,
    })
}

fn function(key: &str) -> Option<String> {
    let digits = key.strip_prefix('f')?;
    (!digits.starts_with('0')
        && digits.bytes().all(|b| b.is_ascii_digit())
        && matches!(digits.parse::<u8>(), Ok(1..=24)))
    .then(|| format!("F{digits}"))
}

impl Chord {
    /// Never type an unknown chord as text or split it into several presses.
    pub(in crate::native_agent) fn parse(text: &str) -> Result<Self> {
        let lower = text.to_ascii_lowercase();
        let (head, name) = if lower == "+" {
            ("", "+")
        } else if let Some(head) = lower.strip_suffix("++") {
            (head, "+")
        } else {
            lower.rsplit_once('+').unwrap_or(("", lower.as_str()))
        };
        if name.is_empty() || (head.is_empty() && lower.starts_with('+') && lower != "+") {
            return Err(UNKNOWN_KEY);
        }
        let mut chord = Self {
            modifiers: [false; 4],
            key: None,
        };
        for part in head.split('+').filter(|_| !head.is_empty()) {
            let at = modifier(part).ok_or(UNKNOWN_KEY)?;
            if std::mem::replace(&mut chord.modifiers[at], true) {
                return Err(UNKNOWN_KEY);
            }
        }
        if let Some(at) = modifier(name) {
            // The driver presses a bare modifier only on its own.
            if !head.is_empty() {
                return Err(UNKNOWN_KEY);
            }
            chord.modifiers[at] = true;
            return Ok(chord);
        }
        chord.key = Some(match name {
            // Shifted keys on the driver's fixed layout, as the SDK sends them.
            "+" | "plus" => {
                chord.modifiers[3] = true;
                "=".into()
            }
            "?" => {
                chord.modifiers[3] = true;
                "/".into()
            }
            one if one.len() == 1 && (one.as_bytes()[0].is_ascii_alphanumeric() || "-=[]\\;',./`".contains(one)) => {
                one.into()
            }
            other => named(other)
                .map(str::to_owned)
                .or_else(|| function(other))
                .ok_or(UNKNOWN_KEY)?,
        });
        if chord.modifiers[1] && chord.modifiers[2] && chord.key.as_deref() == Some("Delete") {
            return Err(SECURE);
        }
        Ok(chord)
    }

    fn spelled(&self, key: impl Fn(&str) -> String) -> String {
        let mut parts: Vec<String> = ORDER
            .iter()
            .zip(self.modifiers)
            .filter(|(_, held)| *held)
            .map(|(name, _)| (*name).to_owned())
            .collect();
        parts.extend(self.key.as_deref().map(key));
        parts.join("+")
    }

    #[cfg(any(windows, test))]
    pub(in crate::native_agent) fn driver(&self) -> String {
        self.spelled(str::to_owned)
    }

    fn normal(&self) -> String {
        self.spelled(|key| key.to_ascii_lowercase().replace('_', ""))
    }

    /// Esc is the person's stop key while a task runs. Only a chord that
    /// presses it needs the app to let it go.
    pub(in crate::native_agent) fn escape(&self) -> bool {
        self.key.as_deref() == Some("Escape")
    }

    /// The chord can open or select another window, menu or desktop.
    pub(in crate::native_agent) fn leaves(&self) -> bool {
        let [win, ctrl, alt, _] = self.modifiers;
        let key = self.key.as_deref();
        win || key.is_none()
            || (ctrl && self.escape())
            || (alt && matches!(key, Some("Tab" | "Escape" | "F4" | "space")))
    }

    /// Why this shortcut needs a warning. A list of the dangerous chords is
    /// never complete, so any modifier chord outside the harmless list has one.
    pub(in crate::native_agent) fn risk(&self) -> Option<&'static str> {
        const NAVIGATION: [&str; 8] = ["left", "right", "up", "down", "home", "end", "pageup", "pagedown"];
        let key = self.key.as_deref()?.to_ascii_lowercase().replace('_', "");
        let key = key.as_str();
        let name = self.normal();
        let known = match name.as_str() {
            "alt+f4" => "closes the window",
            "alt+tab" | "alt+shift+tab" | "ctrl+alt+tab" | "alt+escape" | "alt+shift+escape" => {
                "switches to another window"
            }
            "alt+space" => "opens the window's own menu",
            "ctrl+w" => "closes the window or tab",
            "ctrl+q" => "quits the app",
            "ctrl+return" => "sends (mail, chat)",
            "ctrl+escape" => "opens the Start menu",
            "ctrl+shift+escape" => "opens Task Manager",
            "shift+delete" => "deletes without the Recycle Bin",
            "super+l" => "locks the screen",
            "super+r" => "opens the Run box, which can start any program",
            "super+x" => "opens the system menu",
            "super+tab" => "switches to another window or desktop",
            "super+d" | "super+m" => "hides all windows",
            _ if self.modifiers[0] => "is a Windows shortcut outside this window",
            _ => "",
        };
        if !known.is_empty() {
            return Some(known);
        }
        let navigation = NAVIGATION.contains(&key);
        let harmless = match self.modifiers {
            [false, false, false, false] => true,
            // A printable key with Shift only types a character.
            [false, false, false, true] => navigation || key == "tab" || key.len() == 1,
            // Not ctrl+c or ctrl+z. In a terminal they interrupt and suspend.
            [false, true, false, false] => navigation || matches!(key, "a" | "x" | "v" | "y" | "f" | "g"),
            [false, true, false, true] => navigation || matches!(key, "z" | "g"),
            [false, false, true, _] => navigation,
            _ => false,
        };
        (!harmless).then_some("is a shortcut not known to be harmless")
    }

    /// The sentence for the question. It names the chord as it is sent.
    pub(in crate::native_agent) fn warning(&self) -> Option<String> {
        let name = self.normal();
        let mut text = match (self.risk(), &self.key) {
            (Some(why), _) => format!("The shortcut {name} {why}."),
            (None, None) => format!("The key {name} alone can open a system menu."),
            (None, _) if self.escape() => String::new(),
            _ => return None,
        };
        if self.escape() {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str("Esc stops Vayun at other times. It goes to the app only for this step.");
        }
        if self.leaves() {
            text.push_str(" It can leave this window. A new read is needed after it.");
        }
        Some(text)
    }
}

/// A sentence for the question about a `key` action, or none for a plain key.
pub(in crate::native_agent) fn warning(action: &serde_json::Value) -> Option<String> {
    if action["kind"] != "key" {
        return None;
    }
    Chord::parse(action["text"].as_str()?).ok()?.warning()
}

fn pressed(action: &serde_json::Value, test: fn(&Chord) -> bool) -> bool {
    action["kind"] == "key"
        && action["text"]
            .as_str()
            .is_some_and(|text| Chord::parse(text).is_ok_and(|chord| test(&chord)))
}

pub(in crate::native_agent) fn escape(action: &serde_json::Value) -> bool {
    pressed(action, Chord::escape)
}

pub(in crate::native_agent) fn leaves(action: &serde_json::Value) -> bool {
    pressed(action, Chord::leaves)
}

pub(in crate::native_agent) fn risky(action: &serde_json::Value) -> bool {
    pressed(action, |chord| chord.risk().is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn driver(text: &str) -> String {
        Chord::parse(text).unwrap().driver()
    }

    fn risk(text: &str) -> Option<&'static str> {
        Chord::parse(text).unwrap().risk()
    }

    #[test]
    fn every_key_the_driver_takes_has_one_spelling() {
        for (text, sent) in [
            ("Enter", "Return"),
            ("Esc", "Escape"),
            ("alt+tab", "alt+Tab"),
            ("Win+R", "super+r"),
            ("cmd+k", "super+k"),
            ("shift+ctrl+esc", "ctrl+shift+Escape"),
            ("ctrl+shift+alt+win+a", "super+ctrl+alt+shift+a"),
            ("f5", "F5"),
            ("alt+F24", "alt+F24"),
            ("ins", "Insert"),
            ("contextmenu", "Apps"),
            ("minus", "-"),
            ("equals", "="),
            ("+", "shift+="),
            ("plus", "shift+="),
            ("ctrl++", "ctrl+shift+="),
            ("?", "shift+/"),
            ("ctrl+?", "ctrl+shift+/"),
            ("ctrl+/", "ctrl+/"),
            ("`", "`"),
            ("\\", "\\"),
            ("win", "super"),
            ("Alt", "alt"),
            ("page up", "Page_Up"),
        ] {
            assert_eq!(driver(text), sent, "{text}");
        }
    }

    #[test]
    fn a_chord_that_cannot_be_read_never_becomes_text_or_several_keys() {
        for text in [
            "",
            "ab",
            "ctrl+",
            "+a",
            "ctrl+ctrl+a",
            "win+cmd+a",
            "ctrl+alt",
            "f0",
            "f25",
            "f05",
            "hyper+a",
            "a+b",
            "ctrl a",
            "é",
            "+++",
            "ctrl+alt+del",
            "Ctrl+Alt+Shift+Delete",
            "\n",
        ] {
            assert!(Chord::parse(text).is_err(), "{text:?}");
        }
        assert_eq!(Chord::parse("ctrl+alt+delete").unwrap_err(), SECURE);
    }

    #[test]
    fn the_chord_table_names_what_is_hard_to_take_back() {
        for (text, why) in [
            ("alt+f4", "closes the window"),
            ("ctrl+w", "closes the window or tab"),
            ("ctrl+q", "quits the app"),
            ("ctrl+enter", "sends (mail, chat)"),
            ("shift+del", "deletes without the Recycle Bin"),
            ("win+l", "locks the screen"),
        ] {
            assert_eq!(risk(text), Some(why), "{text}");
        }
        for text in [
            "ctrl+c",
            "ctrl+z",
            "ctrl+s",
            "alt+a",
            "ctrl+alt+t",
            "ctrl+shift+n",
            "ctrl+f5",
            "shift+f10",
            "ctrl+alt+shift+left",
            "win+a",
            "win+left",
            "win+shift+s",
            "ctrl+backspace",
            "shift+insert",
        ] {
            assert!(risk(text).is_some(), "{text}");
        }
        for text in [
            "a",
            "enter",
            "delete",
            "f5",
            "ctrl+a",
            "ctrl+x",
            "ctrl+v",
            "ctrl+y",
            "ctrl+f",
            "ctrl+g",
            "ctrl+left",
            "ctrl+shift+z",
            "ctrl+shift+end",
            "shift+tab",
            "shift+pgdn",
            "shift+8",
            "+",
            "?",
            "alt+left",
            "alt+shift+up",
        ] {
            assert_eq!(risk(text), None, "{text}");
        }
    }

    #[test]
    fn a_warning_names_the_chord_and_whether_it_can_leave_the_window() {
        let warning = |text: &str| Chord::parse(text).unwrap().warning();
        assert_eq!(warning("ctrl+a"), None);
        assert_eq!(warning("Return"), None);
        assert_eq!(
            warning("ctrl+w").unwrap(),
            "The shortcut ctrl+w closes the window or tab."
        );
        for text in ["alt+tab", "win+r", "ctrl+esc", "alt+esc", "alt+f4", "win", "alt"] {
            assert!(warning(text).unwrap().contains("can leave this window"), "{text}");
        }
        let escape = warning("Esc").unwrap();
        assert!(escape.contains("only for this step") && !escape.contains("leave"));
        for text in ["esc", "ctrl+shift+esc"] {
            assert!(super::escape(&serde_json::json!({"kind":"key","text":text})));
        }
        for action in [
            serde_json::json!({"kind":"key","text":"ctrl+w"}),
            serde_json::json!({"kind":"type","text":"esc"}),
            serde_json::json!({"kind":"key"}),
        ] {
            assert!(!super::escape(&action));
        }
    }
}
