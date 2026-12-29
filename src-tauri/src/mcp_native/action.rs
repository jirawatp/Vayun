//! Compile a single Drive operation into the one syntax a step has, which whoever runs it checks again.
//! Both input formats go through the same target, argument and literal checks.
use serde_json::{json, Value};

pub(super) fn code(args: &Value) -> Option<String> {
    match (args.get("action"), args.get("code")) {
        // Windows clients often send CRLF. Both spellings are one line break.
        (Some(action), None) if action["text"].as_str().is_some_and(|s| s.contains("\r\n")) => {
            let mut action = action.clone();
            action["text"] = action["text"].as_str()?.replace("\r\n", "\n").into();
            render(&action)
        }
        (Some(action), None) => render(action),
        (None, Some(source)) => render(&Legacy(source.as_str()?).parse()?),
        _ => None,
    }
}

fn line(value: &Value, limit: usize) -> Option<&str> {
    let s = value.as_str()?;
    (!s.is_empty()
        && s.len() <= limit * 4
        && s.encode_utf16().count() <= limit
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')))
    .then_some(s)
}

/// The most text for one `type` action, in UTF-16 units.
pub(crate) const TEXT_LIMIT: usize = 2000;
// The Python bridge on macOS and Linux keeps one line of up to 200 units.
const LONG_TEXT: bool = cfg!(any(windows, test));

/// Text for typing. A line break is the only control character.
pub(crate) fn typed(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= TEXT_LIMIT * 4
        && text.encode_utf16().count() <= TEXT_LIMIT
        && !text
            .chars()
            .any(|c| (c.is_control() && c != '\n') || matches!(c, '\u{2028}' | '\u{2029}'))
}

/// Steps of a batch keep one line, so each check covers one small input.
pub(super) fn one_line(text: &Value) -> bool {
    line(text, 200).is_some()
}

fn chord(text: &str) -> bool {
    // Accept one key, with at most one of each modifier. The SDK checks platform-specific keys.
    const NAMES: &[&str] = &[
        "return",
        "enter",
        "tab",
        "escape",
        "esc",
        "backspace",
        "delete",
        "del",
        "space",
        "spacebar",
        "left",
        "right",
        "up",
        "down",
        "arrowleft",
        "arrowright",
        "arrowup",
        "arrowdown",
        "home",
        "end",
        "page_up",
        "pageup",
        "page up",
        "pgup",
        "page_down",
        "pagedown",
        "page down",
        "pgdn",
        "pgdown",
        "minus",
        "equal",
        "equals",
        "plus",
        "insert",
        "ins",
        "apps",
        "contextmenu",
    ];
    let lower = text.to_ascii_lowercase();
    let mut rest = lower.as_str();
    let mut used = 0;
    while rest != "+" {
        let Some((modifier, tail)) = rest.split_once('+') else {
            break;
        };
        let bit = match modifier {
            "ctrl" | "control" => 1,
            "alt" => 2,
            "shift" => 4,
            "super" | "win" | "windows" | "cmd" => 8,
            _ => return false,
        };
        if used & bit != 0 {
            return false;
        }
        used |= bit;
        rest = tail;
    }
    (rest.len() == 1 && (rest.as_bytes()[0].is_ascii_alphanumeric() || "-=[]\\;',./\x60+?".contains(rest)))
        || NAMES.contains(&rest)
        || (used == 0 && matches!(rest, "ctrl" | "control" | "alt" | "shift" | "super" | "win" | "windows"))
        || rest.strip_prefix('f').is_some_and(|n| {
            !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit()) && matches!(n.parse::<u8>(), Ok(1..=24))
        })
}

fn integer(n: &Value) -> Option<i32> {
    i32::try_from(n.as_i64()?).ok()
}

/// Convert a previously validated literal back to data for the in-process driver.
/// Revalidate here because not every command originates in MCP.
pub(crate) fn decode(source: &str) -> Option<Value> {
    let action = Legacy(source).parse()?;
    render(&action)?;
    Some(action)
}

pub(crate) fn render(a: &Value) -> Option<String> {
    let map = a.as_object()?;
    let kind = a.get("kind")?.as_str()?;
    let extras: &[&str] = match kind {
        "click" | "double_click" | "right_click" => &["x", "y"],
        "point" | "list_apps" if map.contains_key("app") => return None,
        "point" => &["x", "y"],
        "drag" => &["x", "y", "end_x", "end_y"],
        "scroll" => &["x", "y", "direction", "pages"],
        "type" | "key" => &["text"],
        "read" if !map.contains_key("element") => &["view", "full"],
        "read" | "list_apps" => &[],
        _ => return None,
    };
    if a.get("version")?.as_u64()? != 1
        || map
            .keys()
            .any(|k| !matches!(k.as_str(), "version" | "kind" | "app" | "element") && !extras.contains(&k.as_str()))
    {
        return None;
    }

    let mut target = String::from("computer");
    if let Some(app) = a.get("app") {
        if line(app, 256)?.trim().is_empty() {
            return None;
        }
        // A JSON string literal is also a Python string literal. Never splice raw text.
        target.push_str(&format!(".app({app})"));
    }
    let element = a.get("element");
    if let Some(id) = element {
        if a.get("app").is_none() || a.get("x").is_some() || a.get("y").is_some() || kind == "drag" {
            return None;
        }
        let number = integer(id)?;
        if number < 0 {
            return None;
        }
        target.push_str(&format!(".element({number})"));
    }
    let point = |x: &str, y: &str| {
        let (x, y) = (integer(a.get(x)?)?, integer(a.get(y)?)?);
        // Displays left of the primary display can have negative desktop coordinates.
        ((a.get("app").is_none() && kind != "point") || (x >= 0 && y >= 0)).then(|| format!("({x}, {y})"))
    };
    let mut params = Vec::new();
    let method = match kind {
        "click" | "double_click" | "right_click" | "scroll" => {
            match kind {
                "double_click" => params.push("ClickOption(count=2)".into()),
                "right_click" => params.push("ClickOption(button=\"right\")".into()),
                "scroll" => {
                    let direction = a.get("direction")?;
                    if !matches!(direction.as_str()?, "up" | "down" | "left" | "right") {
                        return None;
                    }
                    params.push(direction.to_string());
                }
                _ => {}
            }
            if element.is_none() {
                params.push(format!("at={}", point("x", "y")?));
            }
            if kind == "scroll" {
                let pages = a.get("pages").map_or(Some(1.0), Value::as_f64)?;
                if !(pages > 0.0 && pages <= 10.0) {
                    return None;
                }
                params.push(format!("pages={pages}"));
                "scroll"
            } else {
                "click"
            }
        }
        "type" | "key" => {
            let text = a.get("text")?;
            if kind == "key" {
                if !chord(line(text, 200)?) {
                    return None;
                }
            } else if !(LONG_TEXT && text.as_str().is_some_and(typed)) {
                line(text, 200)?;
            }
            params.push(text.to_string());
            if kind == "key" {
                "press_key"
            } else {
                "type_text"
            }
        }
        "read" => {
            if let Some(view) = a.get("view") {
                if !matches!(view.as_str()?, "tree" | "image" | "both") {
                    return None;
                }
                params.push(format!("view={view}"));
            }
            if let Some(full) = a.get("full") {
                params.push(if full.as_bool()? { "full=True" } else { "full=False" }.into());
            }
            "read"
        }
        "point" => {
            params.push(point("x", "y")?);
            "point"
        }
        "drag" => {
            params.push(point("x", "y")?);
            params.push(point("end_x", "end_y")?);
            if params[0] == params[1] {
                return None;
            }
            "drag"
        }
        "list_apps" => "list_apps",
        _ => return None,
    };
    Some(format!("{target}.{method}({})", params.join(", ")))
}

/// The operation as the question shows it. Adds the actions that only the
/// planner in this process proposes. They have no wire or SDK form.
pub(crate) fn describe(a: &Value) -> Option<String> {
    let app = || line(&a["app"], 256).filter(|s| !s.trim().is_empty()).map(|_| &a["app"]);
    Some(match a["kind"].as_str()? {
        "open" => format!("open {}", app()?),
        "activate" => format!("bring {} to the front", app()?),
        "wait" => format!("wait {} s", seconds(a)?),
        "paste" => {
            let text = a["text"].as_str().filter(|s| typed(s))?;
            format!("paste into {}: {}", app()?, Value::from(text))
        }
        _ => return render(a),
    })
}

/// A wait is short enough to stay inside the task's own time limits.
pub(crate) fn seconds(a: &Value) -> Option<f64> {
    a["seconds"].as_f64().filter(|n| *n > 0.0 && *n <= 10.0)
}

// A bounded, non-recursive grammar for existing clients. No aliases, statements,
// computed values or trailing tokens. Parse into data even when the input looks canonical.
struct Legacy<'a>(&'a str);

impl Legacy<'_> {
    fn eat(&mut self, token: &str) -> Option<()> {
        self.0 = self.0.trim_start_matches([' ', '\t']).strip_prefix(token)?;
        Some(())
    }

    fn string(&mut self) -> Option<Value> {
        let mut chars = self.0.trim_start_matches([' ', '\t']).chars();
        let quote = chars.next().filter(|c| matches!(c, '\'' | '"'))?;
        let mut out = String::new();
        loop {
            match chars.next()? {
                c if c == quote => {
                    self.0 = chars.as_str();
                    return Some(Value::String(out));
                }
                '\\' => out.push(match chars.next()? {
                    c @ ('\\' | '\'' | '"') => c,
                    'n' if LONG_TEXT => '\n',
                    _ => return None,
                }),
                c => out.push(c),
            }
        }
    }

    fn number(&mut self) -> Option<Value> {
        let s = self.0.trim_start_matches([' ', '\t']);
        let end = s
            .find(|c: char| !c.is_ascii_digit() && !matches!(c, '.' | '-'))
            .unwrap_or(s.len());
        self.0 = &s[end..];
        serde_json::from_str(&s[..end]).ok()
    }

    fn point(&mut self, a: &mut Value, x: &str, y: &str) -> Option<()> {
        self.eat("(")?;
        a[x] = self.number()?;
        self.eat(",")?;
        a[y] = self.number()?;
        self.eat(")")
    }

    fn parse(mut self) -> Option<Value> {
        if self.0.len() > 4096 {
            return None;
        }
        let mut a = json!({"version": 1});
        self.eat("computer.")?;
        if self.eat("app(").is_some() {
            a["app"] = self.string()?;
            self.eat(").")?;
            if self.eat("element(").is_some() {
                a["element"] = self.number()?;
                self.eat(").")?;
            }
        }
        let (method, args) = self.0.trim_start_matches([' ', '\t']).split_once('(')?;
        self.0 = args;
        let kind = match method {
            "click" => {
                let click = if self.eat("ClickOption(count=2)").is_some() {
                    "double_click"
                } else if self.eat("ClickOption(button=").is_some() {
                    if self.string()?.as_str()? != "right" {
                        return None;
                    }
                    self.eat(")")?;
                    "right_click"
                } else {
                    "click"
                };
                if a.get("element").is_none() {
                    if click != "click" {
                        self.eat(",")?;
                    }
                    self.eat("at=")?;
                    self.point(&mut a, "x", "y")?;
                }
                click
            }
            "type_text" | "press_key" => {
                a["text"] = self.string()?;
                if method == "press_key" {
                    "key"
                } else {
                    "type"
                }
            }
            "scroll" => {
                a["direction"] = self.string()?;
                if a.get("element").is_none() {
                    self.eat(",")?;
                    self.eat("at=")?;
                    self.point(&mut a, "x", "y")?;
                }
                if self.eat(",").is_some() {
                    self.eat("pages=")?;
                    a["pages"] = self.number()?;
                }
                "scroll"
            }
            "point" | "drag" => {
                self.point(&mut a, "x", "y")?;
                if method == "drag" {
                    self.eat(",")?;
                    self.point(&mut a, "end_x", "end_y")?;
                }
                method
            }
            "read" => {
                let view = self.eat("view=").is_some();
                if view {
                    a["view"] = self.string()?;
                }
                if (view && self.eat(",").is_some()) || (!view && self.0.trim_start().starts_with("full=")) {
                    self.eat("full=")?;
                    a["full"] = Value::Bool(if self.eat("True").is_some() {
                        true
                    } else {
                        self.eat("False")?;
                        false
                    });
                }
                "read"
            }
            "list_apps" => "list_apps",
            _ => return None,
        };
        self.eat(")")?;
        a["kind"] = Value::from(kind);
        self.0.trim_matches([' ', '\t']).is_empty().then_some(a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_calls_round_trip_through_both_formats() {
        let cases = [
            (json!({"kind":"click","x":12,"y":34}), "computer.click(at=(12, 34))"),
            (
                json!({"kind":"click","app":"Notes","element":1}),
                r#"computer.app("Notes").element(1).click()"#,
            ),
            (
                json!({"kind":"double_click","x":1,"y":2}),
                "computer.click(ClickOption(count=2), at=(1, 2))",
            ),
            (
                json!({"kind":"right_click","app":"A","element":0}),
                r#"computer.app("A").element(0).click(ClickOption(button="right"))"#,
            ),
            (
                json!({"kind":"scroll","direction":"down","x":-1,"y":20,"pages":0.5}),
                r#"computer.scroll("down", at=(-1, 20), pages=0.5)"#,
            ),
            (
                json!({"kind":"key","text":"ctrl+shift+a"}),
                r#"computer.press_key("ctrl+shift+a")"#,
            ),
            (
                json!({"kind":"type","app":"A","element":2,"text":"สวัสดี"}),
                r#"computer.app("A").element(2).type_text("สวัสดี")"#,
            ),
            (
                json!({"kind":"read","app":"A","view":"tree","full":true}),
                r#"computer.app("A").read(view="tree", full=True)"#,
            ),
            (json!({"kind":"point","x":1,"y":2}), "computer.point((1, 2))"),
            (
                json!({"kind":"drag","app":"A","x":1,"y":2,"end_x":3,"end_y":4}),
                r#"computer.app("A").drag((1, 2), (3, 4))"#,
            ),
            (json!({"kind":"list_apps"}), "computer.list_apps()"),
        ];
        let schema: Value = serde_json::from_str(include_str!("../../../protocol/mcp-action.json")).unwrap();
        let kinds = schema["properties"]["kind"]["enum"].as_array().unwrap();
        for (mut action, expected) in cases {
            assert!(kinds.contains(&action["kind"]));
            action["version"] = json!(1);
            assert_eq!(code(&json!({"action":action})).as_deref(), Some(expected));
            assert_eq!(code(&json!({"code":expected})).as_deref(), Some(expected));
        }
    }

    #[test]
    fn legacy_input_is_rebuilt_and_quotes_stay_inside_the_literal() {
        for (source, expected) in [
            ("computer.click(at=(12,34))", "computer.click(at=(12, 34))"),
            ("computer.app('Notes').read()", r#"computer.app("Notes").read()"#),
            (
                "computer.app('Notes').element(1).scroll('up')",
                r#"computer.app("Notes").element(1).scroll("up", pages=1)"#,
            ),
            (
                r#"computer.type_text('it\'s "a" \\ b')"#,
                r#"computer.type_text("it's \"a\" \\ b")"#,
            ),
            (
                r#"computer.app('x").read(); f("').read()"#,
                r#"computer.app("x\").read(); f(\"").read()"#,
            ),
        ] {
            assert_eq!(code(&json!({"code":source})).as_deref(), Some(expected));
        }
    }

    #[test]
    fn several_lines_of_text_stay_one_literal() {
        let expected = r#"computer.app("A").type_text("a\nb\n")"#;
        for text in ["a\nb\n", "a\r\nb\r\n"] {
            let action = json!({"version":1,"kind":"type","app":"A","text":text});
            assert_eq!(code(&json!({"action":action})).as_deref(), Some(expected));
        }
        assert_eq!(code(&json!({"code":expected})).as_deref(), Some(expected));
        assert_eq!(decode(expected).unwrap()["text"], "a\nb\n");
        let long = json!({"version":1,"kind":"type","text":"ก".repeat(TEXT_LIMIT)});
        assert!(render(&long).is_some());
        assert!(!typed("") && !typed(&"ก".repeat(TEXT_LIMIT + 1)));
    }

    #[test]
    fn reject_python_expressions_trailing_code_and_ambiguous_requests() {
        for source in [
            "computer.click(12, 34)",
            "computer.read(); computer.list_apps()",
            "computer.read()\ncomputer.read()",
            "computer.read() # ok",
            "computer.read(full=1)",
            "computer.__class__()",
            "computer.app(name).read()",
            "computer.app('A').element(2).click(at=(1,2))",
            "computer.click(at=(1+1, 2))",
            "computer.click(at=(1, 2), observe='none')",
            "computer.type_text(f'{x}')",
            "computer.type_text('x' + 'y')",
            "computer.type_text('x'); f('')",
            r"computer.type_text('\x41')",
            "computer.press_key('ctrl++a')",
        ] {
            assert!(code(&json!({"code":source})).is_none());
        }
        for args in [
            json!({}),
            json!({"action":null,"code":"computer.read()"}),
            json!({"action":{"version":1,"kind":"read"},"code":"computer.read()"}),
        ] {
            assert!(code(&args).is_none());
        }
    }

    #[test]
    fn reject_invalid_versions_targets_and_arguments() {
        for action in [
            json!({"kind":"read"}),
            json!({"version":2,"kind":"read"}),
            json!({"version":1,"kind":"read","app":" "}),
            json!({"version":1,"kind":"read","full":"True"}),
            json!({"version":1,"kind":"read","view":"bad"}),
            json!({"version":1,"kind":"list_apps","app":"A"}),
            json!({"version":1,"kind":"click","element":1}),
            json!({"version":1,"kind":"click","app":"A","element":1,"x":1,"y":2}),
            json!({"version":1,"kind":"click","app":"A","x":-1,"y":2}),
            json!({"version":1,"kind":"click","x":true,"y":2}),
            json!({"version":1,"kind":"click","x":1}),
            json!({"version":1,"kind":"click","x":1,"y":2,"approved":true}),
            json!({"version":1,"kind":"scroll","app":"A","element":1,"direction":"left","pages":11}),
            json!({"version":1,"kind":"key","text":"ctrl+ctrl+a"}),
            json!({"version":1,"kind":"key","text":"alt+unknown"}),
            json!({"version":1,"kind":"key","text":"F25"}),
            json!({"version":1,"kind":"type","text":"a\tb"}),
            json!({"version":1,"kind":"type","text":"a\rb"}),
            json!({"version":1,"kind":"type","text":"a\u{2028}b"}),
            json!({"version":1,"kind":"type","text":"😀".repeat(1001)}),
            json!({"version":1,"kind":"key","text":"a\nb"}),
            json!({"version":1,"kind":"read","app":"a\nb"}),
            // Native planner actions. A client cannot send them over MCP.
            json!({"version":1,"kind":"open","app":"A"}),
            json!({"version":1,"kind":"activate","app":"A"}),
            json!({"version":1,"kind":"paste","app":"A","text":"x"}),
            json!({"version":1,"kind":"wait","app":"A","seconds":1}),
        ] {
            assert!(code(&json!({"action":action})).is_none());
        }
    }
}
