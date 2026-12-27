//! Protocol 6's input-disabled app picker. Parse one complete line without
//! building a JSON object tree. Only running display names leave this module.
use serde::{
    de::{Error, MapAccess, SeqAccess, Visitor},
    Deserialize, Deserializer,
};
use std::{borrow::Cow, collections::HashSet, fmt, marker::PhantomData};

const BAD: &str = "Invalid Windows application catalogue.";
const LIMIT: usize = 4096;

// Borrow unescaped names and IDs. Check escaped strings before copying
// from serde_json's scratch space. No field contents appear in errors.
struct Text<'a>(Cow<'a, str>);

impl<'de> Deserialize<'de> for Text<'de> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Word;
        impl<'de> Visitor<'de> for Word {
            type Value = Text<'de>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a bounded string")
            }
            fn visit_borrowed_str<E: Error>(self, s: &'de str) -> Result<Self::Value, E> {
                if s.len() > LIMIT {
                    return Err(E::custom(BAD));
                }
                Ok(Text(Cow::Borrowed(s)))
            }
            fn visit_str<E: Error>(self, s: &str) -> Result<Self::Value, E> {
                if s.len() > LIMIT {
                    return Err(E::custom(BAD));
                }
                Ok(Text(Cow::Owned(s.to_owned())))
            }
        }
        d.deserialize_str(Word)
    }
}

fn identity<'de, E: Error>(Text(s): Text<'de>) -> Result<Cow<'de, str>, E> {
    if s.trim().is_empty() || s.contains(['\0', '\r', '\n']) {
        return Err(E::custom(BAD));
    }
    Ok(s)
}

// Every object, including discarded metadata, uses this duplicate check.
// The five common application fields need no heap-allocated key set.
trait Fields<'de>: Default {
    fn field<M: MapAccess<'de>>(&mut self, key: &str, map: &mut M) -> Result<(), M::Error>;
}

fn fields<'de, M: MapAccess<'de>, T: Fields<'de>>(mut map: M) -> Result<T, M::Error> {
    let mut out = T::default();
    let mut common = 0u8;
    let mut extra = HashSet::new();
    while let Some(Text(key)) = map.next_key::<Text>()? {
        let bit = match key.as_ref() {
            "id" => 1,
            "displayName" => 2,
            "isRunning" => 4,
            "path" => 8,
            "identifier" => 16,
            _ => 0,
        };
        if common & bit != 0 || (bit == 0 && (extra.len() >= LIMIT || extra.contains(&key))) {
            return Err(M::Error::custom(BAD));
        }
        common |= bit;
        out.field(&key, &mut map)?;
        if bit == 0 {
            extra.insert(key);
        }
    }
    Ok(out)
}

// Force object syntax. Derived structs can also accept positional arrays.
struct Object<T>(T);
impl<'de, T: Fields<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Map<T>(PhantomData<T>);
        impl<'de, T: Fields<'de>> Visitor<'de> for Map<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object with unique fields")
            }
            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                fields(map).map(Object)
            }
        }
        d.deserialize_map(Map(PhantomData))
    }
}

// IgnoredAny would silently accept duplicate keys. Validate nested objects
// recursively with the same serde_json recursion limit as other responses.
#[derive(Default)]
struct Skip;
impl<'de> Fields<'de> for Skip {
    fn field<M: MapAccess<'de>>(&mut self, _: &str, map: &mut M) -> Result<(), M::Error> {
        map.next_value::<Skip>().map(drop)
    }
}
impl<'de> Deserialize<'de> for Skip {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(Skip)
    }
}
impl<'de> Visitor<'de> for Skip {
    type Value = Self;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("well-formed JSON")
    }
    fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self, M::Error> {
        fields(map)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self, A::Error> {
        let mut count = 0;
        while seq.next_element::<Skip>()?.is_some() {
            count += 1;
            if count > LIMIT {
                return Err(A::Error::custom(BAD));
            }
        }
        Ok(self)
    }
    fn visit_bool<E>(self, _: bool) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_str<E>(self, _: &str) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_unit<E>(self) -> Result<Self, E> {
        Ok(self)
    }
}

#[derive(Default)]
struct Row<'a> {
    id: Option<Cow<'a, str>>,
    name: Option<Cow<'a, str>>,
    running: Option<bool>,
}
impl<'de> Fields<'de> for Row<'de> {
    fn field<M: MapAccess<'de>>(&mut self, key: &str, map: &mut M) -> Result<(), M::Error> {
        match key {
            "id" => self.id = Some(identity::<M::Error>(map.next_value()?)?),
            "displayName" => self.name = Some(identity::<M::Error>(map.next_value()?)?),
            "isRunning" => self.running = Some(map.next_value()?),
            _ => return map.next_value::<Skip>().map(drop),
        }
        Ok(())
    }
}

struct Applications {
    empty: bool,
    names: Vec<String>,
}
impl<'de> Deserialize<'de> for Applications {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct List;
        impl<'de> Visitor<'de> for List {
            type Value = Applications;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an application list")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Applications, A::Error> {
                let mut ids = HashSet::with_capacity(128);
                let mut names = Vec::new();
                let mut seen: HashSet<Cow<'de, str>> = HashSet::with_capacity(64);
                while let Some(Object(row)) = seq.next_element::<Object<Row>>()? {
                    let (Some(id), Some(name), Some(running)) = (row.id, row.name, row.running) else {
                        return Err(A::Error::custom(BAD));
                    };
                    if ids.len() == LIMIT || !ids.insert(id) {
                        return Err(A::Error::custom(BAD));
                    }
                    if running && !seen.contains(name.as_ref()) {
                        names.push(name.as_ref().to_owned());
                        seen.insert(name);
                    }
                }
                Ok(Applications {
                    empty: ids.is_empty(),
                    names,
                })
            }
        }
        d.deserialize_seq(List)
    }
}

struct Stops(bool);
impl<'de> Deserialize<'de> for Stops {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct List;
        impl<'de> Visitor<'de> for List {
            type Value = Stops;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a bounded stop list")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Stops, A::Error> {
                let mut count = 0;
                while let Some(reason) = seq.next_element::<Text>()? {
                    identity::<A::Error>(reason)?;
                    count += 1;
                    if count > 128 {
                        return Err(A::Error::custom(BAD));
                    }
                }
                Ok(Stops(count != 0))
            }
        }
        d.deserialize_seq(List)
    }
}

#[derive(Default)]
struct Directory<'a> {
    session: Option<Text<'a>>,
    windows: bool,
    applications: bool,
    rows: Option<Applications>,
    stops: Option<Stops>,
}

impl<'de> Fields<'de> for Directory<'de> {
    fn field<M: MapAccess<'de>>(&mut self, key: &str, map: &mut M) -> Result<(), M::Error> {
        match key {
            "session" => self.session = Some(map.next_value()?),
            "platform" => self.windows = map.next_value::<Text>()?.0 == "windows",
            "kind" => self.applications = map.next_value::<Text>()?.0 == "applications",
            "applications" => self.rows = Some(map.next_value()?),
            "stopReasons" => self.stops = Some(map.next_value()?),
            "scope" | "path" | "installation" | "launchSelector" | "windowTitle" => return Err(M::Error::custom(BAD)),
            _ => return map.next_value::<Skip>().map(drop),
        }
        Ok(())
    }
}

#[derive(Default)]
struct Envelope<'a> {
    version: Option<u64>,
    id: Option<u64>,
    session: Option<Text<'a>>,
    result: Option<Object<Directory<'a>>>,
    notice: bool,
    count: usize,
}
impl<'de> Fields<'de> for Envelope<'de> {
    fn field<M: MapAccess<'de>>(&mut self, key: &str, map: &mut M) -> Result<(), M::Error> {
        self.count += 1;
        match key {
            "version" => self.version = Some(map.next_value()?),
            "id" => self.id = Some(map.next_value()?),
            "session" => self.session = Some(map.next_value()?),
            "result" => self.result = Some(map.next_value()?),
            "error" => return Err(M::Error::custom(BAD)),
            "visualPointer" => {
                self.notice = true;
                map.next_value::<Skip>()?;
            }
            _ => return map.next_value::<Skip>().map(drop),
        }
        Ok(())
    }
}

/// The expected session has already passed the hello token validator.
/// Only a standalone pointer notice may be skipped between responses.
pub(crate) fn decode(raw: &[u8], id: u64, session: &str) -> Result<Option<Vec<String>>, &'static str> {
    let Object(packet): Object<Envelope> = serde_json::from_slice(raw).map_err(|_| BAD)?;
    if packet.notice && packet.count == 1 {
        return Ok(None);
    }
    let Some(Object(result)) = packet.result else {
        return Err(BAD);
    };
    let Some(rows) = result.rows else { return Err(BAD) };
    let Some(Stops(stopped)) = result.stops else {
        return Err(BAD);
    };
    if session.is_empty()
        || packet.notice
        || packet.version != Some(6)
        || packet.id != Some(id)
        || !packet.session.is_some_and(|s| s.0 == session)
        || !result.session.is_some_and(|s| s.0 == session)
        || !result.windows
        || !result.applications
        || (rows.empty && stopped)
    {
        return Err(BAD);
    }
    Ok(Some(rows.names))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROW: &str = r#"{"id":"a","displayName":"Notes","isRunning":true,"path":null,"identifier":null}"#;

    fn envelope(rows: &str) -> String {
        format!(
            r#"{{"version":6,"id":2,"session":"s","result":{{"kind":"applications","session":"s","platform":"windows","applications":[{rows}],"stopReasons":[]}}}}"#
        )
    }

    fn reject(wire: &str) {
        assert_eq!(decode(wire.as_bytes(), 2, "s"), Err(BAD));
    }

    #[test]
    fn checks_both_session_ids_request_number_root_shape_and_error_even_if_null() {
        let wire = envelope(ROW);
        assert_eq!(decode(wire.as_bytes(), 2, "s"), Ok(Some(vec!["Notes".into()])));
        assert_eq!(decode(wire.as_bytes(), 3, "s"), Err(BAD));
        assert_eq!(decode(wire.as_bytes(), 2, "other"), Err(BAD));
        for (before, after) in [
            (r#""version":6"#, r#""version":5"#),
            (r#""version":6,"#, ""),
            (r#""id":2"#, r#""id":2.0"#),
            (r#""id":2,"#, ""),
            (r#""session":"s""#, r#""session":"x""#),
            (r#""session":"s","platform""#, r#""session":"x","platform""#),
            (r#""session":"s","platform""#, r#""platform""#),
            ("{", r#"{"error":null,"#),
            ("{", r#"{"visualPointer":{},"#),
            ("{", r#"{"id":1,"#),
            (
                r#""kind":"applications""#,
                r#""kind":"applications","ki\u006ed":"applications""#,
            ),
        ] {
            reject(&wire.replacen(before, after, 1));
        }
        reject(&format!("[{wire}]"));
        reject(&format!("{wire}{wire}"));
        reject(r#"{"version":6,"id":2,"session":"s","result":[]}"#);
        assert_eq!(decode(br#"{"visualPointer":{"position":[1,2]}}"#, 2, "s"), Ok(None));
        reject(r#"{"visualPointer":{"x":0,"x":1}}"#);
    }

    #[test]
    fn optional_fields_preserve_duplicate_checks_and_no_metadata_is_returned() {
        let row = ROW.replacen('{', r#"{"other":{"inner":[{"id":"hi","tags":[false,7,-1,0.2]}]},"#, 1);
        assert_eq!(
            decode(envelope(&row).as_bytes(), 2, "s"),
            Ok(Some(vec!["Notes".into()]))
        );
        for extra in [
            r#""id":"shadow""#,
            r#""display\u004eame":"shadow""#,
            r#""isRunning":false"#,
            r#""path":"elsewhere""#,
            r#""windowSummary":{"titles":[],"titles":[]}"#,
            r#""unknown":[{"x":0,"\u0078":1}]"#,
            r#""unknown":1,"unknown":2"#,
        ] {
            reject(&envelope(&ROW.replacen('{', &format!("{{{extra},"), 1)));
        }
        reject(&envelope(&format!("{ROW},{ROW}")));
        reject(&envelope(r#"["a","Notes",true]"#));
        reject(&envelope(&ROW.replace("Notes", &"ก".repeat(1366))));
        reject(&envelope(&ROW.replace("Notes", &r#"\u0041"#.repeat(LIMIT + 1))));
    }

    #[test]
    fn catalogues_and_stop_lists_are_bounded() {
        let wire = envelope(ROW);
        let reasons = |n| wire.replace("[]", &serde_json::to_string(&vec!["reason"; n]).unwrap());
        assert!(decode(reasons(128).as_bytes(), 2, "s").is_ok());
        reject(&reasons(129));
        reject(&wire.replace("[]", "[null]"));
        reject(&envelope("").replace("[]}", r#"["incomplete"]}"#));
        let mut rows = (0..LIMIT)
            .map(|i| ROW.replace(r#""a""#, &format!(r#""{i}""#)))
            .collect::<Vec<_>>()
            .join(",");
        assert_eq!(
            decode(envelope(&rows).as_bytes(), 2, "s"),
            Ok(Some(vec!["Notes".into()]))
        );
        rows.push(',');
        rows.push_str(ROW);
        reject(&envelope(&rows));
    }
}
