//! The table that bridge/tests/test_shared_cases.py checks against redact.py.
use super::*;
use serde_json::Value;

const CASES: &str = include_str!("../../../../qa/windows-runtime/redact-cases.json");

#[derive(serde::Deserialize)]
struct Cases {
    secrets: Vec<String>,
    text: Vec<(String, String)>,
    tree: Vec<(Value, Value)>,
}

#[test]
fn text_and_messages_are_scrubbed_as_in_python() {
    let cases: Cases = serde_json::from_str(CASES).unwrap();
    assert!(cases.text.len() > 50 && cases.tree.len() > 10);
    // Python has every key in its environment. Here some were looked up later.
    let environment: Vec<_> = cases.secrets.iter().flat_map(|key| known::spellings(key)).collect();
    assert_eq!(environment.len(), 3);
    for looked_up in [vec![], environment.clone()] {
        let own = Scrubber::from_parts(
            "",
            if looked_up.is_empty() {
                environment.clone()
            } else {
                vec![]
            },
        );
        for key in &cases.secrets {
            if !looked_up.is_empty() {
                remember(key);
            }
        }
        for (text, expected) in &cases.text {
            let mut clean = Cow::Borrowed(text.as_str());
            own.sensitive(&mut clean);
            assert_eq!(clean, *expected);
        }
    }
    for (text, expected) in &cases.text {
        assert_eq!(credentials(text), *expected);
    }
    for (message, expected) in cases.tree {
        assert_eq!(serde_json::from_str::<Value>(&line(message)).unwrap(), expected);
    }
}
