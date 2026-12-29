//! Why a plan asks about a step that its words do not give away. Each reason is about
//! where a key or typed text goes, and that depends on the steps before it. Ported from
//! plan_runner.py and plan_steps.py. A reason only adds a warning: it approves nothing.
use super::{Observation, Step};
use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Risk {
    SecretField,
    SecretFocus,
    Erase,
    Tab,
    Dialog,
    ScreenChanged,
}

impl Risk {
    /// Fixed words for the person, put before the question. They quote nothing from the
    /// screen or the plan.
    pub(super) fn reason(self) -> &'static str {
        match self {
            Self::SecretField => "It goes into a password field. ",
            Self::SecretFocus => "It goes to whatever has the focus, which may be a password field. ",
            Self::Erase => "It deletes after a select all, so it may erase the whole field or document. ",
            Self::Tab => "It presses whatever Tab moved the focus to. ",
            Self::Dialog => "It goes to whatever has the focus, and a dialog is open. ",
            Self::ScreenChanged => "It presses the focused or default button after the screen changed. ",
        }
    }
}

/// What a key does to the focus and the selection. A step keeps this and not its text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Key {
    SelectAll,
    Erase,
    Tab,
    /// Return, Space or Escape: the focused or default button, or the end of a dialog.
    Press,
    /// A shortcut not known to only edit or move, such as Ctrl+O.
    Opens,
    /// Any other key, and every step that is not a key.
    Other,
}

impl Key {
    pub(super) fn of(kind: &str, text: &str) -> Self {
        const SUPER: u8 = 1;
        const CTRL: u8 = 2;
        const ALT: u8 = 4;
        const SHIFT: u8 = 8;
        if kind != "key" {
            return Self::Other;
        }
        let text = text.trim().to_lowercase();
        // The key comes last and can be a plus itself.
        let (before, key) = match text.strip_suffix('+') {
            Some(before) => (before.trim_end().trim_end_matches('+'), "+"),
            None => text.rsplit_once('+').unwrap_or(("", &text)),
        };
        let mut held = 0;
        for name in before.split('+').map(str::trim).filter(|name| !name.is_empty()) {
            held |= match name {
                "cmd" | "command" | "meta" | "super" | "win" | "windows" => SUPER,
                "ctrl" | "control" => CTRL,
                "alt" | "option" | "opt" => ALT,
                "shift" => SHIFT,
                _ => return Self::Opens,
            };
        }
        let key = key.trim();
        let moves = matches!(
            key,
            "left" | "right" | "up" | "down" | "home" | "end" | "pageup" | "pagedown"
        );
        match (held, key) {
            (0 | SHIFT, "tab") => Self::Tab,
            (SUPER | CTRL, "a") => Self::SelectAll,
            (0, "return" | "enter" | "space" | "spacebar" | "escape" | "esc") => Self::Press,
            (0, "delete" | "del" | "backspace" | "forwarddelete" | "forward_delete") => Self::Erase,
            (0, _) => Self::Other,
            // Only typing: a capital letter or a symbol.
            (SHIFT, _) if moves || key.chars().count() == 1 => Self::Other,
            (SUPER | CTRL, "x" | "v" | "y" | "f" | "g") | (SUPER, "c" | "z") => Self::Other,
            (_, "z" | "g") if matches!(held, 9 | 10) => Self::Other,
            _ if moves && matches!(held, SUPER | CTRL | ALT | 9 | 10 | 12) => Self::Other,
            _ => Self::Opens,
        }
    }
}

#[derive(Clone, Copy)]
struct Act<'a> {
    kind: &'a str,
    key: Key,
    /// The control it acts on. None: a point, or whatever has the focus.
    element: Option<u64>,
}

impl<'a> Act<'a> {
    fn of(step: &'a Step, seen: &Observation) -> Self {
        // A recognised line is a place in a picture. The driver checks that the focused
        // control covers it, but nothing says which field of that control has the focus.
        let control = step.target.as_ref().map(|(id, _)| *id);
        Self {
            kind: &step.kind,
            key: step.key,
            element: control.filter(|_| seen.visual.is_none()),
        }
    }
}

/// What the steps run so far mean for the next one.
#[derive(Default)]
pub(super) struct Past {
    selected_all: bool,
    screen_changed: bool,
    // A dialog on its own is another window, and this grammar ends the plan there.
    dialog: bool,
    // Since a read last told where the focus is.
    tabbed: bool,
    focus: Option<Focus>,
}

#[derive(Clone, Copy)]
enum Focus {
    In(u64),
    Unknown,
}

impl Past {
    fn ran(&mut self, act: Act<'_>) {
        self.selected_all |= act.key == Key::SelectAll;
        self.tabbed |= act.key == Key::Tab;
        let clicks = matches!(act.kind, "click" | "double_click");
        match act.element {
            Some(id) if clicks || act.kind == "type" => self.focus = Some(Focus::In(id)),
            _ if clicks || matches!(act.key, Key::Tab | Key::Press | Key::Opens) => self.focus = Some(Focus::Unknown),
            _ => {}
        }
    }

    fn read(&mut self) {
        self.tabbed = false;
        self.focus = None;
    }

    /// The step ran and its check held in `seen`. Recognised text never tells where the
    /// focus is, so what the steps did to it still counts after such a read.
    pub(super) fn passed(&mut self, step: &Step, seen: &Observation) {
        self.ran(Act::of(step, seen));
        self.screen_changed |= step.expected.is_none();
        if seen.visual.is_none() {
            self.read();
        }
    }

    /// `reported` is where the last read saw the focus. `secret` tells whether a control is
    /// a password field, or for None whether any is.
    fn why(&self, act: Act<'_>, reported: Option<u64>, secret: impl Fn(Option<u64>) -> bool) -> Option<Risk> {
        if !matches!(act.kind, "type" | "key") {
            return None;
        }
        if act.element.is_some() {
            return secret(act.element).then_some(Risk::SecretField);
        }
        let focus = match self.focus {
            None => reported,
            Some(Focus::In(id)) => Some(id),
            Some(Focus::Unknown) => None,
        };
        if secret(focus) {
            return Some(Risk::SecretFocus);
        }
        let presses = act.key == Key::Press;
        match () {
            () if act.key == Key::Erase && self.selected_all => Some(Risk::Erase),
            () if presses && self.tabbed => Some(Risk::Tab),
            () if self.dialog => Some(Risk::Dialog),
            () if presses && self.screen_changed => Some(Risk::ScreenChanged),
            () => None,
        }
    }
}

/// Why this step, about to run on what `seen` shows, needs a warning of its own.
pub(super) fn of(step: &Step, past: &Past, seen: &Observation) -> Option<Risk> {
    past.why(Act::of(step, seen), None, |id| seen.secret(id))
}

/// Whether words of a step or of the screen speak of sending, paying, deleting
/// or confirming, by the lists that word the questions.
#[cfg(any(windows, test))]
fn speaks_of_it(text: &str) -> bool {
    #[cfg(test)]
    READ.with(|read| read.set(read.get() + 1));
    crate::native_agent::commits(text)
}

#[cfg(test)]
thread_local! {
    /// How often this test read words by the lists. The first time costs a megabyte in the MCP process.
    pub(super) static READ: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Only the Windows app keeps to pixels. Without the lists nothing is ruled out.
#[cfg(not(any(windows, test)))]
fn speaks_of_it(_: &str) -> bool {
    true
}

/// Whether a step may submit something whatever its words say: `marked` by its
/// own author, or Return and Space, which press a button.
pub(super) fn commits(kind: &str, text: &str, marked: bool) -> bool {
    let key = text.trim().to_lowercase();
    let pressed = key.rsplit('+').next().unwrap_or_default().trim();
    match kind {
        "click" | "double_click" => marked,
        "key" => marked || matches!(pressed, "return" | "enter" | "kp_enter" | "space" | "spacebar"),
        _ => false,
    }
}

/// A changed picture says that something happened. It never says that a
/// submission went through, and with pixels only there is no other evidence.
pub(super) fn unproven(step: &Step, seen: &Observation) -> bool {
    let presses = matches!(step.kind.as_str(), "click" | "double_click" | "key");
    let named = || step.target.as_ref().is_some_and(|(_, label)| speaks_of_it(label));
    seen.pixels && step.expected.is_none() && presses && (step.commits || speaks_of_it(&step.title) || named())
}

/// Whether a recognised line may belong to a password field. A picture has no roles, so
/// its caption or its dots must do. PIN is written in capitals: "Pin to Start" is not one.
/// Its ends are told from English letters only, as other languages write on without a space.
pub(super) fn names_a_secret(line: &str) -> bool {
    static WORDS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)pass[ -]?(?:word|code|phrase)|passwort|kennwort|wachtwoord|mot de passe|contrase[nñ]a|\bsenha\b",
            r"|парол|密码|密碼|口令|パスワード|暗証番号|비밀번호|암호|รหัสผ่าน|รหัสลับ|पासवर्ड",
            r"|(?-u:\b)(?:otp|cvv|cvc)(?-u:\b)|(?-u:\b)(?-i:PIN)(?-u:\b)|[•●∙⦁]{3}|\*{4}"
        ))
        .unwrap()
    });
    WORDS.is_match(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::collections::HashMap;

    const CASES: &str = include_str!("../../../../qa/windows-runtime/gate-cases.json");

    #[derive(serde::Deserialize)]
    struct Cases {
        chords: Vec<(String, bool)>,
        trees: HashMap<String, Vec<(u64, String)>>,
        plan: Vec<Case>,
    }

    #[derive(serde::Deserialize)]
    struct Case {
        name: String,
        tree: String,
        focus: Option<u64>,
        ran: Vec<Value>,
        read: usize,
        #[serde(default)]
        dialog: bool,
        #[serde(default)]
        screen_changed: bool,
        step: Value,
        risk: Option<String>,
    }

    fn act(step: &Value) -> Act<'_> {
        let kind = step["kind"].as_str().unwrap();
        Act {
            kind,
            key: Key::of(kind, step["text"].as_str().unwrap_or_default()),
            element: step["element"].as_u64(),
        }
    }

    fn seen(text: &str) -> Observation {
        let reply = json!({"outcome":"ran","is_error":false,"note":"","content":[{"type":"text","text":text}]});
        Observation::read(&reply, "X", false).unwrap()
    }

    #[test]
    fn the_reasons_are_those_of_python() {
        let cases: Cases = serde_json::from_str(CASES).unwrap();
        assert!(cases.plan.len() > 40);
        for case in &cases.plan {
            let rows = &cases.trees[&case.tree];
            let lines: Vec<_> = rows.iter().map(|(id, words)| format!("\t{id} {words}")).collect();
            let seen = seen(&format!(
                "Window 0: \"Page\", App: \"X\"\nTree: full\n{}",
                lines.join("\n")
            ));
            let mut past = Past::default();
            for (n, step) in case.ran.iter().enumerate() {
                past.ran(act(step));
                if n + 1 == case.read {
                    past.read();
                }
            }
            (past.dialog, past.screen_changed) = (case.dialog, case.screen_changed);
            let why = past.why(act(&case.step), case.focus, |id| seen.secret(id));
            let expected = match case.risk.as_deref() {
                Some("secret_field") => Some(Risk::SecretField),
                Some("secret_focus") => Some(Risk::SecretFocus),
                Some("erase") => Some(Risk::Erase),
                Some("tab") => Some(Risk::Tab),
                Some("dialog") => Some(Risk::Dialog),
                Some("screen_changed") => Some(Risk::ScreenChanged),
                Some("marked" | "chord" | "label") | None => None,
                Some(other) => panic!("{other}"),
            };
            // A step can be marked by its own words and have one of these reasons too.
            if !matches!(case.risk.as_deref(), Some("marked" | "chord" | "label")) {
                assert_eq!(why, expected, "{}", case.name);
            }
            // The rest is in the step's own words. A key without an element is not in this grammar.
            let Some(id) = case.step["element"].as_u64().or(rows.first().map(|row| row.0)) else {
                panic!("{}", case.name);
            };
            let mut item = case.step.clone();
            item["title"] = json!("Go on");
            item["expect"] = json!({"kind":"screen_change"});
            item["element"] = json!(id);
            item["label"] = json!(rows.iter().find(|row| row.0 == id).unwrap().1);
            let Some(mut step) = Step::parse("X", &item) else {
                assert!(case.name.starts_with("forward delete"), "{}", case.name);
                continue;
            };
            assert!(seen.bind(&mut step), "{}", case.name);
            assert_eq!(step.risky || why.is_some(), case.risk.is_some(), "{}", case.name);
        }
    }

    #[test]
    fn a_shortcut_python_asks_about_is_refused_or_marked() {
        let cases: Cases = serde_json::from_str(CASES).unwrap();
        for (chord, asked) in cases.chords {
            assert_eq!(Key::of("key", &chord) == Key::Opens, asked, "{chord}");
            let step = json!({"kind":"key","title":"Go on","text":chord,"element":1,"label":"Text",
                "expect":{"kind":"screen_change"}});
            // This grammar marks every shortcut, the harmless ones too.
            if let Some(step) = Step::parse("X", &step).filter(|_| asked) {
                assert!(step.risky, "{chord}");
            }
        }
        for (chord, key) in [
            ("spacebar", Key::Press),
            ("Win+A", Key::SelectAll),
            ("ctrl++", Key::Opens),
            ("nonsense+a", Key::Opens),
            ("shift++", Key::Other),
            ("ctrl+alt+a", Key::Opens),
            ("alt+shift+left", Key::Other),
            ("ctrl+shift+a", Key::Opens),
        ] {
            assert_eq!(Key::of("key", chord), key, "{chord}");
        }
        assert_eq!(Key::of("type", "tab"), Key::Other);
    }

    #[test]
    fn recognised_text_never_says_where_the_focus_is() {
        let picture = |rows: &str| {
            seen(&format!(
                "Window 1, App: \"X\"; Visual: {}\nTree: full\n{rows}",
                "ab".repeat(32)
            ))
        };
        let step = |kind: &str, text: &str| {
            let mut item = json!({"kind":kind,"title":"Go on","element":1,"label":"Name",
                "expect":{"kind":"tree_text","text":"Next"}});
            if kind != "click" {
                item["text"] = json!(text);
            }
            Step::parse("X", &item).unwrap()
        };
        let form = picture("1 visual Name\n2 visual Password");
        let plain = picture("1 visual Name\n2 visual Open");
        let mut past = Past::default();
        assert_eq!(of(&step("type", "a"), &past, &form), Some(Risk::SecretFocus));
        assert_eq!(of(&step("click", ""), &past, &form), None);
        assert_eq!(of(&step("type", "a"), &past, &plain), None);
        // A click on a line may move the focus to any field near it.
        past.passed(&step("click", ""), &form);
        assert_eq!(of(&step("type", "a"), &past, &form), Some(Risk::SecretFocus));
        assert_eq!(of(&step("key", "return"), &past, &plain), None);
        // Each check reads the window again, and still nobody has seen what Tab reached.
        past.passed(&step("key", "tab"), &plain);
        past.passed(&step("type", "a"), &plain);
        assert_eq!(of(&step("key", "return"), &past, &plain), Some(Risk::Tab));
        assert_eq!(of(&step("key", "delete"), &past, &plain), None);
        past.passed(&step("key", "ctrl+a"), &plain);
        assert_eq!(of(&step("key", "delete"), &past, &plain), Some(Risk::Erase));
        let mut past = Past::default();
        let mut changed = step("click", "");
        changed.expected = None;
        past.passed(&changed, &plain);
        assert_eq!(of(&step("key", "enter"), &past, &plain), Some(Risk::ScreenChanged));
        assert_eq!(of(&step("type", "a"), &past, &plain), None);
    }

    #[test]
    fn a_password_field_in_a_picture_is_told_by_its_caption_or_its_dots() {
        for line in [
            "Password",
            "Enter your passcode",
            "Pass phrase",
            "Forgot your password?",
            "Passwort",
            "Contraseña",
            "Пароль:",
            "密码",
            "パスワード",
            "비밀번호",
            "รหัสผ่าน",
            "पासवर्ड",
            "PIN",
            "OTP",
            "请输入PIN码",
            "PINコード",
            "ใส่รหัสOTPที่ได้รับ",
            "CVV번호",
            "●●●●",
            "****",
        ] {
            assert!(names_a_secret(line), "{line}");
        }
        for line in [
            "Name",
            "Pin to Start",
            "PINE TREE",
            "Hotplate",
            "Passport",
            "Compass",
            "Senhas-feira",
            "• One",
            "2 * 3 ** 4",
            "รหัสสินค้า",
        ] {
            assert!(!names_a_secret(line), "{line}");
        }
    }
}
