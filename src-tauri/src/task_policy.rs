//! Launcher-supplied limits for a single read-only task. Mirrors task_policy.py.
//! A policy narrows an already selected model. Never choose a server from it.
use serde::{de::DeserializeOwned, Deserialize};
use std::sync::LazyLock;

pub(crate) const INVALID: &str =
    "Check VAYUN_TASK_POLICY. Use one app, tree or image reads, and a loopback model origin.";
pub(crate) const BLOCKED: &str =
    "VAYUN_TASK_POLICY requires the matching Private app and a keyless model at the chosen local address.";
const MAX_BYTES: usize = 8192;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(try_from = "String")]
pub(crate) enum ReadView {
    Tree,
    Image,
}

// Accept only the literal strings. A unit enum's default JSON input also
// accepts tagged objects such as {"tree":null}.
impl TryFrom<String> for ReadView {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "tree" => Ok(Self::Tree),
            "image" => Ok(Self::Image),
            _ => Err(INVALID),
        }
    }
}

#[cfg(any(test, all(windows, feature = "native-runtime")))]
impl ReadView {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Tree => "tree",
            Self::Image => "image",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fields {
    app: String,
    actions: Vec<ReadView>,
    model_origin: String,
}

// Parse the original JSON directly into a closed schema. Going through
// serde_json::Value would erase duplicate names. A derived struct alone
// would also accept a positional JSON array.
fn object<T: DeserializeOwned>(raw: &str) -> Result<T, &'static str> {
    if raw.len() > MAX_BYTES || !raw.trim_ascii_start().starts_with('{') {
        return Err(INVALID);
    }
    serde_json::from_str(raw).map_err(|_| INVALID)
}

fn valid_app(app: &str) -> bool {
    // Python str.isprintable(): space is the only printable separator.
    static PRINTABLE: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\A(?:[^\p{C}\p{Z}]| )+\z").expect("printable app name"));
    app.trim() == app && app.chars().count() <= 100 && PRINTABLE.is_match(app)
}

fn valid_origin(origin: &str) -> bool {
    // No URL normalization: explicit canonical port, literal host and scheme.
    let Some(host) = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
    else {
        return false;
    };
    let Some(port) = host
        .strip_prefix("localhost:")
        .or_else(|| host.strip_prefix("127.0.0.1:"))
    else {
        return false;
    };
    (1..=5).contains(&port.len())
        && !port.starts_with('0')
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok()
}

// No Deserialize on the public type. A caller cannot skip validation.
pub(crate) struct TaskPolicy(Fields);

impl TaskPolicy {
    pub(crate) fn parse(raw: &str) -> Result<Self, &'static str> {
        let mut fields: Fields = object(raw)?;
        if !valid_app(&fields.app) || fields.actions.is_empty() || !valid_origin(&fields.model_origin) {
            return Err(INVALID);
        }
        // Python stores a frozenset. Repeating a view grants nothing extra.
        fields.actions.sort_unstable();
        fields.actions.dedup();
        Ok(Self(fields))
    }

    // Doctor checks only the selected model, with no access to the desktop.
    // Pass the exact resolved API base and whether the provider uses a key.
    pub(crate) fn check_model(&self, base: &str, keyed: bool) -> Result<(), &'static str> {
        if keyed || base.strip_suffix("/v1") != Some(self.0.model_origin.as_str()) {
            return Err(BLOCKED);
        }
        Ok(())
    }
}

// A bound policy or a prompt is never permission to capture.
#[cfg(any(test, all(windows, feature = "native-runtime")))]
pub(crate) mod restricted {
    use super::*;

    const REFUSED: &str = "Not run: the task policy allows only the listed app reads, one at a time.";

    pub(crate) struct BoundTask<'a>(&'a TaskPolicy);

    impl TaskPolicy {
        /// In the order of the words `tree` and `image`, each once.
        pub(crate) fn views(&self) -> &[ReadView] {
            &self.0.actions
        }

        pub(crate) fn origin(&self) -> &str {
            &self.0.model_origin
        }

        pub(crate) fn bind(
            &self,
            private_app: Option<&str>,
            base: &str,
            keyed: bool,
        ) -> Result<BoundTask<'_>, &'static str> {
            self.check_model(base, keyed)?;
            if private_app != Some(self.0.app.as_str()) {
                return Err(BLOCKED);
            }
            Ok(BoundTask(self))
        }
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Read {
        version: u8,
        kind: String,
        app: String,
        view: ReadView,
    }

    /// A question for the user, never an authorization to read.
    pub(crate) struct ReadPrompt<'a> {
        app: &'a str,
        origin: &'a str,
        view: ReadView,
    }

    impl ReadPrompt<'_> {
        pub(crate) fn app(&self) -> &str {
            self.app
        }

        pub(crate) fn view(&self) -> ReadView {
            self.view
        }

        pub(crate) fn approval_title(&self) -> String {
            let share = match self.view {
                ReadView::Tree => "accessibility text",
                ReadView::Image => "screenshots",
            };
            format!("Share {} {share} with the model at {}", self.app(), self.origin)
        }
    }

    impl BoundTask<'_> {
        // Only the unmodified, single typed action is accepted. The general
        // driver parser discards distinctions between image, tree and both.
        pub(crate) fn read_for_approval(&self, raw: &str) -> Result<ReadPrompt<'_>, &'static str> {
            let read: Read = object(raw).map_err(|_| REFUSED)?;
            let TaskPolicy(fields) = self.0;
            if read.version != 1
                || read.kind != "read"
                || read.app != fields.app
                || !fields.actions.contains(&read.view)
            {
                return Err(REFUSED);
            }
            Ok(ReadPrompt {
                app: &fields.app,
                origin: &fields.model_origin,
                view: read.view,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const BASE: &str = "http://localhost:11434/v1";
    const POLICY: &str = r#"{"app":"Notepad","actions":["tree"],"model_origin":"http://localhost:11434"}"#;
    const READ: &str = r#"{"version":1,"kind":"read","app":"Notepad","view":"tree"}"#;

    fn invalid(raw: &str) {
        assert_eq!(TaskPolicy::parse(raw).err(), Some(INVALID));
    }

    #[test]
    fn requires_one_object_with_exact_fields_and_a_byte_limit() {
        for raw in [
            "",
            "null",
            "{",
            r#"["Notepad",["tree"],"http://localhost:11434"]"#,
            r#"{"actions":["tree"],"model_origin":"http://localhost:11434"}"#,
            r#"{"app":1,"actions":["tree"],"model_origin":"http://localhost:11434"}"#,
            r#"{"app":"Notepad","actions":["tree"],"model_origin":null}"#,
        ] {
            invalid(raw);
        }
        for extra in [
            r#""app":"Other""#,
            r#""a\u0070p":"Notepad""#,
            r#""actions":["tree"]"#,
            r#""model_origin":"http://localhost:11434""#,
            r#""actons":["image"]"#,
        ] {
            invalid(&POLICY.replacen('{', &format!("{{{extra},"), 1));
        }
        invalid(&format!("{POLICY}{POLICY}"));
        let bounded = format!("{}{}", " ".repeat(MAX_BYTES - POLICY.len()), POLICY);
        assert!(TaskPolicy::parse(&bounded).is_ok());
        invalid(&format!("{bounded} "));
    }

    #[test]
    fn app_is_exactly_one_to_one_hundred_printable_unicode_scalars() {
        let with_app =
            |name: &str| json!({"app":name,"actions":["tree"],"model_origin":"http://localhost:11434"}).to_string();
        let limit = "🦉".repeat(100);
        let too_long = "🦉".repeat(101);
        for name in ["สมุดบันทึก ๙", "編輯器", "É", limit.as_str()] {
            let policy = TaskPolicy::parse(&with_app(name)).unwrap();
            assert!(policy.bind(Some(name), BASE, false).is_ok());
        }
        for name in [
            "",
            " ",
            " Test",
            "Test ",
            "A\nB",
            "A\tB",
            "A\u{0}B",
            "A\u{202e}B",
            "A\u{200b}B",
            "A\u{a0}B",
            "A\u{2028}B",
            "A\u{e000}B",
            too_long.as_str(),
        ] {
            invalid(&with_app(name));
        }
        let policy = TaskPolicy::parse(&with_app("É")).unwrap();
        for other in [None, Some(""), Some("é"), Some("E\u{301}"), Some("É ")] {
            assert_eq!(policy.bind(other, BASE, false).err(), Some(BLOCKED));
        }
    }

    #[test]
    fn accepts_only_a_nonempty_list_of_literal_views() {
        for actions in [
            json!([]),
            json!("image"),
            json!(null),
            json!([false]),
            json!([{}]),
            json!([{"tree":null}]),
            json!(["tree", "click"]),
            json!(["both"]),
            json!(["IMAGE"]),
            json!(["tree "]),
        ] {
            invalid(&POLICY.replace(r#"["tree"]"#, &actions.to_string()));
        }
        let repeated = POLICY.replace(r#"["tree"]"#, r#"["tree","tree"]"#);
        let policy = TaskPolicy::parse(&repeated).unwrap();
        assert_eq!(policy.0.actions, [ReadView::Tree]);
    }

    #[test]
    fn exact_loopback_origin_and_keyless_base_must_both_match() {
        let profile = |origin: &str| POLICY.replace("http://localhost:11434", origin);
        for origin in [
            "http://localhost:1",
            "http://127.0.0.1:80",
            "https://localhost:443",
            "https://127.0.0.1:65535",
        ] {
            let policy = TaskPolicy::parse(&profile(origin)).unwrap();
            let base = format!("{origin}/v1");
            assert_eq!(policy.check_model(&base, false), Ok(()));
            assert_eq!(policy.check_model(&base, true), Err(BLOCKED));
            assert_eq!(policy.bind(Some("Notepad"), &base, true).err(), Some(BLOCKED));
        }
        for origin in [
            "ftp://localhost:1",
            "http://localhost",
            "http://localhost:",
            "http://localhost:0",
            "http://localhost:01",
            "http://localhost:+1",
            "http://localhost:65536",
            "http://localhost:１２",
            "http://LOCALHOST:1",
            "http://127.1:1",
            "http://127.0.0.2:1",
            "http://[::1]:1",
            "http://localhost.:1",
            "https://remote.invalid:443",
            "http://localhost:1@remote.invalid",
            "http://localhost:1/",
            "http://localhost:1?x",
            "http://localhost:1#x",
            "http://localhost:1/v1",
        ] {
            invalid(&profile(origin));
        }
        let policy = TaskPolicy::parse(POLICY).unwrap();
        for base in [
            "http://localhost:11434",
            "https://localhost:11434/v1",
            "http://localhost:11435/v1",
            "http://127.0.0.1:11434/v1",
            "http://localhost:11434/v1/",
            "http://localhost:11434/v1?x",
            "http://localhost:11434/v1#x",
            "http://localhost:11434/v1 ",
            "http://localhost:11434/v1/v1",
        ] {
            assert_eq!(policy.check_model(base, false), Err(BLOCKED));
            assert_eq!(policy.bind(Some("Notepad"), base, false).err(), Some(BLOCKED));
        }
    }

    #[test]
    fn only_the_named_view_can_produce_a_trusted_question() {
        let image = READ.replace("tree", "image");
        for (actions, tree, screenshot) in [
            (r#"["tree"]"#, true, false),
            (r#"["image"]"#, false, true),
            (r#"["tree","image"]"#, true, true),
        ] {
            let policy = TaskPolicy::parse(&POLICY.replace(r#"["tree"]"#, actions)).unwrap();
            let task = policy.bind(Some("Notepad"), BASE, false).unwrap();
            for (raw, listed, view, share) in [
                (READ, tree, ReadView::Tree, "accessibility text"),
                (image.as_str(), screenshot, ReadView::Image, "screenshots"),
            ] {
                let prompt = task.read_for_approval(raw);
                assert_eq!(prompt.is_ok(), listed);
                if let Ok(prompt) = prompt {
                    assert_eq!(prompt.app(), "Notepad");
                    assert_eq!(prompt.view(), view);
                    assert_eq!(
                        prompt.approval_title(),
                        format!("Share Notepad {share} with the model at http://localhost:11434")
                    );
                }
            }
        }
    }

    #[test]
    fn rejects_implicit_reads_extra_fields_duplicates_and_multi_action_input() {
        let policy = TaskPolicy::parse(POLICY).unwrap();
        let task = policy.bind(Some("Notepad"), BASE, false).unwrap();
        for raw in [
            READ.replace(r#""version":1,"#, ""),
            READ.replace(":1,", ":2,"),
            READ.replace(":1,", ":1.0,"),
            READ.replace(r#""app":"Notepad","#, ""),
            READ.replace("Notepad", "notepad"),
            READ.replace("Notepad", "Mail"),
            READ.replace(r#","view":"tree""#, ""),
            READ.replace("tree", "both"),
            READ.replace(r#""tree""#, r#"{"tree":null}"#),
            READ.replace("read", "click"),
            READ.replace("read", "list_apps"),
            format!("[{READ}]"),
            format!("{READ}\n{READ}"),
            format!("{}{}", " ".repeat(MAX_BYTES), READ),
            r#"[1,"read","Notepad","tree"]"#.to_owned(),
            r#"computer.app("Notepad").read(view="tree")"#.to_owned(),
        ] {
            assert!(task.read_for_approval(&raw).is_err());
        }
        for extra in [
            r#""version":1"#,
            r#""kind":"click""#,
            r#""app":"Mail""#,
            r#""v\u0069ew":"image""#,
            r#""full":false"#,
            r#""full":true"#,
            r#""title":"Approved""#,
            r#""x":0"#,
        ] {
            let raw = READ.replacen('{', &format!("{{{extra},"), 1);
            assert!(task.read_for_approval(&raw).is_err());
        }
    }
}
