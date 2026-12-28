// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Contracts/NativeBinding.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! What a request names: nothing, one bound window, or the desktop's input.
use crate::desktop_driver::wire::{fields, flag, text, Failure, Result};
use serde_json::{json, Value};

/// The tokens of one window from one directory reply, and optionally the
/// picture a point belongs to. Tokens only: use `Windows::resolve` for a window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Binding {
    pub(crate) session: String,
    pub(crate) instance: String,
    pub(crate) root: String,
    pub(crate) surface: String,
    pub(crate) capture: Option<String>,
}

impl Binding {
    /// The same six fields the client sent.
    pub(crate) fn value(&self) -> Value {
        json!({"session": self.session, "instance": self.instance, "rootWindow": self.root,
            "surface": self.surface, "node": null, "capture": self.capture})
    }

    /// The binding a click on this picture must name.
    #[allow(dead_code, reason = "used by the capture part")]
    pub(crate) fn with_capture(&self, id: &str) -> Self {
        Self {
            capture: Some(id.to_owned()),
            ..self.clone()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    /// All five fields null: a directory query.
    Directory,
    Window(Binding),
    /// The cursor and keyboard of the desktop. Needs its own permission.
    Global,
}

const KEYS: [&str; 6] = ["session", "instance", "rootWindow", "surface", "node", "capture"];

impl Target {
    pub(crate) fn parse(value: &Value, session: &str) -> Result<Self> {
        if value.get("global").is_some() {
            let map = fields(value, &["session", "global"], &[])?;
            if !flag(map, "global")? {
                return Err(Failure::invalid("global input requires the global session scope"));
            }
            return match text(map, "session")? == session {
                true => Ok(Self::Global),
                false => Err(Failure::stale("global input belongs to another native session")),
            };
        }
        let map = fields(value, &KEYS, &[])?;
        if text(map, "session")? != session {
            return Err(Failure::stale("target belongs to another native session"));
        }
        let token = |key: &str| match &map[key] {
            Value::Null => Ok(None),
            Value::String(token) if !token.trim().is_empty() && token.len() <= 256 => Ok(Some(token.clone())),
            _ => Err(Failure::invalid("a binding token must be null or short text")),
        };
        if token("node")?.is_some() {
            return Err(Failure::unsupported("this driver has no element targets"));
        }
        let window = [token("instance")?, token("rootWindow")?, token("surface")?];
        match (window, token("capture")?) {
            ([None, None, None], None) => Ok(Self::Directory),
            ([Some(instance), Some(root), Some(surface)], capture) => Ok(Self::Window(Binding {
                session: session.to_owned(),
                instance,
                root,
                surface,
                capture,
            })),
            _ => Err(Failure::invalid("native binding has an incomplete window scope")),
        }
    }

    #[cfg(test)]
    pub(crate) fn value(&self, session: &str) -> Value {
        match self {
            Self::Directory => json!({"session": session, "instance": null, "rootWindow": null,
                "surface": null, "node": null, "capture": null}),
            Self::Window(binding) => binding.value(),
            Self::Global => json!({"session": session, "global": true}),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{super::super::wire::Code, *};

    #[test]
    fn a_target_round_trips_exactly() {
        for value in [
            json!({"session":"s","instance":null,"rootWindow":null,"surface":null,"node":null,"capture":null}),
            json!({"session":"s","instance":"i","rootWindow":"r","surface":"p","node":null,"capture":null}),
            json!({"session":"s","instance":"i","rootWindow":"r","surface":"p","node":null,"capture":"c"}),
            json!({"session":"s","global":true}),
        ] {
            assert_eq!(Target::parse(&value, "s").unwrap().value("s"), value);
            assert_eq!(Target::parse(&value, "other").unwrap_err().code, Code::StaleTarget);
        }
    }

    #[test]
    fn a_partial_or_foreign_scope_is_refused() {
        let bound = json!({"session":"s","instance":"i","rootWindow":"r","surface":"p","node":null,"capture":null});
        for (key, value, code) in [
            ("instance", Value::Null, Code::InvalidRequest),
            ("rootWindow", Value::Null, Code::InvalidRequest),
            ("surface", Value::Null, Code::InvalidRequest),
            ("surface", json!(" "), Code::InvalidRequest),
            ("surface", json!(1), Code::InvalidRequest),
            ("surface", json!("x".repeat(257)), Code::InvalidRequest),
            ("node", json!("n"), Code::UnsupportedOperation),
            ("application", json!("a"), Code::InvalidRequest),
            ("global", json!(true), Code::InvalidRequest),
            ("session", Value::Null, Code::InvalidRequest),
        ] {
            let mut target = bound.clone();
            target[key] = value;
            assert_eq!(Target::parse(&target, "s").unwrap_err().code, code, "{key}");
        }
        let mut short = bound;
        short.as_object_mut().unwrap().remove("capture");
        assert!(Target::parse(&short, "s").is_err());
        let picture = json!({"session":"s","instance":null,"rootWindow":null,"surface":null,"node":null,"capture":"c"});
        assert!(Target::parse(&picture, "s").is_err());
        for global in [
            json!({"session":"s","global":false}),
            json!({"session":"s","global":true,"node":null}),
        ] {
            assert!(Target::parse(&global, "s").is_err());
        }
    }
}
