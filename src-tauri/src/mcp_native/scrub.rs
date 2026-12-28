//! Only for text leaving the app. Task and challenge identifiers are protocol fields.
//! Mirrors the caller-side protections in redact.py and path_redaction.py.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::{LazyLock, OnceLock};

use icu_normalizer::ComposingNormalizerBorrowed as Normalizer;
use regex::{Captures, Regex};

#[cfg(test)]
mod cases;
mod known;
mod wire;
pub(crate) use known::remember;
pub(crate) use wire::{credentials, line};

const PROVIDER_VARIABLES: &[&str] = include!(concat!(env!("OUT_DIR"), "/mcp-variables.rs"));

// Query the process identity directly on Windows. USERPROFILE and HOME may
// be supplied by the host and must not override the user's path redaction.
// For a missing or unusual result, use the original known-folder resolver.
#[cfg(windows)]
fn profile_directory() -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Security::TOKEN_QUERY,
        System::Threading::{GetCurrentProcess, OpenProcessToken},
        UI::Shell::GetUserProfileDirectoryW,
    };

    let mut raw = std::ptr::null_mut();
    // SAFETY: the output is a fresh owned query-only handle on success.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } == 0 {
        return None;
    }
    // SAFETY: take the only ownership of the handle returned above.
    let token = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut buf = [0u16; 260];
    let mut len = buf.len() as u32;
    // SAFETY: token remains open, len is the size in UTF-16 code units and
    // the writable buffer outlives the call. Long paths use the fallback.
    if unsafe { GetUserProfileDirectoryW(token.as_raw_handle(), buf.as_mut_ptr(), &mut len) } == 0 {
        return None;
    }
    let end = buf.iter().position(|c| *c == 0)?;
    let path = std::path::PathBuf::from(std::ffi::OsString::from_wide(&buf[..end]));
    let bytes = path.to_str()?.as_bytes();
    (path.is_absolute() && bytes.first()?.is_ascii_alphabetic() && bytes.get(1..9)?.eq_ignore_ascii_case(b":\\Users\\"))
        .then_some(path)
}

fn home_directory() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    if super::transport::OVERRIDE.is_some() {
        // A custom profile already supplies the endpoint location. On the
        // default path, share the shell resolver needed by the endpoint.
        if let Some(path) = profile_directory() {
            return Some(path);
        }
    }
    dirs::home_dir()
}

const HIDDEN: &str = "[redacted]";

// The first group is the sensitive portion. A long shortcut or a setting name
// without digits isn't a credential. A proxy password may be any length.
// No \b here: it takes a mark for part of a word, so a Thai tone mark before the label hid it.
static BEARER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:^|[^\p{L}\p{N}_])bearer[ \t]+([a-z0-9._~+/=-]{16,})").unwrap());
static PREFIXED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[^\p{L}\p{N}_-])(sk-[A-Za-z0-9_-]{16,})").unwrap());
static ASSIGNED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(?:^|[^a-z0-9])(?:[a-z0-9]{1,32}[_-]){0,6}(?:api)?(?:key|token|secret)["']?[ \t]*[=:][ \t]*["']?([a-z0-9._~+/=-]{16,})"#).unwrap()
});
static PROXY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(://[^/\s:@]+:)[^/\s@]+@").unwrap());

static USER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(?:\\\\[^\\/\s]+(?:[\\/][^\\/\n;()"]+)*?[\\/]Users|\b[a-z]:[\\/]Users|[\\/]Users|/home)[\\/]"#)
        .unwrap()
});
static TILDE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"~\p{L}[\w.-]*([\\/])").unwrap());
static WINDOWS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:\b[A-Za-z]:|\\{2}[^\\/\s;,()'"]+)[\\/](?:[^\\/;,()'"\n]+[\\/])*([^\\/\s;,()'"]*)"#).unwrap()
});
static POSIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(^|[^\w.:/~\\])/(?:[^/;,()'"\n]+/)+([^/\s;,()'"]*)"#).unwrap());

pub(crate) struct Scrubber {
    secrets: Vec<String>,
    home: Option<Regex>,
    name: String,
    usual_home: bool,
    names: OnceLock<Names>,
}

fn redact_matches(clean: &mut Cow<'_, str>, shape: &Regex) {
    // Longer than any label with the character before it.
    const LABEL: usize = 32;
    let mut out = String::new();
    let (mut kept, mut from) = (0, 0);
    while let Some(value) = shape.captures_at(clean, from).and_then(|m| m.get(1)) {
        if value.as_str().bytes().any(|b| b.is_ascii_digit()) {
            out.push_str(&clean[kept..value.start()]);
            out.push_str(HIDDEN);
            (kept, from) = (value.end(), value.end());
        } else {
            // Not a key, but its last word can be the label of one: "key=the-user-token: ...".
            // Only the end is read again, so a long text still takes time in proportion, and
            // never the first character, so that the same words cannot match again.
            from = value.end().saturating_sub(LABEL).max(value.start() + 1);
            while !clean.is_char_boundary(from) {
                from += 1;
            }
        }
    }
    if kept > 0 {
        out.push_str(&clean[kept..]);
        *clean = Cow::Owned(out);
    }
}

fn redact_credentials(clean: &mut Cow<'_, str>) {
    if clean.len() < 16 || !clean.bytes().any(|b| b.is_ascii_digit()) {
        return;
    }
    // Ordinary numbered trees should not compile the credential regexes.
    // Let regex handle Unicode folding (e.g. K in a key label) in full.
    let ascii = clean.is_ascii();
    let contains = |text: &str, label: &[u8]| {
        text.as_bytes()
            .windows(label.len())
            .any(|w| w.eq_ignore_ascii_case(label))
    };
    if clean.contains([' ', '\t']) && (!ascii || contains(clean, b"bearer")) {
        redact_matches(clean, &BEARER);
    }
    if clean.contains("sk-") {
        redact_matches(clean, &PREFIXED);
    }
    if clean.contains(['=', ':'])
        && (!ascii || contains(clean, b"key") || contains(clean, b"token") || contains(clean, b"secret"))
    {
        redact_matches(clean, &ASSIGNED);
    }
}

// `Redactor.from_env`. The keychain is not read for this: a key joins `known` when it is used.
fn configured() -> Vec<String> {
    PROVIDER_VARIABLES
        .iter()
        .copied()
        .chain(["DASHSCOPE_API_KEY"])
        .filter_map(|var| std::env::var(var).ok())
        .flat_map(|value| known::spellings(&value))
        .collect()
}

impl Scrubber {
    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        Self::from_parts("", vec![])
    }

    pub(crate) fn new() -> Self {
        Self::from_parts(&home_directory().unwrap_or_default().to_string_lossy(), configured())
    }

    fn from_parts(home: &str, mut secrets: Vec<String>) -> Self {
        secrets.sort_unstable_by_key(|s| std::cmp::Reverse(s.len()));
        let home = Normalizer::new_nfc().normalize(home.trim().trim_end_matches(['/', '\\']));
        // Avoid compiling the general UNC/Unix expression for a normal Windows
        // home. Every other path still goes through the full matcher.
        let prefix = if home.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && home.get(1..9).is_some_and(|s| s.eq_ignore_ascii_case(":\\Users\\"))
        {
            Some(9)
        } else {
            USER.find(&home).filter(|m| m.start() == 0).map(|m| m.end())
        };
        let name = match prefix {
            Some(end) => home[end..].split(['/', '\\']).next().unwrap_or_default(),
            None => home.rsplit(['/', '\\']).next().unwrap_or_default(),
        };
        let name = if name.ends_with(':') { "" } else { name }.to_owned();
        // Never take a home out of the middle of a UNC path and leave its host behind.
        let home = if name.is_empty() || prefix.is_some() {
            None
        } else {
            let pattern = home
                .split(['/', '\\'])
                .map(regex::escape)
                .collect::<Vec<_>>()
                .join(r"[\\/]");
            Regex::new(&format!("(?i){pattern}")).ok()
        };
        Self {
            secrets,
            home,
            name,
            usual_home: prefix.is_some(),
            names: OnceLock::new(),
        }
    }

    fn hide_name(&self, text: &str) -> String {
        self.names.get_or_init(|| Names::new([self.name.as_str()])).hide(text)
    }

    fn sensitive(&self, clean: &mut Cow<'_, str>) {
        known::hide(&self.secrets, clean);
        redact_credentials(clean);
        if clean.contains("://") {
            *clean = Cow::Owned(PROXY.replace_all(clean, "$1[redacted]@").into_owned());
        }
    }

    pub(crate) fn text(&self, text: &str) -> String {
        let mut clean = Cow::Borrowed(text);
        self.sensitive(&mut clean);
        // Preserve exact matches before NFC and recheck only when composition
        // creates new text. Normalizing first would lose non-NFC matches.
        let mut normalized = Normalizer::new_nfc().normalize(&clean);
        if matches!(normalized, Cow::Owned(_)) {
            self.sensitive(&mut normalized);
        }
        if !normalized.contains(['/', '\\']) {
            return if self.usual_home {
                self.hide_name(&normalized)
            } else {
                normalized.into_owned()
            };
        }
        self.paths(&normalized)
    }

    fn paths(&self, text: &str) -> String {
        let mut mine = self.usual_home;
        let mut value = Cow::Borrowed(text);
        if let Some(home) = &self.home {
            value = home.replace_all(text, |m: &Captures<'_>| {
                let hit = m.get(0).unwrap();
                let before = &text[..hit.start()];
                let after = &text[hit.end()..];
                let flag = before.as_bytes().iter().rev().nth(1) == Some(&b'-');
                let word = |ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '.' | '-');
                if (!before.ends_with(word) || before.ends_with("/private") || flag)
                    && !after.starts_with(|ch: char| ch.is_alphanumeric() || ch == '_')
                {
                    mine = true;
                    "~".to_owned()
                } else {
                    hit.as_str().to_owned()
                }
            });
        }
        let mut names = HashSet::new();
        let mut name_bytes = 0;
        let mut out = String::new();
        let mut start = 0;
        while let Some(prefix) = USER.find_at(&value, start) {
            out.push_str(&value[start..prefix.start()]);
            let tail = &value[prefix.end()..];
            let part = tail.split(['/', '\\', '\n']).next().unwrap_or_default();
            // A terminal home can include spaces, commas and apostrophes.
            let name = if tail[part.len()..].starts_with(['/', '\\']) {
                if part == self.name {
                    mine = true;
                } else if !part.is_empty() && names.insert(part) {
                    // Do not compile an unbounded name list from untrusted text.
                    name_bytes += part.len();
                    if name_bytes > 8192 {
                        return HIDDEN.to_owned();
                    }
                }
                part
            } else {
                part.split([';', '(', ')', '"'])
                    .next()
                    .unwrap_or_default()
                    .trim_end_matches(|ch: char| ch.is_whitespace() || "]',.:!?".contains(ch))
            };
            out.push('~');
            start = prefix.end() + name.len();
        }
        out.push_str(&value[start..]);
        let out = TILDE.replace_all(&out, "~$1");
        let out = WINDOWS.replace_all(&out, "…\\$1");
        let out = POSIX.replace_all(&out, "$1…/$2");
        let out = if mine { self.hide_name(&out) } else { out.into_owned() };
        if names.is_empty() {
            out
        } else {
            Names::new(names).hide(&out)
        }
    }
}

// The same person's name may be repeated in a file title or a localized sentence.
// Compile the home name once per server. Never put a name into a diagnostic.
enum Names {
    Empty,
    Pattern(Regex),
    TooLarge,
}

impl Names {
    fn new<'a>(names: impl IntoIterator<Item = &'a str>) -> Self {
        let mut words = Vec::new();
        for name in names {
            let runs: Vec<_> = name
                .split(|ch: char| !ch.is_alphabetic())
                .filter(|s| !s.is_empty())
                .collect();
            words.push(name.trim().to_owned());
            words.extend(
                runs.iter()
                    .filter(|word| word.chars().count() > 1)
                    .map(|word| word.to_string()),
            );
            if runs.len() > 1 {
                words.push(runs.concat());
            }
        }
        let folded: Vec<_> = words
            .iter()
            .map(|s| Normalizer::new_nfkc().normalize(s).into_owned())
            .collect();
        words.extend(folded);
        let wide: Vec<String> = words
            .iter()
            .filter(|s| s.is_ascii())
            .map(|s| {
                s.chars()
                    .map(|c| {
                        if c.is_ascii_graphic() {
                            char::from_u32(c as u32 + 0xfee0).unwrap()
                        } else {
                            c
                        }
                    })
                    .collect()
            })
            .collect();
        words.extend(wide);
        words.retain(|word| !word.is_empty());
        words.sort_unstable();
        words.dedup();
        // A shorter differently cased prefix must not hide a longer match from the boundary check.
        words.sort_unstable_by_key(|word| std::cmp::Reverse(word.len()));
        if words.is_empty() {
            return Self::Empty;
        }
        let choices = words.iter().map(|s| regex::escape(s)).collect::<Vec<_>>().join("|");
        let choices = choices.replace(['i', 'I', 'ı', 'İ'], "[iıİ]");
        Regex::new(&format!("(?i){choices}")).map_or(Self::TooLarge, Self::Pattern)
    }

    fn hide(&self, text: &str) -> String {
        let pattern = match self {
            Self::Pattern(pattern) => pattern,
            Self::Empty => return text.to_owned(),
            Self::TooLarge => return HIDDEN.to_owned(),
        };
        let letter = |ch: char| ch.is_alphanumeric() && !unspaced(ch);
        pattern
            .replace_all(text, |m: &Captures<'_>| {
                let hit = m.get(0).unwrap();
                let before = &text[..hit.start()];
                let after = &text[hit.end()..];
                if hit.as_str().contains(|c| !letter(c)) || (!before.ends_with(letter) && !after.starts_with(letter)) {
                    "~".to_owned()
                } else {
                    hit.as_str().to_owned()
                }
            })
            .into_owned()
    }
}

fn unspaced(ch: char) -> bool {
    matches!(ch as u32, 0xe00..=0xe7f | 0x1100..=0x11ff | 0x3040..=0x30ff | 0x3130..=0x318f |
        0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff | 0xff66..=0xff9f | 0x20000..=0x3ffff)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_configured_provider_variable_is_filtered() {
        let expected: Vec<_> = crate::providers::PROVIDERS
            .iter()
            .filter_map(|provider| provider.key_variable.as_deref())
            .collect();
        assert_eq!(PROVIDER_VARIABLES, expected.as_slice());
    }

    #[cfg(windows)]
    #[test]
    fn profile_matches_the_existing_resolver_without_exposing_its_value() {
        if let Some(path) = profile_directory() {
            assert!(Some(path) == dirs::home_dir());
        }
        assert!(home_directory() == dirs::home_dir());
    }

    #[test]
    fn credential_prefilters_match_running_all_patterns() {
        let check = |text: &str| {
            let mut reference = Cow::Borrowed(text);
            for pattern in [&*BEARER, &*PREFIXED, &*ASSIGNED] {
                redact_matches(&mut reference, pattern);
            }
            let mut actual = Cow::Borrowed(text);
            redact_credentials(&mut actual);
            assert_eq!(actual, reference);
        };
        for text in [
            "",
            "Window 0, App: \"Notes\"\nTree: full\n1 button One\n2 text Ready",
            "Press key: Command+Shift+Option+Escape 2",
            "เปิดรายการที่ 123 แล้วเลือกเมนู",
        ] {
            check(text);
        }
        let count = 10_u64.pow(15);
        for prefix in [
            "Bearer ",
            "bEaReR\t",
            "notBearer ",
            "sk-",
            "a_sk-",
            "SK-",
            "apiKEY=",
            "tOkEn : ",
            "SECRET\t=\t'",
            "\"service_api_key\": \"",
            "Key=",
            "toKen:",
            "ſecret=",
            "ข้อความ BEARER ",
        ] {
            for suffix in [
                count.to_string(),
                (count - 1).to_string(),
                "x".repeat(20),
                format!("a+_/{count}"),
            ] {
                check(&format!("{prefix}{suffix}"));
                check(&format!("1 {prefix}{suffix} ; {prefix}{suffix}"));
            }
        }
        check(&format!("Bearer sk-{count}, sk-{count}, key={count}, token={count}"));
        check(&format!("{}secret={count}", "ordinary text 7 ".repeat(1024)));
    }

    #[test]
    fn a_long_text_with_labels_and_no_key_ends_and_stays() {
        for unit in [
            "a-",
            "key=",
            "Bearer ",
            "bearer-",
            "sk-",
            "sk-long-word-",
            "://u:",
            "to\u{212a}en=",
        ] {
            let text = unit.repeat(200_000 / unit.len());
            let mut clean = Cow::Borrowed(text.as_str());
            for pattern in [&*BEARER, &*PREFIXED, &*ASSIGNED] {
                redact_matches(&mut clean, pattern);
            }
            assert!(clean == text, "{unit}");
        }
    }

    #[test]
    fn ordinary_windows_homes_keep_the_same_redaction_as_other_formats() {
        for home in [
            r"C:\Users\ExampleName",
            r"d:\usERS\ExampleName",
            "C:/Users/ExampleName",
            "/home/ExampleName",
        ] {
            let scrub = Scrubber::from_parts(home, vec![]);
            assert!(scrub.usual_home);
            assert_eq!(scrub.name, "ExampleName");
            assert!(scrub.names.get().is_none());
            assert_eq!(scrub.text("ExampleName saved"), "~ saved");
            assert!(scrub.names.get().is_some());
            assert_eq!(scrub.text(&format!(r"{home}\report.txt")), r"~\report.txt");
        }
    }

    #[test]
    fn rechecks_text_after_unicode_composition() {
        let plain = "K".repeat(8);
        let equivalent = "\u{212a}".repeat(8);
        let scrub = Scrubber::from_parts("", vec![plain.clone()]);
        assert!(scrub.text(&equivalent) == HIDDEN);
        assert!(scrub.text(&plain) == HIDDEN);
        let original = Scrubber::from_parts("", vec![equivalent.clone()]);
        assert!(original.text(&equivalent) == HIDDEN);
        assert_eq!(scrub.text("e\u{301}"), "é");
    }

    #[test]
    fn only_sensitive_text_is_removed() {
        let scrub = Scrubber::from_parts("", vec!["first phrase".into(), "first phrase extra".into()]);
        assert_eq!(
            scrub.text("first phrase extra or first phrase"),
            "[redacted] or [redacted]"
        );
        assert_eq!(scrub.text("http://local:example@host"), "http://local:[redacted]@host");
        let count = 10_u64.pow(15);
        assert_eq!(
            scrub.text(&format!("Bearer {count}, token={count}")),
            "Bearer [redacted], token=[redacted]"
        );
        for text in [
            "Press key: Command+Shift+Option+Escape",
            "ส่งรายงานให้ทีม",
            "See https://example.test/docs/guide",
        ] {
            assert_eq!(scrub.text(text), text);
        }
    }

    #[test]
    fn repeated_names_and_user_folders_do_not_escape() {
        let scrub = Scrubber::from_parts(r"C:\Users\Ann Smith", vec![]);
        assert_eq!(scrub.text("ของＡＮＮครับ AnnSmith annual"), "ของ~ครับ ~ annual");
        assert_eq!(
            scrub.text(r"Open C:\Users\Ann Smith\OneDrive - Ann\file"),
            r"Open ~\OneDrive - ~\file"
        );
        assert_eq!(scrub.text("file:///home/สมชาย/x ของสมชายครับ"), "file://~/x ของ~ครับ");
        assert_eq!(scrub.text("/Users/Jose\u{301}/x José"), "~/x ~");
        assert_eq!(scrub.text(r"\\host\share\Users\Other User\x for Other"), r"~\x for ~");
        assert_eq!(scrub.text("See /home/Example User."), "See ~.");
        assert_eq!(scrub.text("Ann Smith2"), "~2");
        assert_eq!(
            Scrubber::fixture().text("/home/ann/x; /home/Anna/y by ANNA"),
            "~/x; ~/y by ~"
        );
        assert_eq!(scrub.text(&format!("/home/{}/x", "x".repeat(8193))), HIDDEN);
    }

    #[test]
    fn absolute_paths_hide_parent_directories_and_nonstandard_homes() {
        let scrub = Scrubber::from_parts("/var/lib/staff", vec![]);
        assert_eq!(scrub.text(r"for staff at \var\lib\staff\x"), r"for ~ at ~\x");
        assert_eq!(scrub.text(r"one C:\Program Files\app\file"), r"one …\file");
        assert_eq!(scrub.text(r"two \\server\share\folder\file"), r"two …\file");
        assert_eq!(scrub.text("in /usr/bin/tool; ~example/x"), "in …/tool; ~/x");
        assert_eq!(scrub.text("in /home/staff/x for staff"), "in ~/x for ~");
        assert_eq!(scrub.text("staff at /var/lib/staff."), "~ at ~.");
        assert_eq!(scrub.text("some staff here"), "some staff here");
    }
}
