//! Small stdio protocol surface for the negotiated tool set.
use super::{drive, Scope};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::LazyLock;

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
                    if fields.contains_key(&key) {
                        return Err(serde::de::Error::custom("duplicate field"));
                    }
                    fields.insert(key, map.next_value::<Frame>()?.0);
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

static CONTRACT: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../protocol/mcp-handoff.json")).expect("valid frozen handoff tool schemas")
});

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

pub(super) fn tool(params: &Value, scope: Scope) -> Option<Tool> {
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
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
    result(
        id,
        json!({"content":[{"type":"text","text":value.to_string()}],
                      "structuredContent":value,"isError":false}),
    )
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
            "instructions": if scope.drive { &DRIVE["instructions"] } else { &CONTRACT["instructions"] }
        }),
    ))
}

static DRIVE: LazyLock<Value> = LazyLock::new(|| {
    let mut contract: Value =
        serde_json::from_str(include_str!("../../../protocol/mcp-drive.json")).expect("Drive contract");
    let act = contract["tools"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|item| item["name"] == "act")
        .unwrap();
    // Inline the schema so the client never needs to resolve an external reference.
    act["inputSchema"]["properties"]["action"] =
        serde_json::from_str(include_str!("../../../protocol/mcp-action.json")).expect("action schema");
    contract
});

pub(super) fn list(id: &Value, scope: Scope) -> Value {
    let mut tools = if scope.drive {
        DRIVE["tools"].as_array().unwrap().clone()
    } else {
        Vec::new()
    };
    tools.extend(
        CONTRACT["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| scope.handoff || matches!(t["name"].as_str(), Some("task_status" | "stop")))
            .cloned(),
    );
    result(id, json!({"tools":tools}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_advertised_handoff_tools_and_checked_arguments() {
        let tools = list(&json!(1), Scope::HANDOFF);
        let items = tools["result"]["tools"].as_array().unwrap();
        assert_eq!(items.len(), 4);
        for entry in items {
            let args = match entry["name"].as_str().unwrap() {
                "run_task" => json!({"text":"test"}),
                "set_mode" => json!({"mode":"dry"}),
                _ => json!({}),
            };
            assert!(tool(&json!({"name":entry["name"],"arguments":args}), Scope::HANDOFF).is_some());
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
            assert!(tool(&json!({"name":name,"arguments":args}), Scope::HANDOFF).is_none());
        }
    }
}
