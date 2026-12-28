//! Shared strict value reader for MCP and realtime tool arguments.
use serde::Deserialize;
use serde_json::Value;

// Value normally keeps the last of two identical names. Never turn a "dry"
// into an "act", or a refusal into a grant, by discarding an earlier field.
pub(crate) struct Frame(pub Value);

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
