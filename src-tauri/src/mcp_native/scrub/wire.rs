//! What redact.py does to every line the bridge writes: keys, tokens and proxy passwords
//! go, and the rest stays as the person or the model wrote it. A path or a name is hidden
//! only in text for another program (`Scrubber::text`).

use super::{configured, Scrubber};
use serde_json::Value;
use std::borrow::Cow;
use std::sync::LazyLock;

static KEYS: LazyLock<Scrubber> = LazyLock::new(|| Scrubber::from_parts("", configured()));

/// `Redactor.scrub`. For text of any origin on its way to stderr.
pub(crate) fn credentials(text: &str) -> Cow<'_, str> {
    let mut clean = Cow::Borrowed(text);
    KEYS.sensitive(&mut clean);
    clean
}

/// `scrub_tree`: every string of a message but its field names and its pixels. A scrub
/// could only corrupt pixels, and scanning a large picture takes time.
pub(crate) fn tree(value: &mut Value) {
    match value {
        Value::String(text) => {
            if let Cow::Owned(clean) = credentials(text) {
                *value = Value::String(clean);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(tree),
        Value::Object(fields) => {
            let pixels = match fields.get("type").and_then(Value::as_str) {
                Some("image") => Some("data"),
                Some("confirm") => Some("preview"),
                _ => None,
            };
            for (name, item) in fields {
                if pixels != Some(name.as_str()) {
                    tree(item);
                }
            }
        }
        _ => {}
    }
}

/// One event or reply as the line that leaves this worker.
pub(crate) fn line(mut message: Value) -> String {
    tree(&mut message);
    message.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_native::scrub::remember;
    use serde_json::json;

    #[test]
    fn every_string_of_an_event_is_scrubbed_and_its_protocol_fields_stay() {
        remember("made up phrase");
        let count = 10_u64.pow(15);
        let event = json!({"dir":"event","type":"done","task":"native-private-0011223344556677","id":"native-visual-00112233445566778899aabbccddeeff",
            "reason":"input_failed","summary":format!("used made up phrase and Bearer {count}"),
            "steps":[{"n":1,"title":"see http://local:made-up@host"},["made up phrase"]],"on":true,"spent_usd":0.25,"none":null});
        let sent: Value = serde_json::from_str(&line(event.clone())).unwrap();
        for field in ["dir", "type", "task", "id", "reason", "on", "spent_usd", "none"] {
            assert_eq!(sent[field], event[field], "{field}");
        }
        assert_eq!(sent["summary"], "used [redacted] and Bearer [redacted]");
        assert_eq!(
            sent["steps"],
            json!([{"n":1,"title":"see http://local:[redacted]@host"},["[redacted]"]])
        );
    }

    #[test]
    fn pixels_stay_byte_for_byte_and_only_where_they_are_pixels() {
        let pixels = format!("Bearer {}", 10_u64.pow(15));
        let same = |value: Value| {
            let line = line(value.clone());
            assert_eq!(line, value.to_string());
        };
        same(json!({"type":"image","data":pixels}));
        same(json!({"type":"confirm","preview":pixels,"content":[{"type":"image","data":pixels}]}));
        for value in [
            json!({"type":"text","data":pixels}),
            json!({"type":"confirm","data":pixels}),
            json!({"type":"image","preview":pixels}),
            json!({"type":["image"],"data":pixels}),
            json!({"type":"confirm","preview":"","question":pixels}),
            json!({"data":pixels}),
        ] {
            let line = line(value);
            assert!(line.contains("Bearer [redacted]") && !line.contains(&pixels), "{line}");
        }
    }

    #[test]
    fn a_path_or_a_name_in_a_request_stays_as_in_python() {
        for text in [
            r"เปิด C:\Users\ExampleName\Documents\รายงาน.txt",
            "Open /home/examplename/report.txt for Example Name",
            "e\u{301}",
        ] {
            assert_eq!(credentials(text), text);
            let event = json!({"dir":"event","type":"voice_final","text":text});
            assert_eq!(line(event.clone()), event.to_string());
        }
    }
}
