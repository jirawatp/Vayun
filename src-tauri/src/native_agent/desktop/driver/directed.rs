//! Protocol 6 addressed clicks. Request only the minimum inspection of the
//! original capture. No element resolution, preparation, global input or retry.
use super::super::{protocol::complete, win32::BackgroundWindow};
use super::{
    background::{self, Target},
    check_cancel, json, token, Access, Arc, AtomicBool, Driver, Frame, Image, Instant, Path, Result, Value, WriteGuard,
    BLOCKED, MAX_DIMENSION, UNKNOWN,
};

const DENIED: &str = "No verified background click route for this window. No input was sent.";

pub(super) fn contract(hello: &Value) -> Option<&'static str> {
    let capabilities = hello["capabilities"].as_array()?;
    [
        ("nativeClickPipelineV3", "v3"),
        ("nativeClickPipelineV2", "v2"),
        ("nativeClickPipelineV1", "v1"),
    ]
    .into_iter()
    .find_map(|(name, version)| capabilities.iter().any(|item| item == name).then_some(version))
}

/// An observation is consumed by one attempted click. Keep the image digest,
/// window identity and its exact application selection, never the PNG here.
pub(in crate::native_agent::desktop) struct Directed {
    app: String,
    target: Target,
    window: BackgroundWindow,
    image: Image,
    captured: Instant,
}

// The local planner promises one background window for the whole task.
// This pin cannot authorize input or keep a stale frame alive.
pub(in crate::native_agent::desktop) struct Pin(Target, BackgroundWindow);

impl Directed {
    pub(in crate::native_agent::desktop) fn pin(&self) -> Pin {
        Pin(self.target.clone(), self.window.clone())
    }

    pub(in crate::native_agent::desktop) fn check(&self) -> Result<()> {
        Image::fresh(self.captured)?;
        self.window.check_directed(&self.image)?;
        Image::fresh(self.captured)
    }
}

fn begin(target: &Value, version: &str, [x, y]: [i32; 2]) -> Value {
    json!({"mode":"write","target":target,"clickContract":version,
        "intent":{"kind":"click","parameters":{"button":"left","count":1,"x":x,"y":y}}})
}

fn inspect(target: &Value, operation: &str) -> Value {
    json!({"operation":operation,"target":target,"query":{"kind":"inputContext","minimum":true,"within":[]}})
}

fn verified_capture(previous: &Image, current: &Image) -> Result<()> {
    (current.successor_of(previous) && current.matches(previous))
        .then_some(())
        .ok_or(DENIED)
}

fn execute(target: &Value, operation: &str, primitive: &str) -> Value {
    json!({"operation":operation,"step":1,"command":{"kind":"pointer_sequence","primitiveId":primitive,
        "target":target,"foreground":false}})
}

pub(super) struct Submission {
    observed: Arc<Directed>,
    target: Value,
    operation: String,
    primitive: String,
}

impl Submission {
    pub(super) fn check(&self) -> Result<()> {
        self.observed.check()
    }

    fn params(&self) -> Value {
        execute(&self.target, &self.operation, &self.primitive)
    }
}

pub(super) fn permits(
    session: &str,
    version: Option<&str>,
    method: &str,
    params: &Value,
    guard: Option<&WriteGuard>,
) -> bool {
    if background::permits(method, params) {
        return guard.is_none() && params.get("target").is_none_or(|t| t["session"] == session);
    }
    let Some(version) = version else { return false };
    let target = if method == "execute" {
        &params["command"]["target"]
    } else {
        &params["target"]
    };
    if target.as_object().is_none_or(|o| o.len() != 6)
        || target["session"] != session
        || !target.get("node").is_some_and(Value::is_null)
        || ["session", "instance", "rootWindow", "surface", "capture"]
            .iter()
            .any(|k| token(&target[*k]).is_err())
    {
        return false;
    }
    match (method, guard) {
        ("begin", None) => {
            let p = &params["intent"]["parameters"];
            let pixel = |v: &Value| v.as_u64().filter(|n| *n < u64::from(MAX_DIMENSION)).map(|n| n as i32);
            matches!((pixel(&p["x"]),pixel(&p["y"])), (Some(x), Some(y)) if *params == begin(target, version, [x,y]))
        }
        ("inspect", None) => token(&params["operation"]).is_ok_and(|op| *params == inspect(target, op)),
        ("execute", Some(WriteGuard::Directed(submission))) => *params == submission.params(),
        _ => false,
    }
}

fn empty(v: &Value) -> bool {
    v.as_array().is_some_and(Vec::is_empty)
}

fn surface_offer<'a>(facts: &'a Value, target: &Value) -> Result<(&'a str, &'a str)> {
    let input = &facts["input"];
    if facts["kind"] != "inputContext"
        || facts["binding"] != *target
        || !complete(facts)
        || token(&facts["observed"]).is_err()
        || ["identity", "withinScope", "enabled"]
            .iter()
            .any(|k| facts[*k] != "yes")
        || !empty(&facts["blockedBy"])
        || facts.get("within").is_some_and(|v| !empty(v))
        || [
            "actuator",
            "basis",
            "receiver",
            "addressIssue",
            "selectionIssue",
            "unavailableReason",
        ]
        .iter()
        .any(|k| facts.get(*k).is_some_and(|v| !v.is_null()))
        || input["geometryCurrent"] != "yes"
        || input["windowRoute"] != "yes"
        || input.get("currentReceiver").is_some()
        || input
            .get("foregroundSurface")
            .is_none_or(|v| !v.is_null() && token(v).is_err())
        || input["foregroundSurface"] == target["surface"]
        || input.get("pointerRoute").is_some_and(|v| v != "yes")
    {
        return Err(DENIED);
    }
    let primitives = facts["primitives"]
        .as_array()
        .filter(|p| p.len() <= 256)
        .ok_or(DENIED)?;
    let mut ids = std::collections::HashSet::new();
    let mut selected = None;
    for p in primitives {
        let id = token(&p["id"]).map_err(|_| DENIED)?;
        if !ids.insert(id) {
            return Err(DENIED);
        }
        let click = &p["click"];
        if click["delivery"] != "surface_pointer" {
            continue;
        }
        if selected.is_some()
            || p["unit"] != "pointer_sequence"
            || p["channel"] != "pointer"
            || p["supported"] != "yes"
            || p["readiness"] != "yes"
            || p["globalInput"] != "no"
            || !matches!(p["backgroundPreparation"].as_str(), Some("yes" | "no"))
            || !empty(&p["pending"])
            || p.get("action").is_some()
            || p.get("preparationOptions").is_some()
            || p.get("preparationImpact").is_some_and(|v| {
                ["activation", "mouse", "keyboard", "clipboard"]
                    .iter()
                    .any(|k| v[*k] != "no")
            })
            || click["interaction"] != "pointer"
            || click["admission"] != "ready"
            || !click.get("reason").is_some_and(Value::is_null)
            || !empty(&click["preparationOptions"])
            || click.get("equivalence").is_some()
            || !matches!(
                click["preferenceProfile"].as_str(),
                Some("windowDirectedPreferred" | "default")
            )
        {
            return Err(DENIED);
        }
        selected = Some((id, token(&click["routeFamily"]).map_err(|_| DENIED)?));
    }
    selected.ok_or(DENIED)
}

fn confirmed(reply: &Value, target: &Value, family: &str) -> bool {
    let click = &reply["click"];
    let transport = &click["transportEvidence"];
    let next = &click["continuation"];
    let count = match (transport.get("submitted"), transport.get("expected")) {
        (Some(Value::Null), Some(Value::Null)) => true,
        (Some(n), Some(m)) if n == m => n.as_u64().is_some_and(|n| n > 0),
        _ => false,
    };
    reply["target"] == *target
        && reply["dispatch"] == "dispatched"
        && reply["cleanup"] == "complete"
        && complete(reply)
        && reply.get("errorCode").is_some_and(Value::is_null)
        && reply.get("retryReason").is_some_and(Value::is_null)
        && reply.get("inputProgress").is_none()
        && reply.get("satisfiedIntent").is_none()
        && matches!(reply["confirmation"].as_str(), Some("confirmed" | "notRequested"))
        && empty(&reply["preparation"])
        && empty(&click["preparationEvidence"])
        && transport["kind"] == "posted"
        && transport["callEntered"] == true
        && transport["callReturned"] == true
        && count
        && next["target"] == *target
        && next["routeFamily"] == family
        && matches!(next["kind"].as_str(), Some("observe" | "stop"))
        && reply.get("impact").is_none_or(undisturbed)
}

fn undisturbed(impact: &Value) -> bool {
    impact["coverage"] == "complete"
        && impact["foregroundChanged"] == "no"
        && impact.get("omittedEffects").is_none_or(|n| n == 0)
        && impact.get("revocationReason").is_none()
        && impact.get("systemInput").is_none()
        && impact.get("clipboardProgress").is_none()
        && impact["clipboardRestoration"] == "notUsed"
        && impact
            .get("foregroundRestoration")
            .is_none_or(|v| v == "notUsed" || v == "notNeeded")
        && impact
            .get("desktopChanges")
            .is_none_or(|changes| changes.as_object().is_some_and(|o| o.values().all(|v| v == "no")))
        && impact["effects"].as_array().is_some_and(|effects| {
            effects.iter().all(|e| {
                e["state"] == "notInvoked"
                    || (e["stage"] == "input"
                        && e["device"] == "mouse"
                        && e["transport"] == "process"
                        && e["state"] == "invoked")
            })
        })
}

impl Driver {
    pub(in crate::native_agent::desktop) fn connect_directed(exe: &Path, cancel: &Arc<AtomicBool>) -> Result<Self> {
        Self::connect_until(exe, cancel, Access::Directed, None)
    }

    pub(in crate::native_agent::desktop) fn capture_directed(
        &mut self,
        app: &str,
        pin: Option<&Pin>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<(Frame, Directed)> {
        if self.access != Access::Directed {
            return Err(DENIED);
        }
        let captured = Instant::now();
        let (frame, window, target) = self.capture_exact(app, pin.map(|p| (&p.0, &p.1)), cancel)?;
        Image::fresh(captured)?;
        let proof = Directed {
            app: app.to_owned(),
            target,
            window,
            image: frame.image.clone(),
            captured,
        };
        Ok((frame, proof))
    }

    pub(in crate::native_agent::desktop) fn click_directed(
        &mut self,
        approved: Directed,
        point: [i32; 2],
        cancel: &Arc<AtomicBool>,
    ) -> Result<Frame> {
        if self.access != Access::Directed || approved.target.binding["session"] != self.session {
            return Err(DENIED);
        }
        check_cancel(cancel)?;
        approved.check()?;
        approved.image.physical(point, true)?;
        let prior = Some((&approved.target, &approved.window));
        let image = self.capture_exact(&approved.app, prior, cancel)?.0.image;
        verified_capture(&approved.image, &image)?;
        approved.check()?;
        let mut target = approved.target.binding.clone();
        target["capture"] = json!(image.capture_id());
        let version = self.click_contract.ok_or(DENIED)?;
        let opened = self.call("begin", begin(&target, version, point), None, cancel)?;
        if opened["target"] != target
            || opened["clickContract"] != version
            || token(&opened["operation"]).is_err()
            || opened.get("windowVisibilityPrepared").is_some()
        {
            self.retired = true;
            return Err(DENIED);
        }
        let operation = token(&opened["operation"])?;
        let facts = self.call("inspect", inspect(&target, operation), None, cancel)?;
        let Ok((primitive, family)) = surface_offer(&facts, &target) else {
            self.finish(operation, cancel)?;
            return Err(DENIED);
        };
        let observed = Arc::new(approved);
        let submission = Submission {
            observed: observed.clone(),
            target: target.clone(),
            operation: operation.into(),
            primitive: primitive.into(),
        };
        // A posted message never owns the user's mouse. Leave hands-off
        // monitoring armed through dispatch, cleanup and the verification read.
        let reply = self
            .call(
                "execute",
                submission.params(),
                Some(WriteGuard::Directed(submission)),
                cancel,
            )
            .map_err(|reason| if reason == BLOCKED { BLOCKED } else { UNKNOWN })?;
        let result = (|| {
            self.finish(operation, cancel)?;
            if !confirmed(&reply, &target, family) {
                return Err(UNKNOWN);
            }
            observed.check()?;
            let start = Instant::now();
            let scope = Some((&observed.target, &observed.window));
            let frame = self.capture_exact(&observed.app, scope, cancel)?.0;
            if !frame.image.successor_of(&image) || !frame.image.successor_of(&observed.image) {
                return Err(UNKNOWN);
            }
            Image::fresh(start)?;
            Ok(frame)
        })();
        if result.is_err() {
            self.retired = true;
        }
        result.map_err(|_| UNKNOWN)
    }
}

#[cfg(test)]
mod tests;
