//! Only trust a full observation of a single unblocked window. Match elements at the
//! driver's segment boundaries, never by searching for a number in desktop text.
use super::{ran, Step};
use regex::Regex;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

// The protocol header and the foreground window list have fixed separators.
// Keep the original quoted spans. A comma or escaped quote in a title must
// not be mistaken for a second app name or window reference.
fn digits(text: &str) -> Option<(&str, &str)> {
    let n = text.bytes().take_while(u8::is_ascii_digit).count();
    (n > 0).then(|| text.split_at(n))
}

fn quoted(text: &str) -> Option<(&str, &str)> {
    let mut chars = text.strip_prefix('"')?.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Some(text.split_at(at + 2)),
            '\\' => {
                chars.next()?;
            }
            _ => {}
        }
    }
    None
}

struct Header<'a> {
    number: &'a str,
    title: Option<&'a str>,
    app: &'a str,
    suffix: &'a str,
}

fn header(line: &str) -> Option<Header<'_>> {
    let (number, mut rest) = digits(line.strip_prefix("Window ")?)?;
    let mut title = None;
    if let Some(start) = rest.strip_prefix(": ") {
        let (name, tail) = quoted(start)?;
        title = Some(&name[1..name.len() - 1]);
        rest = tail;
    }
    let (app, tail) = quoted(rest.strip_prefix(", App: ")?)?;
    (matches!(tail, "" | ".") || tail.starts_with("; ")).then_some(Header {
        number,
        title,
        app,
        suffix: tail,
    })
}

fn visual_digest(suffix: &str) -> Option<[u8; 32]> {
    let hex = suffix.strip_prefix("; Visual: ")?;
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')) {
        return None;
    }
    let mut digest = [0; 32];
    for (i, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(digest)
}

fn listed_window(line: &str) -> Option<u64> {
    let (_, rest) = digits(line.strip_prefix("app=")?)?;
    let (window, suffix) = digits(rest.strip_prefix(" window=")?)?;
    suffix.strip_prefix(' ')?;
    window.parse().ok()
}

static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\p{L}\p{M}\p{N}\p{P}\p{S} ]+$").unwrap());

pub(super) fn printable(value: &str) -> bool {
    // For ASCII, the Unicode categories above are exactly space through '~'.
    if value.is_ascii() {
        return !value.is_empty() && value.bytes().all(|b| (b' '..=b'~').contains(&b));
    }
    NAME.is_match(value)
}

pub(super) fn app_name(name: &str) -> bool {
    !name.chars().all(char::is_numeric) && printable(name)
}

static HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z ]*(?: \[[^\]\n]*\])?: ").unwrap());
static REFERENCES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\belements? [0-9]+(?:\s*[–-]\s*[0-9]+)?").unwrap());
static TOGGLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\[[ x✓-]?\]|开关按钮|复选框|单选按钮|切换|\b(?:check ?box|switch|toggle|radio)\b").unwrap()
});
static SECRET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)protected: true|secure text|安全文本栏").unwrap());

fn is_toggle(line: &str) -> bool {
    // Avoid compiling the Unicode matcher for ordinary ASCII rows. Every ASCII
    // alternative starts with '[' or one of these keywords, in either case.
    if line.is_ascii() && !line.contains('[') {
        let candidate = line
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|word| {
                ["check", "checkbox", "switch", "toggle", "radio"]
                    .iter()
                    .any(|s| word.eq_ignore_ascii_case(s))
            });
        if !candidate {
            return false;
        }
    }
    TOGGLE.is_match(line)
}

// The bridge still runs its full multilingual gate on title, code and actual labels.
// Add conservative plan markers for non-ASCII labels, prices and short commitments
// (including ASCII words in other languages supported by gate.py).
static RISK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\$|USD|EUR|CNY|RMB|JPY|GBP|THB|(?:^|[^a-z])(?:",
        r"send|delet|remov|eras|empt|pay|purchas|buy|submit|transfer|publish|post|expedit|checkout|subscrib|",
        r"confirm|valid|conferm|bevestig|akkoord|envi|mand|pag|elimin|borr|compr|transfiere|public|",
        r"envo|soumet|paie|supprim|effac|achet|publi|virement|absend|(?:ab)?schick|einreich|bezahl|",
        r"entfern|kauf|submet|exclu|apag|invi|sped|cancell|acquist|pubblic|trasferi|verzend|verstuur|",
        r"versturen|indien|verwijder|wis|leegmaken|betaal|betal|koop|kopen|aankoop|bestel|overboek|overmaken)"
    ))
    .unwrap()
});

pub(super) struct Observation {
    pub(super) raw: String,
    pub(super) window: u64,
    pub(super) visual: Option<[u8; 32]>,
    body: String,
    // A duplicated ID is ambiguous, even if one of its labels matches.
    labels: HashMap<u64, Option<String>>,
    toggles: HashSet<u64>,
    /// The worker in this program listed these controls.
    native: bool,
    /// Nothing of a covered window goes to a decision model.
    pub(super) covered: bool,
    /// The worker keeps to the picture, so the picture is all the evidence.
    pub(super) pixels: bool,
}

const MAX_TREE_CHARS: usize = 512_000;

fn within_tree_limit(text: &str) -> bool {
    text.len() <= MAX_TREE_CHARS || (text.len() <= 4 * MAX_TREE_CHARS && text.chars().count() <= MAX_TREE_CHARS)
}

fn content(reply: &Value) -> Option<String> {
    let mut result = String::new();
    for block in reply["content"].as_array()? {
        if block["type"] != "text" {
            return None;
        }
        if !result.is_empty() {
            result.push('\n');
        }
        result.push_str(block["text"].as_str()?);
        if result.len() > 4 * MAX_TREE_CHARS {
            return None;
        }
    }
    within_tree_limit(&result).then_some(result)
}

fn plain(text: &str) -> String {
    text.replace('\u{200e}', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn matches_label(want: &str, shown: &str) -> bool {
    if want == shown && want.is_ascii() {
        return !want.trim().is_empty();
    }
    let want = plain(want);
    let shown = plain(shown);
    if want.is_empty() || want == shown {
        return !want.is_empty();
    }
    matches!(
        shown.strip_suffix(format!(" {want}").as_str()),
        Some(
            "text field"
                | "textfield"
                | "text box"
                | "text-input"
                | "text input"
                | "文本栏"
                | "文本框"
                | "安全文本栏"
                | "search field"
                | "button"
                | "按钮"
                | "push button"
                | "checkbox"
                | "check box"
                | "复选框"
                | "toggle"
                | "toggle button"
                | "开关按钮"
                | "switch"
                | "link"
                | "链接"
        )
    )
}

impl Observation {
    // The local session already knows the exact app spelling and document
    // serial. Only the canonical header from the native OCR index is valid.
    pub(super) fn local_visual(raw: &str, app: &str, window: u64) -> Option<Self> {
        if window == 0 || !within_tree_limit(raw) {
            return None;
        }
        let prefix = format!("Window {window}, App: {}", serde_json::to_string(app).ok()?);
        let digest = visual_digest(raw.lines().next()?.strip_prefix(&prefix)?)?;
        Self::read_visual(raw.to_owned(), window, digest, false)
    }

    // Row zero means not yet bound. Require an exact label with no other
    // plausible match, even if the other spelling only differs by case.
    pub(super) fn bind_local(&self, step: &mut Step) -> bool {
        let Some((id, want)) = &mut step.target else {
            return false;
        };
        let folded = want.to_lowercase();
        let mut matches = self.labels.iter().filter_map(|(&n, value)| {
            let shown = value.as_deref()?;
            (shown.to_lowercase() == folded).then_some((n, shown))
        });
        let Some((n, shown)) = matches.next() else { return false };
        if shown != want.as_str() || matches.next().is_some() || (*id != 0 && *id != n) {
            return false;
        }
        *id = n;
        step.risky |= !step.title.is_ascii() || RISK.is_match(&step.title);
        self.current(step)
    }

    // OCR labels are untrusted pixels, never legacy tree syntax. In
    // particular, a printed " | 2 button ..." cannot create another target.
    fn read_visual(raw: String, window: u64, digest: [u8; 32], keep_raw: bool) -> Option<Self> {
        let mut rows = raw.lines().skip(1);
        let mut mark = rows.next()?;
        let pixels = mark == super::PIXELS;
        if pixels || mark == super::RECOGNIZED {
            mark = rows.next()?;
        }
        if mark != "Tree: full" || raw.contains('\r') {
            return None;
        }
        let mut labels = HashMap::new();
        let mut toggles = HashSet::new();
        let mut body = String::new();
        // Lines containing the segment separator are omitted at the
        // source. The IDs still index the original OCR lines, leaving gaps.
        let mut previous = 0;
        for row in rows {
            let (number, rest) = row.split_once(' ')?;
            let (role, label) = rest.split_once(' ')?;
            let id = number.parse::<u64>().ok()?;
            let expected_role = if super::visual_status(label) {
                "status"
            } else {
                "visual"
            };
            if id <= previous
                || id > 256
                || number.starts_with('0')
                || !number.bytes().all(|b| b.is_ascii_digit())
                || role != expected_role
                || label.trim() != label
                || label.contains('|')
                || label.chars().count() > 500
                || label.contains("onScreen=false")
                || !printable(label)
            {
                return None;
            }
            if is_toggle(label) {
                toggles.insert(id);
            }
            previous = id;
            labels.insert(id, Some(label.to_owned()));
            body.push_str(label);
            body.push('\n');
        }
        if labels.is_empty() {
            return None;
        }
        Some(Self {
            raw: if keep_raw { raw } else { String::new() },
            window,
            visual: Some(digest),
            body,
            labels,
            toggles,
            native: false,
            covered: false,
            pixels,
        })
    }

    pub(super) fn read(reply: &Value, app: &str, keep_raw: bool) -> Option<Self> {
        if !ran(reply) {
            return None;
        }
        let raw = content(reply)?;
        if !raw.is_ascii() && raw.contains(['\u{0085}', '\u{2028}', '\u{2029}']) {
            return None;
        }
        let mut lines = raw.lines();
        let heading = header(lines.next()?)?;
        let window = heading.number.parse::<u64>().ok()?;
        if serde_json::from_str::<String>(heading.app).ok()?.to_lowercase() != app.to_lowercase() {
            return None;
        }
        // A malformed reserved header must not fall back to legacy parsing.
        if heading.suffix.split(';').any(|part| {
            part.trim_start()
                .get(..6)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("visual"))
        }) {
            let digest = visual_digest(heading.suffix)?;
            if heading.title.is_some()
                || heading.number != window.to_string()
                || reply["content"].as_array()?.len() != 1
            {
                return None;
            }
            return Self::read_visual(raw, window, digest, keep_raw);
        }
        let mut full = false;
        let (mut native, mut covered) = (false, false);
        let mut body = String::new();
        let mut labels = HashMap::new();
        let mut toggles = HashSet::new();
        let mut toggle_group = None;
        for row in lines {
            let line = row.trim_start();
            if row.contains('\r') {
                return None;
            }
            if line.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("tree:")) {
                if full || row != "Tree: full" {
                    return None;
                }
                full = true;
                continue;
            }
            if line.starts_with("Window ")
                || line.starts_with("App: ")
                || line.starts_with("Blocked by:")
                || line.starts_with("Detailed observation:")
                || line.contains("onScreen=false")
            {
                return None;
            }
            if !full || line.starts_with("AX:") {
                if let Some(rest) = row.strip_prefix(super::CONTROLS).filter(|_| !full) {
                    native = true;
                    covered = rest.starts_with(super::COVERED);
                }
                continue;
            }
            let depth = row.len() - line.len();
            if toggle_group.is_some_and(|previous| depth <= previous) {
                toggle_group = None;
            }
            let toggle = is_toggle(line);
            if toggle && line.ends_with(':') && toggle_group.is_none() {
                toggle_group = Some(depth);
            }
            for (n, part) in row.split(" | ").enumerate() {
                if n > 0 {
                    body.push_str(" | ");
                }
                let part = part.trim_start_matches('\t');
                let mut words = part;
                if n == 0 && part.contains(": ") {
                    if let Some(heading) = HEADING.find(part) {
                        body.push_str(heading.as_str());
                        words = &part[heading.end()..];
                    }
                }
                if let Some((id, label)) = words.split_once(' ') {
                    if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
                        let id: u64 = id.parse().ok()?;
                        if toggle || toggle_group.is_some() {
                            toggles.insert(id);
                        }
                        labels
                            .entry(id)
                            .and_modify(|entry| *entry = None)
                            .or_insert_with(|| Some(label.trim().to_owned()));
                        words = label;
                    }
                }
                body.push_str(words);
            }
            body.push('\n');
        }
        if !full || labels.is_empty() {
            return None;
        }
        // Only the literal lowercase prefix can start a reference. A plain
        // ASCII body also has no direction marks, so reuse its allocation.
        let body = if body.contains("element") {
            visible(&REFERENCES.replace_all(&body, ""))
        } else if body.is_ascii() {
            body
        } else {
            visible(&body)
        };
        Some(Self {
            raw: if keep_raw { raw } else { String::new() },
            window,
            visual: None,
            body,
            labels,
            toggles,
            native,
            covered,
            pixels: false,
        })
    }

    pub(super) fn visible(&self, reply: &Value) -> bool {
        // Private mode can deny the catalogue. Never treat an arbitrary driver error as proof.
        if reply["outcome"] == "not_run" {
            return reply["is_error"] == false
                && reply["note"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("Not run: Private mode shares only "));
        }
        if reply["outcome"] != "ran" || reply["note"] != "" {
            return false;
        }
        if reply["is_error"] != false {
            return false;
        }
        let Some(text) = content(reply) else { return false };
        let mut rows = text.lines().map(str::trim).filter(|s| !s.is_empty());
        let Some(first) = rows.next() else { return false };
        ran(reply) && rows.next().is_none() && listed_window(first) == Some(self.window)
    }

    /// Whether this element is a password field, or for None whether any may be.
    pub(super) fn secret(&self, id: Option<u64>) -> bool {
        match (id, self.visual) {
            (Some(id), None) => self.label(id).is_some_and(|words| SECRET.is_match(words)),
            (None, None) => SECRET.is_match(&self.body),
            (_, Some(_)) => self.body.lines().any(super::risk::names_a_secret),
        }
    }

    /// Every read like this one waits for its own answer from the person.
    pub(super) fn approved(&self) -> bool {
        self.visual.is_some() || self.native
    }

    fn label(&self, id: u64) -> Option<&str> {
        self.labels.get(&id)?.as_deref()
    }

    pub(super) fn current(&self, step: &mut Step) -> bool {
        let Some((id, label)) = &step.target else { return false };
        self.label(*id) == Some(label.as_str()) && self.bind(step)
    }

    pub(super) fn bind(&self, step: &mut Step) -> bool {
        let Some((id, label)) = &mut step.target else {
            return true;
        };
        let Some(shown) = self.label(*id) else { return false };
        let matches = if self.visual.is_some() {
            // A word like "button" can itself be part of the text on screen.
            plain(label) == plain(shown)
        } else {
            matches_label(label, shown)
        };
        if !matches {
            return false;
        }
        if self.toggles.contains(id)
            && step.expected.is_none()
            && matches!(step.kind.as_str(), "click" | "double_click")
        {
            return false;
        }
        step.risky |= !shown.is_ascii()
            || RISK.is_match(shown)
            || (matches!(step.kind.as_str(), "key" | "type") && SECRET.is_match(shown));
        if label.as_str() != shown {
            shown.clone_into(label);
        }
        true
    }

    pub(super) fn matches_caption(&self, title: &str) -> bool {
        // A tree may omit the document title. When it is present, bind the first
        // capture to that same document before requesting external advice.
        self.raw
            .lines()
            .next()
            .and_then(header)
            .is_some_and(|heading| heading.title.is_none_or(|s| s == title))
    }

    // The plan has already validated the app, window and every row of this raw
    // tree. Only reuse the parsed bindings after a successful new read of the
    // exact same bytes. Multi-block replies go through the full parser.
    pub(super) fn identical_read(&self, reply: &Value) -> bool {
        let Some([block]) = reply["content"].as_array().map(Vec::as_slice) else {
            return false;
        };
        !self.raw.is_empty()
            && ran(reply)
            && block["type"] == "text"
            && block["text"]
                .as_str()
                .is_some_and(|text| text == self.raw && within_tree_limit(text))
    }

    pub(super) fn same_window(&self, after: &Self) -> bool {
        self.window == after.window && self.visual.is_some() == after.visual.is_some()
    }

    // A pending visual action needs the document and every element binding.
    // The native observation also contains the exact digest of its source PNG.
    pub(super) fn same_document(&self, fresh: &Self) -> bool {
        fn content_lines(tree: &str) -> impl Iterator<Item = &str> {
            tree.lines()
                .filter(|line| !line.starts_with("AX:") && !line.starts_with("Tree:"))
        }
        !self.raw.is_empty()
            && self.same_window(fresh)
            && self.visual == fresh.visual
            && content_lines(&self.raw).eq(content_lines(&fresh.raw))
    }

    pub(super) fn changed(&self, after: &Self, expected: Option<&str>) -> bool {
        if !self.same_window(after) {
            return false;
        }
        if let Some(before) = self.visual {
            if after.visual == Some(before) {
                return false;
            }
            if expected.is_none() {
                return true;
            }
        }
        let Some(text) = expected else {
            return self.body != after.body;
        };
        let text = visible(text);
        !text.is_empty() && count(&after.body, &text) > count(&self.body, &text)
    }
}

fn visible(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect()
}

fn count(body: &str, text: &str) -> usize {
    let boundary = |side: Option<&u8>| side.is_some_and(u8::is_ascii_alphanumeric);
    let head = boundary(text.as_bytes().first());
    let tail = boundary(text.as_bytes().last());
    body.match_indices(text)
        .filter(|(start, _)| {
            (!head || !boundary(body.as_bytes()[..*start].last()))
                && (!tail || !boundary(body.as_bytes().get(*start + text.len())))
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_fresh_successful_text_read_can_reuse_the_parsed_tree() {
        let tree = "Window 1, App: \"Notes\"\nTree: full\n7 button เลือก";
        let good = json!({"outcome":"ran","is_error":false,"note":"","content":[{"type":"text","text":tree}]});
        let old = Observation::read(&good, "Notes", true).unwrap();
        assert!(old.identical_read(&good));
        assert!(!Observation::read(&good, "Notes", false).unwrap().identical_read(&good));
        for (field, value) in [
            ("outcome", json!("not_run")),
            ("is_error", json!(true)),
            ("note", json!("review")),
            ("content", json!([])),
            ("content", json!([{"type":"image","text":tree}])),
            (
                "content",
                json!([{"type":"text","text":tree},{"type":"text","text":"Blocked by: dialog"}]),
            ),
        ] {
            let mut reply = good.clone();
            reply[field] = value;
            assert!(!old.identical_read(&reply));
        }
        for changed in [
            tree.replace("Notes", "Other"),
            tree.replace("7 button", "8 button"),
            format!("{tree}\n"),
        ] {
            let mut reply = good.clone();
            reply["content"][0]["text"] = changed.into();
            assert!(!old.identical_read(&reply));
        }
    }

    #[test]
    fn tree_size_limit_counts_unicode_characters() {
        let mut text = "ก".repeat(MAX_TREE_CHARS);
        assert!(within_tree_limit(&text));
        text.push('x');
        assert!(!within_tree_limit(&text));
        assert!(!within_tree_limit(&"x".repeat(MAX_TREE_CHARS + 1)));
    }

    #[test]
    fn ascii_paths_match_the_unicode_rules() {
        for byte in 0u8..=127 {
            let s = char::from(byte).to_string();
            assert_eq!(printable(&s), NAME.is_match(&s));
            assert_eq!(printable(&format!("a{s}z")), NAME.is_match(&format!("a{s}z")));
        }
        for s in ["", "Notes", "ข้อความ", "单选按钮", "1\u{200e}2", "\u{00a0}"] {
            assert_eq!(printable(s), NAME.is_match(s));
        }
        for word in [
            "checkbox",
            "check box",
            "switch",
            "toggle",
            "radio",
            "check",
            "button",
            "[x]",
            "[✓]",
            "复选框",
            "ſwitch",
        ] {
            for text in [
                word.to_owned(),
                word.to_uppercase(),
                format!("1 {word} Foo"),
                format!("x{word}_y"),
            ] {
                assert_eq!(is_toggle(&text), TOGGLE.is_match(&text), "{text}");
            }
        }
    }
}

#[cfg(test)]
mod grammar {
    use super::*;

    static HEADER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"^Window ([0-9]+)(?:: "(?P<title>(?:[^"\\]|\\.)*)")?, App: ("(?:[^"\\]|\\.)*")(?:; .*)?\.?$"#)
            .unwrap()
    });
    static LISTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^app=[0-9]+ window=([0-9]+) ").unwrap());

    #[test]
    fn window_identity_matches_the_previous_grammar() {
        for number in ["0", "", "003", "1a", "๕", "-2", "1 ", "18446744073709551616"] {
            for title in ["", r#": """#, r#": "one, App: \"two\"""#, r#": "ก☀""#, r#": "broken\""#] {
                for app in [r#""Notes""#, r#""\u0021""#, "wrong", r#""x\"y""#, r#""a\\""#] {
                    for end in ["", ".", "; ", "; extra", " ", ";", ", App: \"x\""] {
                        let row = format!("Window {number}{title}, App: {app}{end}");
                        let old = HEADER.captures(&row);
                        let expected = old.as_ref().map(|h| {
                            (
                                h.get(1).unwrap().as_str(),
                                h.name("title").map(|v| v.as_str()),
                                h.get(3).unwrap().as_str(),
                            )
                        });
                        assert_eq!(header(&row).map(|h| (h.number, h.title, h.app)), expected, "{row}");
                    }
                }
            }
            for end in ["", " name", "0", "\tword"] {
                let row = format!("app=02 window={number}{end}");
                let old = LISTED.captures(&row).and_then(|v| v[1].parse().ok());
                assert_eq!(listed_window(&row), old);
            }
        }
    }
}
