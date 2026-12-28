// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Contracts/Wire.cs, Sources/Runtime/Driver.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! Protocol 6 on the wire: strict requests in, one reply line per request out.
//! Everything read here is untrusted.
use serde_json::{json, Map, Value};
use std::time::Duration;

pub(crate) type Result<T> = std::result::Result<T, Failure>;

pub(crate) const VERSION: u64 = 6;
/// The client sends at most 32 KiB in one line.
pub(crate) const MAX_REQUEST: usize = 64 * 1024;
/// The client refuses a longer reply line. The newline counts.
pub(crate) const MAX_REPLY: usize = 12 * 1024 * 1024;
pub(crate) const MAX_TIMEOUT_MS: u64 = 120_000;
/// Integers above this lose their value in other JSON readers.
const MAX_ID: u64 = 9_007_199_254_740_991;

/// The error codes of the C# driver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Code {
    Busy,
    Cancelled,
    DeadlineExceeded,
    DesktopUnavailable,
    ExecutionFailed,
    ExecutionUnknown,
    InProgress,
    InputUnavailable,
    InvalidRequest,
    ObservationIncomplete,
    ObservationUnavailable,
    PermissionRequired,
    RequestConflict,
    RequestExpired,
    SessionMismatch,
    SnapshotExpired,
    StaleTarget,
    UnsupportedOperation,
    VersionMismatch,
}

impl Code {
    pub(crate) const fn text(self) -> &'static str {
        match self {
            Self::Busy => "busy",
            Self::Cancelled => "cancelled",
            Self::DeadlineExceeded => "deadline_exceeded",
            Self::DesktopUnavailable => "desktop_unavailable",
            Self::ExecutionFailed => "execution_failed",
            Self::ExecutionUnknown => "execution_unknown",
            Self::InProgress => "in_progress",
            Self::InputUnavailable => "input_unavailable",
            Self::InvalidRequest => "invalid_request",
            Self::ObservationIncomplete => "observation_incomplete",
            Self::ObservationUnavailable => "observation_unavailable",
            Self::PermissionRequired => "permission_required",
            Self::RequestConflict => "request_conflict",
            Self::RequestExpired => "request_expired",
            Self::SessionMismatch => "session_mismatch",
            Self::SnapshotExpired => "snapshot_expired",
            Self::StaleTarget => "stale_target",
            Self::UnsupportedOperation => "unsupported_operation",
            Self::VersionMismatch => "version_mismatch",
        }
    }
}

/// What a request may have done to the desktop before it failed. Ordered:
/// a later step can only raise it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Effect {
    None,
    Possible,
    Partial,
}

impl Effect {
    const fn text(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Possible => "possible",
            Self::Partial => "partial",
        }
    }
}

/// The detail is fixed text on purpose. A caption, a path, typed text or a
/// Windows message can then never leave through an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Failure {
    pub(crate) code: Code,
    pub(crate) detail: &'static str,
    pub(crate) effect: Effect,
}

impl Failure {
    pub(crate) const fn new(code: Code, detail: &'static str) -> Self {
        Self {
            code,
            detail,
            effect: Effect::None,
        }
    }

    pub(crate) const fn invalid(detail: &'static str) -> Self {
        Self::new(Code::InvalidRequest, detail)
    }

    pub(crate) const fn stale(detail: &'static str) -> Self {
        Self::new(Code::StaleTarget, detail)
    }

    pub(crate) const fn unsupported(detail: &'static str) -> Self {
        Self::new(Code::UnsupportedOperation, detail)
    }

    /// Cancel and deadline end the open operation. Other refusals do not.
    pub(crate) const fn stops(&self) -> bool {
        matches!(self.code, Code::Cancelled | Code::DeadlineExceeded)
    }

    /// Never lowers an effect that is already known.
    pub(crate) fn with_effect(mut self, effect: Effect) -> Self {
        self.effect = self.effect.max(effect);
        self
    }

    fn json(self) -> Value {
        json!({"code": self.code.text(), "target": "request", "effect": self.effect.text(), "detail": self.detail,
            "next": "observe current state before continuing; never automatically replay uncertain input"})
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Method {
    Begin,
    Inspect,
    Capture,
    Execute,
    Finish,
    /// Not in the C# driver. `hello` announces it.
    Elements,
}

impl Method {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "begin" => Self::Begin,
            "inspect" => Self::Inspect,
            "capture" => Self::Capture,
            "execute" => Self::Execute,
            "finish" => Self::Finish,
            "elements" => Self::Elements,
            _ => return None,
        })
    }
}

/// Keeps the parameters out of `Debug` output: they may hold typed text.
pub(crate) struct Call {
    pub(crate) id: u64,
    pub(crate) session: String,
    pub(crate) method: Method,
    pub(crate) params: Value,
    pub(crate) timeout: Duration,
    /// Tells a repeated request from a changed one without keeping its text.
    pub(crate) digest: [u8; 32],
}

/// What `hello` asks for. It holds until the process ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Permits {
    /// Input with the desktop's own mouse and keyboard.
    pub(crate) global_input: bool,
    /// Pictures are the only evidence: no list of controls, no action on a
    /// control and no input to a covered window.
    pub(crate) pixels_only: bool,
}

pub(crate) enum Frame {
    Hello(Permits),
    Cancel { session: String, id: u64 },
    Call(Call),
}

/// A line without a usable id cannot be answered, so it ends the stream.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    Stream,
    Reply(u64, Failure),
}

pub(crate) fn parse(line: &[u8]) -> std::result::Result<Frame, Refused> {
    let frame = crate::mcp_native::parse_json(line).ok_or(Refused::Stream)?;
    let object = frame.as_object().ok_or(Refused::Stream)?;
    if object.contains_key("cancel") {
        return cancellation(&frame).map_err(|_| Refused::Stream);
    }
    let id = object
        .get("id")
        .and_then(Value::as_u64)
        .filter(|id| *id <= MAX_ID)
        .ok_or(Refused::Stream)?;
    request(&frame, id).map_err(|failure| Refused::Reply(id, failure))
}

fn cancellation(frame: &Value) -> Result<Frame> {
    let map = fields(frame, &["version", "session", "cancel"], &[])?;
    integer(map, "version", VERSION, VERSION)?;
    Ok(Frame::Cancel {
        session: text(map, "session")?.to_owned(),
        id: integer(map, "cancel", 1, MAX_ID)?,
    })
}

fn request(frame: &Value, id: u64) -> Result<Frame> {
    if frame["version"].as_u64() != Some(VERSION) {
        return Err(Failure::new(
            Code::VersionMismatch,
            "this Windows driver requires protocol 6",
        ));
    }
    if id == 0 {
        let map = fields(frame, &["version", "id", "method", "params"], &[])?;
        if text(map, "method")? != "hello" {
            return Err(Failure::invalid("id zero is reserved for hello"));
        }
        let options = fields(&map["params"], &["globalInputAllowed"], &["pixelsOnly"])?;
        return Ok(Frame::Hello(Permits {
            global_input: flag(options, "globalInputAllowed")?,
            pixels_only: options.contains_key("pixelsOnly") && flag(options, "pixelsOnly")?,
        }));
    }
    let map = fields(
        frame,
        &["version", "session", "id", "method", "params", "timeoutMs"],
        &[],
    )?;
    let session = text(map, "session")?.to_owned();
    let method =
        Method::parse(text(map, "method")?).ok_or(Failure::invalid("this method is not supported by protocol 6"))?;
    if !map["params"].is_object() {
        return Err(Failure::invalid("expected an object"));
    }
    let timeout = integer(map, "timeoutMs", 1, MAX_TIMEOUT_MS)?;
    let mut digest = [0; 32];
    let content = serde_json::to_vec(frame).map_err(|_| Failure::invalid("unreadable request"))?;
    digest.copy_from_slice(ring::digest::digest(&ring::digest::SHA256, &content).as_ref());
    Ok(Frame::Call(Call {
        id,
        session,
        method,
        params: map["params"].clone(),
        timeout: Duration::from_millis(timeout),
        digest,
    }))
}

/// Every required name present, nothing unknown.
pub(crate) fn fields<'a>(value: &'a Value, required: &[&str], optional: &[&str]) -> Result<&'a Map<String, Value>> {
    let map = value.as_object().ok_or(Failure::invalid("expected an object"))?;
    let known = |key: &String| required.contains(&key.as_str()) || optional.contains(&key.as_str());
    if required.iter().any(|key| !map.contains_key(*key)) || !map.keys().all(known) {
        return Err(Failure::invalid("invalid object fields"));
    }
    Ok(map)
}

/// A string that is not blank.
pub(crate) fn text<'a>(map: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    map.get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .ok_or(Failure::invalid("a required text field is missing or blank"))
}

pub(crate) fn flag(map: &Map<String, Value>, key: &str) -> Result<bool> {
    map.get(key)
        .and_then(Value::as_bool)
        .ok_or(Failure::invalid("a required flag is missing or not a boolean"))
}

/// Bounds are inclusive. A fraction, a sign or a text is refused.
pub(crate) fn integer(map: &Map<String, Value>, key: &str, min: u64, max: u64) -> Result<u64> {
    map.get(key)
        .and_then(Value::as_u64)
        .filter(|n| (min..=max).contains(n))
        .ok_or(Failure::invalid("a required number is missing or out of range"))
}

/// Bounds are inclusive. JSON has no infinity or NaN, but keep the check.
pub(crate) fn number(map: &Map<String, Value>, key: &str, min: f64, max: f64) -> Result<f64> {
    map.get(key)
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite() && (min..=max).contains(n))
        .ok_or(Failure::invalid("a required number is missing or out of range"))
}

/// An unguessable name for something this session handed out. It says nothing
/// about the window, process or title behind it.
pub(crate) fn token(kind: &str) -> Result<String> {
    use std::fmt::Write;
    let mut bits = [0; 16];
    getrandom::fill(&mut bits).map_err(|_| Failure::new(Code::ExecutionFailed, "no random numbers are available"))?;
    let mut name = String::with_capacity(kind.len() + 33);
    name.push_str(kind);
    name.push(':');
    for byte in bits {
        let _ = write!(name, "{byte:02x}");
    }
    Ok(name)
}

/// One reply line, newline included.
pub(crate) fn reply(session: &str, id: u64, outcome: Result<Value>) -> Vec<u8> {
    let line = |key: &str, body: Value| {
        let mut line = Vec::new();
        let frame = json!({"version": VERSION, "session": session, "id": id, key: body});
        serde_json::to_writer(&mut line, &frame).ok()?;
        line.push(b'\n');
        (line.len() <= MAX_REPLY).then_some(line)
    };
    let failure = match outcome {
        Ok(result) => match line("result", result) {
            Some(line) => return line,
            None => Failure::new(Code::ExecutionFailed, "the reply exceeds the frame limit"),
        },
        Err(failure) => failure,
    };
    line("error", failure.json()).unwrap_or_default()
}

/// How much of the requested input Windows accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dispatch {
    /// Nothing was accepted.
    NotDispatched,
    /// Some events were accepted, the sequence is not complete.
    Partial,
    /// Every requested event was accepted. Says nothing about its effect.
    Dispatched,
    /// A call was entered and gave no usable answer.
    Unknown,
}

impl Dispatch {
    const fn text(self) -> &'static str {
        match self {
            Self::NotDispatched => "notDispatched",
            Self::Partial => "partial",
            Self::Dispatched => "dispatched",
            Self::Unknown => "unknown",
        }
    }
}

/// What an `execute` really did. The session adds the target.
pub(crate) struct Receipt {
    pub(crate) dispatch: Dispatch,
    /// Nothing of ours is still held or attached. `false` retires the driver.
    pub(crate) clean: bool,
    /// Set whenever the client must not treat the input as confirmed.
    pub(crate) error: Option<Failure>,
    /// Further reply fields such as `click` or `impact`. The four fields the
    /// client uses to confirm input cannot be replaced from here.
    pub(crate) extra: Map<String, Value>,
}

impl Receipt {
    pub(crate) fn into_value(self, target: &Value) -> Value {
        let mut reply = json!({
            "context": null, "retryReason": null, "confirmation": "unavailable", "preparation": [],
            "detail": "The input was handed to Windows. Its effect was not verified.",
        });
        if let Some(map) = reply.as_object_mut() {
            map.extend(self.extra);
        }
        if let Some(failure) = self.error {
            reply["detail"] = failure.detail.into();
        }
        reply["errorCode"] = self.error.map_or(Value::Null, |failure| failure.code.text().into());
        reply["target"] = target.clone();
        reply["dispatch"] = self.dispatch.text().into();
        reply["cleanup"] = if self.clean { "complete" } else { "failed" }.into();
        reply
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(frame: &Value) -> std::result::Result<Call, Refused> {
        match parse(frame.to_string().as_bytes())? {
            Frame::Call(call) => Ok(call),
            _ => panic!("not a call"),
        }
    }

    fn sample() -> Value {
        json!({"version":6,"session":"s","id":4,"method":"finish","params":{"operation":"o"},"timeoutMs":1000})
    }

    #[test]
    fn a_request_has_exactly_its_six_fields() {
        let parsed = call(&sample()).unwrap_or_else(|_| panic!());
        assert_eq!((parsed.id, parsed.method), (4, Method::Finish));
        assert_eq!(parsed.session, "s");
        assert_eq!(parsed.timeout, Duration::from_secs(1));
        assert_eq!(parsed.params, json!({"operation":"o"}));
        for key in ["session", "method", "params", "timeoutMs"] {
            let mut frame = sample();
            frame.as_object_mut().unwrap().remove(key);
            assert!(
                matches!(call(&frame), Err(Refused::Reply(4, f)) if f.code == Code::InvalidRequest),
                "{key}"
            );
        }
        for (key, value) in [
            ("extra", json!(1)),
            ("timeoutMs", json!(0)),
            ("timeoutMs", json!(120_001)),
            ("timeoutMs", json!(1.5)),
            ("timeoutMs", json!("6000")),
            ("params", json!([])),
            ("params", Value::Null),
            ("method", json!("launch")),
            ("method", json!(" ")),
            ("session", json!("")),
        ] {
            let mut frame = sample();
            frame[key] = value;
            assert!(matches!(call(&frame), Err(Refused::Reply(4, _))), "{key}");
        }
    }

    #[test]
    fn a_line_without_a_usable_id_ends_the_stream() {
        let duplicate = br#"{"version":6,"session":"s","id":4,"id":5,"method":"finish","params":{},"timeoutMs":1}"#;
        let nested =
            br#"{"version":6,"id":0,"method":"hello","params":{"globalInputAllowed":false,"globalInputAllowed":true}}"#;
        for line in [
            &b""[..],
            b"\r",
            b"null",
            b"[]",
            b"{}",
            b"{\"version\":6}",
            b"\xef\xbb\xbf{}",
            b"\xff",
            duplicate,
            nested,
            br#"{"version":6,"id":-1}"#,
            br#"{"version":6,"id":1.0}"#,
            br#"{"version":6,"id":9007199254740992}"#,
            br#"{"version":6,"session":"s","cancel":0}"#,
            br#"{"version":5,"session":"s","cancel":1}"#,
            br#"{"version":6,"session":"s","cancel":1,"id":1}"#,
            br#"{"version":6,"cancel":1}"#,
        ] {
            assert!(
                matches!(parse(line), Err(Refused::Stream)),
                "{}",
                String::from_utf8_lossy(line)
            );
        }
        let deep = format!("{}{}", "[".repeat(4000), "]".repeat(4000));
        assert!(matches!(parse(deep.as_bytes()), Err(Refused::Stream)));
        assert!(matches!(
            parse(br#"{"version":6,"session":"s","cancel":7}"#),
            Ok(Frame::Cancel { id: 7, .. })
        ));
    }

    #[test]
    fn only_a_strict_hello_may_use_id_zero_and_only_protocol_six_is_spoken() {
        let hello = |params: Value| json!({"version":6,"id":0,"method":"hello","params":params}).to_string();
        for allowed in [true, false] {
            let line = hello(json!({"globalInputAllowed":allowed}));
            let frame = parse(line.as_bytes()).unwrap_or_else(|_| panic!());
            assert!(matches!(frame, Frame::Hello(p) if p == Permits { global_input: allowed, pixels_only: false }));
            for only in [true, false] {
                let line = hello(json!({"globalInputAllowed":allowed,"pixelsOnly":only}));
                let frame = parse(line.as_bytes()).unwrap_or_else(|_| panic!());
                assert!(matches!(frame, Frame::Hello(p) if p == Permits { global_input: allowed, pixels_only: only }));
            }
        }
        for params in [
            json!({}),
            json!({"globalInputAllowed":1}),
            json!({"globalInputAllowed":"true"}),
            json!({"globalInputAllowed":true,"extra":1}),
            json!({"globalInputAllowed":true,"pixelsOnly":null}),
            json!({"globalInputAllowed":true,"pixelsOnly":"true"}),
            json!({"pixelsOnly":true}),
        ] {
            let refused = parse(hello(params).as_bytes());
            assert!(matches!(refused, Err(Refused::Reply(0, f)) if f.code == Code::InvalidRequest));
        }
        for (frame, code) in [
            (
                json!({"version":6,"id":0,"method":"begin","params":{}}),
                Code::InvalidRequest,
            ),
            (json!({"version":7,"id":3}), Code::VersionMismatch),
            (json!({"id":3}), Code::VersionMismatch),
        ] {
            assert!(matches!(parse(frame.to_string().as_bytes()), Err(Refused::Reply(_, f)) if f.code == code));
        }
    }

    #[test]
    fn a_digest_follows_the_content_and_not_the_spelling() {
        let first = call(&sample()).unwrap_or_else(|_| panic!()).digest;
        let spaced = br#"{ "id":4, "version":6, "params":{"operation":"o"}, "session":"s", "timeoutMs":1000, "method":"finish"}"#;
        let Ok(Frame::Call(same)) = parse(spaced) else { panic!() };
        assert_eq!(same.digest, first);
        let mut other = sample();
        other["params"]["operation"] = json!("p");
        assert_ne!(call(&other).unwrap_or_else(|_| panic!()).digest, first);
    }

    #[test]
    fn replies_are_single_lines_the_client_can_match() {
        let line = reply("s", 9, Ok(json!({"text":"a\nb"})));
        assert_eq!(line.iter().filter(|b| **b == b'\n').count(), 1);
        assert_eq!(line.last(), Some(&b'\n'));
        let frame: Value = serde_json::from_slice(&line).unwrap();
        assert_eq!(
            frame,
            json!({"version":6,"session":"s","id":9,"result":{"text":"a\nb"}})
        );
        let failed = reply("s", 9, Err(Failure::stale("gone").with_effect(Effect::Possible)));
        let frame: Value = serde_json::from_slice(&failed).unwrap();
        assert!(frame.get("result").is_none());
        assert_eq!(frame["error"]["code"], "stale_target");
        assert_eq!(frame["error"]["effect"], "possible");
        let oversized = reply("s", 9, Ok(json!("x".repeat(MAX_REPLY))));
        assert!(oversized.len() < 1024);
        let frame: Value = serde_json::from_slice(&oversized).unwrap();
        assert_eq!(frame["error"]["code"], "execution_failed");
    }

    #[test]
    fn an_effect_is_never_lowered() {
        let failure = Failure::stale("x").with_effect(Effect::Partial);
        assert_eq!(failure.with_effect(Effect::None).effect, Effect::Partial);
        assert!(Effect::None < Effect::Possible && Effect::Possible < Effect::Partial);
    }

    #[test]
    fn a_receipt_cannot_confirm_more_than_was_measured() {
        let target = json!({"session":"s","global":true});
        let mut extra = Map::new();
        for (key, value) in [
            ("errorCode", Value::Null),
            ("dispatch", json!("dispatched")),
            ("cleanup", json!("complete")),
            ("target", json!("other")),
            ("impact", json!({"coverage":"complete"})),
        ] {
            extra.insert(key.into(), value);
        }
        let refused = Receipt {
            dispatch: Dispatch::Partial,
            clean: false,
            error: Some(Failure::new(Code::Cancelled, "stopped")),
            extra,
        }
        .into_value(&target);
        assert_eq!(refused["errorCode"], "cancelled");
        assert_eq!(refused["detail"], "stopped");
        assert_eq!(refused["dispatch"], "partial");
        assert_eq!(refused["cleanup"], "failed");
        assert_eq!(refused["target"], target);
        assert_eq!(refused["impact"]["coverage"], "complete");
        let done = Receipt {
            dispatch: Dispatch::Dispatched,
            clean: true,
            error: None,
            extra: Map::new(),
        }
        .into_value(&target);
        assert!(done["errorCode"].is_null() && done.get("click").is_none());
    }

    #[test]
    fn tokens_differ_and_name_only_their_kind() {
        let first = token("window").unwrap();
        assert_ne!(first, token("window").unwrap());
        let (kind, bits) = first.split_once(':').unwrap();
        assert_eq!((kind, bits.len()), ("window", 32));
        assert!(bits.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}
