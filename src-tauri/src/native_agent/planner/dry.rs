//! A single dry-run reply. Only fixed preview titles leave the plan
//! parser. There is no executable action, observation or consent token.
use super::{parse_json, plain, valid_action, visual, Turn, Value};
use crate::native_agent::{desktop::Desktop, private_drive};

pub(super) const RULES: &str = r#"Propose a dry run only. You cannot observe the desktop, perform actions or verify results. Never claim that a step ran, succeeded or was approved.
Return exactly one JSON object without Markdown, code or tools.
For a text-only answer or a blocked request use {"done":"brief answer or limitation in the user's language"}.
For desktop work propose 1 to 16 steps in {"plan":[{"version":1,"kind":"read","app":"Notes"},{"version":1,"kind":"click","app":"Notes","x":20,"y":10}]}.
Every step needs version 1, an exact app name and a kind. Read needs no extra fields. For click, double_click, right_click, scroll or drag use nonnegative integer x and y relative to the app. Positions are illustrative only. For drag add a distinct end_x,end_y. Scroll requires direction (up, down, left or right) and optional pages greater than 0 and at most 10.
For type use text with a short placeholder instead of private content. For key use text with one key or shortcut. Open starts an app and activate brings one to the front. Both need no extra fields. Wait needs seconds up to 10. Each text is one line of at most 200 UTF-16 units. Never request or include secrets, screenshots, element IDs, labels, approvals or other fields. Never propose interacting with a security or permission challenge."#;

fn directional_override(text: &str) -> bool {
    text.chars()
        .any(|c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

fn title(action: &Value) -> Option<&'static str> {
    if !(valid_action(action) || visual::gesture(action)) {
        return None;
    }
    if action["kind"] == "list_apps" {
        return Some("Preview listing the running apps");
    }
    let app = action["app"].as_str()?;
    if app.trim() != app || directional_override(app) || action["text"].as_str().is_some_and(directional_override) {
        return None;
    }
    // Only a pure shape check for the driver's accepted key chords.
    // Do not construct a Desktop, render SDK code or keep any model fields.
    Some(match action["kind"].as_str()? {
        "read" => "Preview reading the app window",
        "click" => "Preview a click",
        "double_click" => "Preview a double-click",
        "right_click" => "Preview a right-click",
        "type" => "Preview typing in the focused field",
        "paste" => "Preview pasting into the focused field",
        "open" if Desktop::supports(action) => "Preview opening an app",
        "activate" if Desktop::supports(action) => "Preview bringing an app to the front",
        "wait" => "Preview waiting for the app",
        "key" if Desktop::supports(action) => "Preview a key press or shortcut",
        "drag" => "Preview dragging within the window",
        "scroll" => match action["direction"].as_str()? {
            "up" => "Preview scrolling up",
            "down" => "Preview scrolling down",
            "left" => "Preview scrolling left",
            "right" => "Preview scrolling right",
            _ => return None,
        },
        _ => return None,
    })
}

/// In Private mode with its one app. A plan that names another one is not shown at all.
pub(super) fn decode(content: &str, only: Option<&str>) -> Option<Turn> {
    if content.len() > 4096 {
        return None;
    }
    let value = parse_json(content.as_bytes())?;
    let map = value.as_object()?;
    if map.len() != 1 {
        return None;
    }
    if let Some(answer) = map.get("done") {
        let text = answer.as_str()?;
        return (plain(text, 1024) && !directional_override(text)).then(|| Turn::Done(text.trim().to_owned()));
    }
    let plan = map.get("plan")?.as_array()?;
    if !(1..=16).contains(&plan.len()) {
        return None;
    }
    // Reject the entire plan before showing even the first title.
    let titles = plan
        .iter()
        .map(|action| {
            let kept = only.is_none_or(|app| private_drive::allowed(app, action));
            title(action).filter(|_| kept).map(str::to_owned)
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Turn::DryPlan(titles))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn decode(content: &str) -> Option<Turn> {
        super::decode(content, None)
    }

    fn read() -> Value {
        json!({"version":1,"kind":"read","app":"Notes"})
    }

    fn rejected(action: Value) {
        assert!(decode(&json!({"plan":[read(),action]}).to_string()).is_none());
    }

    #[test]
    fn only_fixed_descriptions_leave_the_parser_in_proposed_order() {
        let content = json!({"plan":[
            {"version":1,"kind":"read","app":"Private caption","view":"image"},
            {"version":1,"kind":"click","app":"Notes","x":124,"y":75},
            {"version":1,"kind":"double_click","app":"Notes","x":0,"y":0},
            {"version":1,"kind":"right_click","app":"Notes","x":6,"y":1},
            {"version":1,"kind":"type","app":"Notes","text":"ข้อความส่วนตัว"},
            {"version":1,"kind":"key","app":"Notes","text":"ctrl+shift+a"},
            {"version":1,"kind":"scroll","app":"Notes","x":9,"y":6,"direction":"down","pages":0.5},
            {"version":1,"kind":"drag","app":"Notes","x":9,"y":6,"end_x":7,"end_y":8}
        ]})
        .to_string();
        let Some(Turn::DryPlan(titles)) = decode(&content) else {
            panic!("expected preview titles")
        };
        assert_eq!(
            titles,
            [
                "Preview reading the app window",
                "Preview a click",
                "Preview a double-click",
                "Preview a right-click",
                "Preview typing in the focused field",
                "Preview a key press or shortcut",
                "Preview scrolling down",
                "Preview dragging within the window",
            ]
        );
        assert!(super::super::proposal(&content).is_none());
    }

    #[test]
    fn done_is_a_bounded_text_answer_and_cannot_accompany_a_plan() {
        assert!(matches!(decode(r#"{"done":"  ข้อมูลไม่พอ  "}"#), Some(Turn::Done(s)) if s == "ข้อมูลไม่พอ"));
        for text in ["", "  ", "data:image/png;base64,AA", "\u{202e}hidden", "abc\u{0}"] {
            assert!(decode(&json!({"done":text}).to_string()).is_none());
        }
        assert!(decode(&json!({"done":"x".repeat(1025)}).to_string()).is_none());
        assert!(decode(&json!({"done":"answer","plan":[read()]}).to_string()).is_none());
    }

    #[test]
    fn no_duplicate_keys_extra_commands_or_unbounded_plans() {
        for text in [
            "{}",
            r#"{"done":"one","done":"two"}"#,
            r#"{"done":true}"#,
            r#"{"plan":null}"#,
            r#"{"plan":[]}"#,
            r#"{"plan":{"version":1,"kind":"read","app":"A"}}"#,
            r#"{"action":{"version":1,"kind":"read","app":"A"}}"#,
            r#"{"plan":[{"version":1,"kind":"read","app":"A"}],"private":true}"#,
            r#"{"plan":[],"plan":[{"version":1,"kind":"read","app":"A"}]}"#,
            r#"{"plan":[{"version":1,"kind":"read","app":"A","app":"B"}]}"#,
            r#"{"plan":[{"version":1,"kind":"read","app":"A"}]}{}"#,
        ] {
            assert!(decode(text).is_none());
        }
        for n in [1, 16, 17] {
            let plan = json!({"plan":vec![read();n]}).to_string();
            assert_eq!(matches!(decode(&plan), Some(Turn::DryPlan(v)) if v.len() == n), n <= 16);
        }
        let padded = format!("{}{}", json!({"plan":[read()]}), " ".repeat(4096));
        assert!(decode(&padded).is_none());
    }

    #[test]
    fn a_single_invalid_member_rejects_the_whole_plan() {
        for bad in [
            Value::Null,
            json!({"version":1,"kind":"read"}),
            json!({"version":1,"kind":"read","app":" "}),
            json!({"kind":"read","app":"A"}),
            json!({"version":2,"kind":"read","app":"A"}),
            json!({"version":1,"kind":"read","app":"a".repeat(257)}),
            json!({"version":1,"kind":"read","app":"A\u{2066}B"}),
            json!({"version":1,"kind":"read","app":"A","view":"tree"}),
            json!({"version":1,"kind":"read","app":"A","title":"Injected"}),
            json!({"version":1,"kind":"read","app":"A","private":false}),
            json!({"version":1,"kind":"read","app":"A","code":"ignored"}),
            json!({"version":1,"kind":"click","app":"A","element":7}),
            json!({"version":1,"kind":"click","app":"A","x":4}),
            json!({"version":1,"kind":"click","app":"A","x":-1,"y":1}),
            json!({"version":1,"kind":"click","app":"A","x":2147483648_u64,"y":1}),
            json!({"version":1,"kind":"type","app":"A","text":"😃".repeat(1001)}),
            json!({"version":1,"kind":"type","app":"A","text":"two\tfields"}),
            json!({"version":1,"kind":"key","app":"A","text":"two\nlines"}),
            json!({"version":1,"kind":"key","app":"A","text":"ctrl+ctrl+r"}),
            json!({"version":1,"kind":"key","app":"A","text":"escape now"}),
            json!({"version":1,"kind":"key","app":"A","text":"ctrl+alt+Delete"}),
            json!({"version":1,"kind":"open","app":"C:\\Tools\\a.exe"}),
            json!({"version":1,"kind":"open","app":"https://example.com"}),
            json!({"version":1,"kind":"open","app":"A","text":"--flag"}),
            json!({"version":1,"kind":"activate","app":"A","then":{"version":1,"kind":"read","app":"A"}}),
            json!({"version":1,"kind":"wait","app":"A","seconds":11}),
            json!({"version":1,"kind":"list_apps","app":"A"}),
            json!({"version":1,"kind":"point","app":"A","x":4,"y":1}),
            json!({"version":1,"kind":"drag","app":"A","x":1,"y":2,"end_x":1,"end_y":2}),
            json!({"version":1,"kind":"scroll","app":"A","x":1,"y":2,"direction":"up","pages":11}),
            json!({"version":1,"kind":"scroll","app":"A","x":1,"y":2,"direction":"forward"}),
        ] {
            rejected(bad);
        }
    }

    #[test]
    fn a_private_plan_is_shown_only_if_every_step_is_for_the_picked_app() {
        let decode = |steps: Value| super::decode(&json!({"plan":steps}).to_string(), Some("Notes"));
        let click = |app: &str| json!({"version":1,"kind":"click","app":app,"x":1,"y":2});
        assert!(matches!(decode(json!([read(), click("Notes")])), Some(Turn::DryPlan(titles)) if titles.len() == 2));
        for other in [
            click("Mail"),
            json!({"version":1,"kind":"open","app":"Mail"}),
            json!({"version":1,"kind":"list_apps"}),
        ] {
            assert!(decode(json!([read(), other])).is_none(), "{other}");
        }
        assert!(super::decode(r#"{"done":"No"}"#, Some("Notes")).is_some());
    }
}
