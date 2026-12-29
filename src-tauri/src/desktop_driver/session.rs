// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Runtime/NativeRuntime.cs, Sources/Runtime/NativeWriteOperation.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! One session: at most one open operation, which allows either reads or one
//! approved input. What a request may do is decided here. The areas below do
//! the work and check the window, the point and the desktop themselves.
use super::{
    capture::{self, digest, display::Screens, registry::Captures, Want},
    directed,
    directory::{
        self,
        binding::{Binding, Target},
        context::input_context,
    },
    elements, input,
    request::{LastInput, Request},
    screen::{Desktop, Lease},
    serve::Runtime,
    wire::{self, fields, flag, integer, text, Code, Failure, Method, Receipt, Result},
};
use crate::accessibility::Door;
use serde_json::{json, Map, Value};
use std::{collections::VecDeque, rc::Rc, time::Instant};

/// Everything the areas share. It stays on the thread that runs requests.
pub(crate) struct Context {
    /// Every window the session knows. `resolve` turns a binding into one.
    pub(crate) windows: directory::Windows,
    /// The pictures a click may refer to.
    pub(crate) captures: Captures,
    /// The same for pictures of a whole display.
    pub(crate) screens: Screens,
    /// Every accepted input is noted here, whatever its route.
    pub(crate) last_input: LastInput,
    pub(crate) desktop: Rc<dyn Desktop>,
    pub(crate) capture: capture::State,
    pub(crate) input: input::State,
    pub(crate) directed: directed::State,
    pub(crate) elements: elements::State,
    /// Closed in a session that sees pixels only.
    pub(crate) door: Door,
    /// The thread that listens to Windows. `None` in tests without a desktop.
    #[cfg(windows)]
    pub(crate) observer: Option<std::sync::Arc<super::observer::Observer>>,
}

impl Context {
    pub(crate) fn new(windows: directory::Windows, desktop: Rc<dyn Desktop>) -> Self {
        Self {
            windows,
            captures: Captures::default(),
            screens: Screens::default(),
            last_input: LastInput::default(),
            desktop,
            capture: capture::State::default(),
            input: input::State::default(),
            directed: directed::State::default(),
            elements: elements::State::default(),
            door: Door::Open,
            #[cfg(windows)]
            observer: None,
        }
    }
}

/// One approved input, prepared by the `begin` of `input`, `directed` or
/// `elements`.
///
/// `execute` runs at most once. Whatever it presses it also releases before it
/// returns, on every path. Drop must release whatever is still held, because
/// a panic, an expired operation and a lost client end here without `finish`.
pub(crate) trait WriteOperation {
    /// Directed input only: finds the recipient without sending anything.
    /// `Ok` promises that the window is the right one, the point lies in it
    /// and nothing blocks it. The session writes the reply.
    fn inspect(&mut self, _cx: &mut Context, _request: &Request) -> Result<()> {
        Err(Failure::unsupported("this operation has nothing to inspect"))
    }

    /// `Err` is for refusals and for a stop. An outcome that is uncertain or
    /// incomplete can also be a `Receipt` with `error` set. After either the
    /// session ends the operation. The client replays nothing.
    fn execute(&mut self, cx: &mut Context, request: &Request) -> Result<Receipt>;

    /// Releases everything. `false`: something may still be held or attached.
    /// The session then accepts no further work and the client kills it.
    fn finish(self: Box<Self>, cx: &mut Context) -> bool;
}

struct Write {
    // Dropped in this order: input is released before another driver may start.
    area: Box<dyn WriteOperation>,
    lease: Box<dyn Lease>,
    click: bool,
    /// The only primitive `execute` may name.
    primitive: Option<String>,
    executed: bool,
}

struct Operation {
    id: String,
    target: Target,
    /// Nothing the operation does may outlast its `begin` request's time.
    deadline: Instant,
    write: Option<Write>,
}

/// How many ended operations still get an answer to a late `finish`.
const REMEMBERED: usize = 8;

pub(super) struct Session {
    id: String,
    global_input: bool,
    cx: Context,
    open: Option<Operation>,
    ended: VecDeque<(String, bool)>,
    /// Something may still be held. Only a new process is clean again.
    retired: bool,
}

/// What `begin` asks for, checked as far as the text goes.
enum Intent {
    Read,
    Global(String),
    Directed { binding: Binding, kind: String },
    Element(Binding),
}

const PIXELS: Failure = Failure::new(
    Code::PermissionRequired,
    "this session was opened for visible pixels only",
);

const RETIRED: Failure = Failure::new(
    Code::ExecutionUnknown,
    "an earlier input was not cleaned up; this driver accepts no further work",
);

impl Session {
    /// For tests that change what the session knows.
    #[cfg(test)]
    pub(super) fn context(&mut self) -> &mut Context {
        &mut self.cx
    }

    pub(super) fn new(id: String, global_input: bool, cx: Context) -> Self {
        Self {
            id,
            global_input,
            cx,
            open: None,
            ended: VecDeque::new(),
            retired: false,
        }
    }

    fn intent(&self, params: &Map<String, Value>, target: &Target) -> Result<Intent> {
        let intent = &params["intent"];
        let extra = ["clickContract", "dispatchEvidence"].map(|key| params.get(key).map(|value| value.as_str()));
        match text(params, "mode")? {
            "read" => {
                let bound = matches!(target, Target::Window(binding) if binding.capture.is_none());
                if !(bound || *target == Target::Directory) || extra != [None, None] {
                    return Err(Failure::invalid("a read names a window or nothing"));
                }
                if *intent != json!({"kind": "read", "parameters": {}}) {
                    return Err(Failure::invalid("a read operation has no other intent"));
                }
                Ok(Intent::Read)
            }
            "write" => match target {
                Target::Global => {
                    let map = fields(intent, &["kind", "globalInput", "parameters"], &[])?;
                    if !flag(map, "globalInput")? || extra != [None, None] {
                        return Err(Failure::invalid("desktop input needs the global intent alone"));
                    }
                    if !self.global_input {
                        return Err(Failure::new(
                            Code::PermissionRequired,
                            "this session was opened without desktop input",
                        ));
                    }
                    kind(map, &["click", "scroll", "drag", "insert", "key"]).map(Intent::Global)
                }
                // Both ways reach a control without showing it in front.
                Target::Window(_) if self.cx.door.closed() => Err(PIXELS),
                Target::Window(binding) if binding.capture.is_some() => {
                    let kind = kind(
                        fields(intent, &["kind", "parameters"], &[])?,
                        &["click", "scroll", "drag"],
                    )?;
                    let contract = (kind == "click").then_some(Some(CLICK_CONTRACT));
                    if extra != [contract, Some(Some(EVIDENCE))] {
                        return Err(Failure::invalid("window input needs its negotiated contracts"));
                    }
                    Ok(Intent::Directed {
                        binding: binding.clone(),
                        kind,
                    })
                }
                // An element is named by its list, not by a point in a picture.
                Target::Window(binding) if intent["kind"] == elements::KIND => {
                    fields(intent, &["kind", "parameters"], &[])?;
                    match extra {
                        [None, None] => Ok(Intent::Element(binding.clone())),
                        _ => Err(Failure::invalid("an element action has no pointer contracts")),
                    }
                }
                _ => Err(Failure::invalid("input needs the picture its point was taken from")),
            },
            _ => Err(Failure::invalid("the mode must be read or write")),
        }
    }

    fn begin(&mut self, params: &Value, request: &Request) -> Result<Value> {
        let optional = ["clickContract", "dispatchEvidence"];
        let map = fields(params, &["mode", "target", "intent"], &optional)?;
        let target = Target::parse(&map["target"], &self.id)?;
        let intent = self.intent(map, &target)?;
        if self.open.is_some() {
            return Err(Failure::new(Code::Busy, "another operation is open"));
        }
        let write = match &intent {
            Intent::Read => {
                if let Target::Window(binding) = &target {
                    self.cx.windows.resolve(binding)?;
                }
                None
            }
            _ => Some(self.prepare(&intent, &map["intent"]["parameters"], request)?),
        };
        let operation = Operation {
            id: wire::token("operation")?,
            target,
            deadline: request.deadline(),
            write,
        };
        let mut reply = json!({"operation": operation.id, "target": map["target"],
            "remainingMs": request.remaining().as_millis().max(1) as u64});
        for key in optional {
            if let Some(value) = map.get(key) {
                reply[key] = value.clone();
            }
        }
        self.open = Some(operation);
        Ok(reply)
    }

    fn prepare(&mut self, intent: &Intent, parameters: &Value, request: &Request) -> Result<Write> {
        let parameters = parameters
            .as_object()
            .ok_or(Failure::invalid("the intent's parameters must be an object"))?;
        // First: waiting for another driver must not age the checks below.
        let mut lease = self.cx.desktop.lease(request)?;
        let area = match intent {
            Intent::Global(kind) => input::begin(&mut self.cx, kind, parameters, request),
            Intent::Directed { binding, kind } => self
                .cx
                .windows
                .resolve(binding)
                .and_then(|_| directed::begin(&mut self.cx, binding, kind, parameters, request)),
            Intent::Element(binding) => elements::begin(&mut self.cx, binding, parameters, request),
            Intent::Read => Err(Failure::invalid("a read has nothing to prepare")),
        };
        match area {
            Ok(area) => Ok(Write {
                area,
                lease,
                click: matches!(intent, Intent::Directed { kind, .. } if kind == "click"),
                primitive: match intent {
                    Intent::Global(_) => Some("global".to_owned()),
                    Intent::Element(_) => Some(elements::PRIMITIVE.to_owned()),
                    _ => None,
                },
                executed: false,
            }),
            Err(failure) => {
                self.retired |= !lease.release();
                Err(failure)
            }
        }
    }

    /// The open operation with this id and target, and the time both leave.
    fn enter(&mut self, params: &Map<String, Value>, target: &Value, request: &Request) -> Result<Request> {
        let id = text(params, "operation")?;
        let open = self
            .open
            .as_ref()
            .filter(|open| open.id == id)
            .ok_or(Failure::stale("this operation is not open"))?;
        if Target::parse(target, &self.id)? != open.target {
            return Err(Failure::stale("the request names another target than its operation"));
        }
        let request = request.until(open.deadline);
        request.check()?;
        Ok(request)
    }

    fn inspect(&mut self, params: &Value, request: &Request) -> Result<Value> {
        let map = fields(params, &["operation", "target", "query"], &[])?;
        let request = self.enter(map, &map["target"], request)?;
        let query = &map["query"];
        let kind = query.get("kind").and_then(Value::as_str).unwrap_or_default();
        let Self { open, cx, .. } = self;
        let Some(open) = open else { return Err(RETIRED) };
        if let (Some(write), Target::Window(binding)) = (&mut open.write, &open.target) {
            let query = fields(query, &["kind", "minimum", "within"], &[])?;
            if kind != "inputContext" || !flag(query, "minimum")? || query["within"] != json!([]) || write.executed {
                return Err(Failure::unsupported("this operation answers one input query only"));
            }
            write.primitive = None;
            write.area.inspect(cx, &request)?;
            request.check()?;
            let (observed, primitive) = (wire::token("observed")?, wire::token("primitive")?);
            let reply = input_context(binding, &observed, &primitive, write.click);
            write.primitive = Some(primitive);
            return Ok(reply);
        }
        if open.write.is_some() || open.target != Target::Directory {
            return elements::query(kind);
        }
        let reply = match kind {
            "applications" if query.get("windowTitle").is_some() => {
                let query = fields(query, &["kind", "windowTitle"], &[])?;
                cx.windows.titled(text(query, "windowTitle")?, &request)?
            }
            "applications" => {
                // `soon`: whoever asks can do without a name that takes long.
                let query = fields(query, &["kind"], &["soon"])?;
                if query.contains_key("soon") && flag(query, "soon")? {
                    cx.windows.running_at_start(&request)?
                } else {
                    cx.windows.running(&request)?
                }
            }
            "windowCatalogue" => {
                let query = fields(query, &["kind", "appName"], &[])?;
                cx.windows.catalogue(text(query, "appName")?, &request)?
            }
            _ => return elements::query(kind),
        };
        request.check()?;
        Ok(reply)
    }

    fn capture(&mut self, params: &Value, request: &Request) -> Result<Value> {
        let map = fields(
            params,
            &["operation", "target", "kind", "maxDimension"],
            &["display", "digest"],
        )?;
        let max = integer(map, "maxDimension", 1, 4096)?;
        let request = self.enter(map, &map["target"], request)?;
        let Self { open, cx, .. } = self;
        let named = map.get("display").and_then(Value::as_str);
        let kind = text(map, "kind")?;
        if !matches!(kind, "window" | "display") {
            return Err(Failure::unsupported("only one window or one display can be captured"));
        }
        let want = match map.get("digest").map(Value::as_str) {
            None => Want::Picture,
            Some(Some(digest::BESIDE)) => Want::Both,
            Some(Some(digest::ONLY)) => Want::Digest,
            Some(_) => return Err(Failure::invalid("a digest is wanted beside the picture or alone")),
        };
        let reply = match (open, kind, named) {
            (
                Some(Operation {
                    target: Target::Window(binding),
                    write: None,
                    ..
                }),
                "window",
                None,
            ) if !map.contains_key("display") => capture::window(cx, binding, max as u32, want, &request)?,
            (
                Some(Operation {
                    target: Target::Directory,
                    write: None,
                    ..
                }),
                "display",
                Some(name),
            ) if want == Want::Picture => capture::display::whole(cx, name, max as u32, &request)?,
            _ => {
                return Err(Failure::invalid(
                    "a capture needs a read of one window, or of one display by its name",
                ))
            }
        };
        request.check()?;
        Ok(reply)
    }

    fn elements(&mut self, params: &Value, request: &Request) -> Result<Value> {
        if self.cx.door.closed() {
            return Err(PIXELS);
        }
        let map = fields(params, &["operation", "target", "read"], &[])?;
        let request = self.enter(map, &map["target"], request)?;
        let Self { open, cx, .. } = self;
        let Some(Operation {
            target: Target::Window(binding),
            write: None,
            ..
        }) = open
        else {
            return Err(Failure::invalid("elements need a read of one window"));
        };
        let mut reply = elements::read(cx, binding, &map["read"], &request)?;
        request.check()?;
        reply["target"] = map["target"].clone();
        Ok(reply)
    }

    fn execute(&mut self, params: &Value, request: &Request) -> Result<Value> {
        let map = fields(params, &["operation", "step", "command"], &[])?;
        integer(map, "step", 1, 1)?;
        let command = fields(&map["command"], &["kind", "primitiveId", "target", "foreground"], &[])?;
        let request = self.enter(map, &command["target"], request)?;
        let Self { open, cx, .. } = self;
        let Some(open) = open else { return Err(RETIRED) };
        let unit = match &open.target {
            Target::Global => "global_input",
            Target::Window(binding) if binding.capture.is_none() => elements::UNIT,
            _ => "pointer_sequence",
        };
        let write = open
            .write
            .as_mut()
            .ok_or(Failure::invalid("a read operation executes nothing"))?;
        if text(command, "kind")? != unit || flag(command, "foreground")? {
            return Err(Failure::invalid("the command does not match its operation"));
        }
        if write.executed {
            return Err(Failure::invalid("the approved input was already used"));
        }
        if write.primitive.as_deref() != Some(text(command, "primitiveId")?) {
            return Err(Failure::stale("the command names no offered input"));
        }
        // From here the approval is used up, whatever happens.
        write.executed = true;
        let result = write.area.execute(cx, &request);
        let target = &command["target"];
        match result {
            Ok(receipt) => {
                let (clean, failed) = (receipt.clean, receipt.error.is_some());
                let reply = receipt.into_value(target);
                if !clean || failed {
                    self.close();
                }
                if !clean {
                    self.retired = true;
                    if let Some((_, ended)) = self.ended.back_mut() {
                        *ended = false;
                    }
                }
                Ok(reply)
            }
            Err(failure) => {
                self.close();
                Err(failure.with_effect(request.effect()))
            }
        }
    }

    /// Always answers for an operation this session opened, so that a client
    /// can tell "released" from "not released" after any failure.
    fn finish(&mut self, params: &Value) -> Result<Value> {
        let id = text(fields(params, &["operation"], &[])?, "operation")?;
        if self.open.as_ref().is_some_and(|open| open.id == id) {
            self.close();
        }
        let (_, clean) = self
            .ended
            .iter()
            .find(|(ended, _)| ended == id)
            .ok_or(Failure::stale("this operation is not open"))?;
        Ok(json!({"cleanup": if *clean { "complete" } else { "failed" }}))
    }

    fn close(&mut self) {
        let Some(open) = self.open.take() else { return };
        // If a part panics, the operation still counts as not cleaned up.
        if self.ended.len() == REMEMBERED {
            self.ended.pop_front();
        }
        self.ended.push_back((open.id, false));
        let clean = open.write.is_none_or(|write| {
            let mut lease = write.lease;
            let area = write.area;
            let released = area.finish(&mut self.cx);
            lease.release() && released
        });
        self.retired |= !clean;
        if let Some((_, ended)) = self.ended.back_mut() {
            *ended = clean;
        }
    }
}

/// The versions `hello` offers and the client asks for.
const CLICK_CONTRACT: &str = "v3";
const EVIDENCE: &str = "v1";

fn kind(intent: &Map<String, Value>, known: &[&str]) -> Result<String> {
    let kind = text(intent, "kind")?;
    match known.contains(&kind) {
        true => Ok(kind.to_owned()),
        false => Err(Failure::unsupported("this driver has no such input")),
    }
}

impl Runtime for Session {
    fn perform(&mut self, method: Method, params: &Value, request: &Request) -> Result<Value> {
        if method == Method::Finish {
            return self.finish(params);
        }
        if self.open.as_ref().is_some_and(|open| open.deadline <= request.now()) {
            self.close();
        }
        if self.retired {
            return Err(RETIRED);
        }
        let result = match method {
            Method::Begin => self.begin(params, request),
            Method::Inspect => self.inspect(params, request),
            Method::Capture => self.capture(params, request),
            Method::Execute => self.execute(params, request),
            Method::Elements => self.elements(params, request),
            Method::Finish => return self.finish(params),
        };
        if result.as_ref().is_err_and(Failure::stops) {
            // The client gives up on a stopped operation. Free the desktop now.
            self.close();
        }
        result
    }

    fn expires(&self) -> Option<Instant> {
        self.open.as_ref().map(|open| open.deadline)
    }

    fn expire(&mut self) {
        self.close();
    }

    fn abandon(&mut self) {
        self.retired = true;
        self.close();
    }
}

#[cfg(test)]
mod tests;
