//! Small stdio protocol surface for the negotiated tool set.
use super::{drive, Scope};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{self, Write};

// Value normally keeps the last of two identical names. Never turn a "dry"
// into an "act", or a refusal into a grant, by discarding an earlier field.
pub(super) struct Frame(pub Value);

impl<'de> Deserialize<'de> for Frame {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Unique;
        impl<'de> serde::de::Visitor<'de> for Unique {
            type Value = Frame;
            fn expecting(&self, fmt: &mut std::fmt::Formatter) -> std::fmt::Result {
                fmt.write_str("a JSON value with unique field names")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Frame, A::Error> {
                let mut fields = serde_json::Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    let serde_json::map::Entry::Vacant(slot) = fields.entry(key) else {
                        return Err(serde::de::Error::custom("duplicate field"));
                    };
                    slot.insert(map.next_value::<Frame>()?.0);
                }
                Ok(Frame(Value::Object(fields)))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Frame, A::Error> {
                let mut fields = Vec::new();
                while let Some(Frame(item)) = seq.next_element()? {
                    fields.push(item);
                }
                Ok(Frame(Value::Array(fields)))
            }
            fn visit_str<E>(self, v: &str) -> Result<Frame, E> {
                Ok(Frame(v.into()))
            }
            fn visit_bool<E>(self, v: bool) -> Result<Frame, E> {
                Ok(Frame(v.into()))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Frame, E> {
                Ok(Frame(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Frame, E> {
                Ok(Frame(v.into()))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Frame, E> {
                Ok(Frame(v.into()))
            }
            fn visit_unit<E>(self) -> Result<Frame, E> {
                Ok(Frame(Value::Null))
            }
        }
        deserializer.deserialize_any(Unique)
    }
}

const DRIVE_INSTRUCTIONS: &str = include_str!(concat!(env!("OUT_DIR"), "/mcp-drive.txt"));
const HANDOFF_INSTRUCTIONS: &str = include_str!(concat!(env!("OUT_DIR"), "/mcp-handoff.txt"));

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Task {
    pub text: String,
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default = "wait")]
    pub wait: bool,
}

fn default_mode() -> String {
    "act".into()
}
fn wait() -> bool {
    true
}

pub(super) enum Tool {
    Drive(drive::Request),
    Run(Task),
    Mode(String),
    Status,
    Stop,
}

pub(super) fn mode(value: &str) -> bool {
    matches!(value, "dry" | "act" | "guide")
}

// Common requests can borrow the method and version directly. Unknown fields
// and escaped method names still go through Frame, including duplicate checks.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<'a> {
    jsonrpc: &'a str,
    method: &'a str,
    id: Frame,
    params: Frame,
}

// Absence is meaningful: an acceptance has no direction, and a broadcast
// cannot confer task ownership. JSON null is not an absent field.
fn direction<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<&'de str>, D::Error> {
    <&str>::deserialize(d).map(Some)
}

// Borrow only the common lifecycle messages. Everything else goes through
// Frame, including escaped task names, extra fields and duplicate names.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Progress<'a> {
    #[serde(default, borrow, deserialize_with = "direction")]
    dir: Option<&'a str>,
    #[serde(rename = "type")]
    kind: &'a str,
    task: &'a str,
}

pub(super) fn progress(bytes: &[u8]) -> Option<(&str, &str)> {
    if bytes.first() != Some(&b'{') || bytes.len() > 384 {
        return None;
    }
    let Progress { dir, kind, task } = serde_json::from_slice(bytes).ok()?;
    match (dir, kind) {
        (Some("event"), "thinking" | "stopped") | (None, "accepted") => Some((task, kind)),
        _ => None,
    }
}

pub(super) fn valid_id(id: &Value) -> bool {
    id.is_i64() || id.is_u64() || id.as_str().is_some_and(|s| s.len() <= 256)
}

pub(super) fn envelope(bytes: &[u8]) -> Option<(&str, Value, Value)> {
    // Serde also accepts positional structs. JSON-RPC requires a map.
    if bytes.first() != Some(&b'{') {
        return None;
    }
    let Envelope {
        jsonrpc,
        method,
        id: Frame(id),
        params: Frame(params),
    } = serde_json::from_slice(bytes).ok()?;
    (jsonrpc == "2.0" && valid_id(&id)).then_some((method, id, params))
}

pub(super) fn tool(params: &mut Value, scope: Scope) -> Option<Tool> {
    let args = params
        .get_mut("arguments")
        .map(Value::take)
        .unwrap_or_else(|| json!({}));
    let count = args.as_object()?.len();
    match params["name"].as_str()? {
        "run_task" if scope.handoff => {
            let task: Task = serde_json::from_value(args).ok()?;
            (mode(&task.mode) && !task.text.trim().is_empty()).then_some(Tool::Run(task))
        }
        "set_mode" if scope.handoff && count == 1 => {
            let name = args["mode"].as_str()?;
            mode(name).then(|| Tool::Mode(name.to_owned()))
        }
        "task_status" if count == 0 => Some(Tool::Status),
        "stop" if count == 0 => Some(Tool::Stop),
        name if scope.drive => drive::parse(name, args).map(Tool::Drive),
        _ => None,
    }
}

pub(super) fn result(id: &Value, data: Value) -> Value {
    // Move image blocks into the envelope without cloning their base64 payload.
    let mut envelope = json!({"jsonrpc":"2.0","id":id});
    envelope["result"] = data;
    envelope
}

pub(super) fn error(id: &Value, code: i32, message: &'static str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

pub(super) fn ok(id: &Value, value: Value) -> Value {
    let mut data = json!({"content":[{"type":"text","text":value.to_string()}],"isError":false});
    data["structuredContent"] = value;
    result(id, data)
}

// A successful response carries the same JSON twice, once as escaped text.
// Serialize the payload once. Only serde_json can supply the raw value below.
pub(super) fn write_ok(writer: &mut impl Write, id: &Value, value: &impl serde::Serialize) -> io::Result<()> {
    write_payload(writer, id, &serde_json::to_string(value)?)
}

pub(super) fn write_idle(writer: &mut impl Write, id: &Value) -> io::Result<()> {
    write_payload(writer, id, r#"{"phase":"idle"}"#)
}

fn write_payload(writer: &mut impl Write, id: &Value, payload: &str) -> io::Result<()> {
    let mut bytes = Vec::with_capacity(160 + 2 * payload.len());
    bytes.extend_from_slice(br#"{"jsonrpc":"2.0","id":"#);
    serde_json::to_writer(&mut bytes, id)?;
    bytes.extend_from_slice(br#","result":{"content":[{"type":"text","text":"#);
    serde_json::to_writer(&mut bytes, payload)?;
    bytes.extend_from_slice(br#"}],"isError":false,"structuredContent":"#);
    bytes.extend_from_slice(payload.as_bytes());
    bytes.extend_from_slice(b"}}\n");
    writer.write_all(&bytes)?;
    writer.flush()
}

pub(super) fn fail(id: &Value, message: &'static str) -> Value {
    result(id, json!({"content":[{"type":"text","text":message}],"isError":true}))
}

pub(super) fn initialize(id: &Value, params: &Value, scope: Scope) -> Option<Value> {
    let version = match params["protocolVersion"].as_str()? {
        v @ ("2024-11-05" | "2025-03-26" | "2025-06-18") => v,
        _ => "2025-11-25",
    };
    params["capabilities"].as_object()?;
    params["clientInfo"]["name"].as_str()?;
    params["clientInfo"]["version"].as_str()?;
    Some(result(
        id,
        json!({
            "protocolVersion":version,
            "serverInfo":{"name":"vayun","version":env!("CARGO_PKG_VERSION")},
            "capabilities":{"tools":{"listChanged":false}},
            "instructions": if scope.drive { DRIVE_INSTRUCTIONS } else { HANDOFF_INSTRUCTIONS }
        }),
    ))
}

// These nonempty lists contain only compact, validated JSON from the build.
pub(super) fn list(writer: &mut impl Write, id: &Value, scope: Scope) -> io::Result<()> {
    const DRIVE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/mcp-drive.items"));
    const HANDOFF: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/mcp-handoff.items"));
    const SHARED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/mcp-shared.items"));
    let tail = if scope.handoff { HANDOFF } else { SHARED };
    let mut bytes = Vec::with_capacity(1200 + tail.len() + if scope.drive { DRIVE.len() } else { 0 });
    bytes.extend_from_slice(br#"{"jsonrpc":"2.0","id":"#);
    serde_json::to_writer(&mut bytes, id)?;
    bytes.extend_from_slice(br#","result":{"tools":["#);
    if scope.drive {
        bytes.extend_from_slice(DRIVE);
        bytes.push(b',');
    }
    bytes.extend_from_slice(tail);
    bytes.extend_from_slice(b"]}}\n");
    writer.write_all(&bytes)?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borrowed_progress_only_accepts_unambiguous_short_events() {
        assert_eq!(progress(br#"{"type":"accepted","task":"t"}"#), Some(("t", "accepted")));
        for kind in ["thinking", "stopped"] {
            let data = json!({"dir":"event","type":kind,"task":"ทดสอบ"}).to_string();
            assert_eq!(progress(data.as_bytes()), Some(("ทดสอบ", kind)));
        }
        for data in [
            r#"["event","thinking","t"]"#,
            r#"{"dir":null,"type":"accepted","task":"t"}"#,
            r#"{"dir":"event","type":"accepted","task":"t"}"#,
            r#"{"dir":"reply","type":"accepted","task":"t"}"#,
            r#"{"type":"accepted","task":"t","task":"u"}"#,
            r#"{"type":"accepted","task":"t","extra":true}"#,
            r#"{"type":"accepted","task":"\u0074"}"#,
            r#"{"type":"thinking","task":"t"}"#,
            r#"{"dir":"reply","type":"thinking","task":"t"}"#,
            r#"{"dir":"event","type":"step","task":"t"}"#,
            r#"{"dir":"event","type":"thinking","task":"t","task":"u"}"#,
            r#"{"dir":"event","type":"thinking","task":"t","title":"a"}"#,
            r#"{"dir":"event","type":"thinking","task":"t"}{}"#,
        ] {
            assert!(progress(data.as_bytes()).is_none());
        }
    }

    #[test]
    fn idle_output_matches_status_in_both_representations() {
        let state = super::super::state::State::default();
        for id in [json!("a\\\"\nข"), json!(1)] {
            let (mut actual, mut expected) = (Vec::new(), Vec::new());
            write_idle(&mut actual, &id).unwrap();
            write_ok(&mut expected, &id, &state.status()).unwrap();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn compact_result_keeps_escaped_text_and_structured_content_identical() {
        for id in [json!(42), json!("\"test\\\nไทย")] {
            for value in [
                json!({"phase":"idle"}),
                json!({"steps":[{"title":"ทดสอบ\"\n\r\\\t"}],"ok":false}),
            ] {
                let mut output = Vec::new();
                write_ok(&mut output, &id, &value).unwrap();
                assert_eq!(output.iter().filter(|b| **b == b'\n').count(), 1);
                let Frame(msg) = serde_json::from_slice(&output).unwrap();
                assert_eq!(msg, ok(&id, value));
            }
        }
    }

    #[test]
    fn compact_discovery_preserves_every_field_and_escapes_client_ids() {
        let mut drive: Value = serde_json::from_str(include_str!("../../../protocol/mcp-drive.json")).unwrap();
        let handoff: Value = serde_json::from_str(include_str!("../../../protocol/mcp-handoff.json")).unwrap();
        let tools = drive["tools"].as_array_mut().unwrap();
        let act = tools.iter_mut().find(|t| t["name"] == "act").unwrap();
        act["inputSchema"]["properties"]["action"] =
            serde_json::from_str(include_str!("../../../protocol/mcp-action.json")).unwrap();
        let id = json!("test\"}\nตัวอย่าง");
        for scope in [
            Scope::HANDOFF,
            Scope {
                drive: true,
                handoff: false,
            },
            Scope {
                drive: true,
                handoff: true,
            },
        ] {
            let mut expected = if scope.drive { tools.clone() } else { vec![] };
            expected.extend(
                handoff["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|t| scope.handoff || t["name"] == "task_status" || t["name"] == "stop")
                    .cloned(),
            );
            let mut bytes = Vec::new();
            list(&mut bytes, &id, scope).unwrap();
            assert_eq!(bytes.iter().filter(|b| **b == b'\n').count(), 1);
            let Frame(actual) = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(actual, result(&id, json!({"tools":expected})));
        }
    }

    #[test]
    fn only_advertised_handoff_tools_and_checked_arguments() {
        let mut output = Vec::new();
        list(&mut output, &json!(1), Scope::HANDOFF).unwrap();
        let tools: Value = serde_json::from_slice(&output).unwrap();
        let items = tools["result"]["tools"].as_array().unwrap();
        assert_eq!(items.len(), 4);
        for entry in items {
            let args = match entry["name"].as_str().unwrap() {
                "run_task" => json!({"text":"test"}),
                "set_mode" => json!({"mode":"dry"}),
                _ => json!({}),
            };
            assert!(tool(&mut json!({"name":entry["name"],"arguments":args}), Scope::HANDOFF).is_some());
        }
        for (name, args) in [
            ("run_task", json!({"text":"  "})),
            ("run_task", json!({"text":"go","wait":1})),
            ("run_task", json!({"text":"go","mode":"run"})),
            ("run_task", json!({"text":"go","form_call":"user"})),
            ("set_mode", json!({"mode":"admin"})),
            ("stop", json!({"task": "other"})),
            ("act", json!({})),
            ("begin", json!({})),
            ("run_plan", json!({})),
        ] {
            assert!(tool(&mut json!({"name":name,"arguments":args}), Scope::HANDOFF).is_none());
        }
    }
}
