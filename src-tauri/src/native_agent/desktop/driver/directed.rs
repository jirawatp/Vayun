//! Protocol 6 addressed pointer input. Request only the minimum inspection of the
//! original capture. No element resolution, preparation, global input or retry.
use super::super::{
    protocol::{complete, Input},
    win32::{BackgroundWindow, Editor, Live, Press, Receiver},
    DirectedProfile,
};
use super::{
    background::{self, Target},
    check_cancel, json, token, Access, Arc, AtomicBool, Door, Driver, Frame, Image, Instant, Path, Result, Value,
    WriteGuard, MAX_DIMENSION, UNKNOWN,
};

pub(super) mod beside;
pub(super) mod control;
mod gesture;
mod typing;
use crate::native_agent::input_monitor;
use gesture::Gesture;

const NO_EDITOR: &str =
    "Typing in the background needs a window image and a standard Windows text box that already has the focus. Many apps have none. Use the app in front instead. No input was sent.";
// Never escalate to global input. Say what the person or the client can do.
const DENIED: &str =
    "This window has no verified way to take input in the background. Use it yourself, or turn Background input off and use it in front. No input was sent.";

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

/// An observation is consumed by one attempted gesture. Keep the image digest,
/// window identity and its exact application selection, never the PNG here.
pub(in crate::native_agent::desktop) struct Directed {
    profile: DirectedProfile,
    app: String,
    target: Target,
    window: BackgroundWindow,
    image: Image,
    captured: Instant,
    editor: Option<Box<Editor>>,
    /// What had the focus inside the window at the read.
    focus: Option<usize>,
    /// The person goes on working, so the window has to prove itself.
    beside: bool,
}

// The local planner promises one background window for the whole task.
// This pin cannot authorize input or keep a stale frame alive.
pub(in crate::native_agent::desktop) struct Pin {
    profile: DirectedProfile,
    app: String,
    target: Target,
    window: BackgroundWindow,
    /// It was in front since, where its title and size can change.
    changed: bool,
}

impl Pin {
    pub(in crate::native_agent::desktop) fn origin(&self) -> (DirectedProfile, &str) {
        (self.profile, &self.app)
    }

    pub(in crate::native_agent::desktop) fn identity(&self) -> (usize, u32) {
        self.window.identity()
    }

    pub(in crate::native_agent::desktop) fn same_app(&self) -> bool {
        self.window.same_app()
    }

    pub(in crate::native_agent::desktop) fn changed(&self) -> bool {
        self.changed
    }

    /// The next read finds the same window again and pins it as it is then.
    pub(in crate::native_agent::desktop) fn may_change(&mut self) {
        self.changed = true;
    }
}

// Compare the full borrowed identity, including the driver's session and
// surface binding. Only an unpinned MCP observation can omit this proof.
fn same_origin<T: PartialEq>(
    requested: DirectedProfile,
    observed: (DirectedProfile, T),
    pin: Option<(DirectedProfile, T)>,
) -> bool {
    requested == observed.0
        && if requested.pinned() {
            pin == Some(observed)
        } else {
            pin.is_none()
        }
}

impl Directed {
    pub(in crate::native_agent::desktop) fn check_origin(
        &self,
        profile: DirectedProfile,
        pin: Option<&Pin>,
    ) -> Result<()> {
        let observed = (self.profile, (&self.app, &self.target, &self.window));
        let pinned = pin.map(|p| (p.profile, (&p.app, &p.target, &p.window)));
        same_origin(profile, observed, pinned).then_some(()).ok_or(DENIED)
    }

    // A user may move the cursor to answer. Bind the editor to the
    // same window and control throughout, then freeze the desktop state
    // again before sending the first character.
    fn approved_editor(&self) -> Result<Editor> {
        if !self.profile.editor() {
            return Err(NO_EDITOR);
        }
        self.check()?;
        let saved = self.editor.as_deref().ok_or(NO_EDITOR)?;
        let current = self.window.editor(self.beside)?;
        if !saved.same_control(&current) {
            return Err(NO_EDITOR);
        }
        Ok(current)
    }

    pub(in crate::native_agent::desktop) fn editor_location(&self) -> Result<String> {
        self.approved_editor().map(|editor| editor.location())
    }

    /// Whether the text box that keeps the focus in this window is the one
    /// at this place on the desktop.
    pub(in crate::native_agent::desktop) fn holds_editor(&self, place: [i32; 4]) -> Result<()> {
        let editor = self.approved_editor()?;
        (self.window.place(&editor) == Some(place))
            .then_some(())
            .ok_or(NO_EDITOR)
    }

    pub(in crate::native_agent::desktop) fn pin(&self) -> Result<Pin> {
        if !self.profile.pinned() {
            return Err(DENIED);
        }
        Ok(Pin {
            profile: self.profile,
            app: self.app.clone(),
            target: self.target.clone(),
            window: self.window.clone(),
            changed: false,
        })
    }

    pub(in crate::native_agent::desktop) fn check(&self) -> Result<()> {
        Image::fresh(self.captured)?;
        if self.beside {
            self.window.check_beside(&self.image)?;
        } else {
            self.window.check_directed(&self.image)?;
        }
        Image::fresh(self.captured)
    }
}

// The full gesture is frozen at begin. A double click must never become
// two commands, or a right click become a semantic open-menu operation.
fn supported(button: &str, count: u8) -> bool {
    matches!((button, count), ("left", 1 | 2) | ("right", 1))
}

fn begin(target: &Value, version: &str, [x, y]: [i32; 2], button: &str, count: u8) -> Value {
    json!({"mode":"write","target":target,"clickContract":version,"dispatchEvidence":"v1",
        "intent":{"kind":"click","parameters":{"button":button,"count":count,"x":x,"y":y}}})
}

fn acknowledged<'a>(opened: &'a Value, target: &Value, version: &str) -> Result<&'a str> {
    if opened["clickContract"] != version {
        return Err(DENIED);
    }
    acknowledged_write(opened, target)
}

fn acknowledged_write<'a>(opened: &'a Value, target: &Value) -> Result<&'a str> {
    if opened["target"] != *target
        || !complete(opened)
        || opened["dispatchEvidence"] != "v1"
        || !matches!(opened["remainingMs"].as_u64(), Some(1..=120_000))
        || ["intentEvidence", "actionIntentOffers", "windowVisibilityPrepared"]
            .iter()
            .any(|key| opened.get(*key).is_some())
    {
        return Err(DENIED);
    }
    token(&opened["operation"]).map_err(|_| DENIED)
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

// A screenshot binds the surface, not its enabled child. Freeze the
// window under each endpoint without asking for a node or activating it.
struct Recipient {
    point: [i32; 2],
    receiver: Receiver,
}

impl Recipient {
    fn capture(window: &BackgroundWindow, image: &Image, at: [i32; 2]) -> Result<Self> {
        let point = image.physical(at, true)?;
        Ok(Self {
            point,
            receiver: window.receiver(point)?,
        })
    }

    fn check(&self, window: &BackgroundWindow) -> Result<()> {
        (window.receiver(self.point)? == self.receiver)
            .then_some(())
            .ok_or(DENIED)
    }
}

struct Recipients {
    start: Recipient,
    end: Option<Recipient>,
}

impl Recipients {
    fn capture(approved: &Directed, gesture: Gesture<'_>) -> Result<Self> {
        let capture = |at| Recipient::capture(&approved.window, &approved.image, at);
        let (start, end) = match gesture {
            Gesture::Click { at, .. } | Gesture::Scroll { at, .. } => (capture(at)?, None),
            Gesture::Drag { from, to } => (capture(from)?, Some(capture(to)?)),
        };
        Ok(Self { start, end })
    }

    fn check(&self, approved: &Directed) -> Result<()> {
        approved.check()?;
        if let Some(end) = &self.end {
            end.check(&approved.window)?;
        }
        self.start.check(&approved.window)?;
        approved.check()
    }
}

pub(super) struct Submission {
    recipients: Box<Recipients>,
    observed: Arc<Directed>,
    target: Value,
    operation: String,
    primitive: String,
}

impl Submission {
    pub(super) fn check(&self) -> Result<()> {
        self.recipients.check(&self.observed)?;
        self.observed.untouched()
    }

    /// Whether the driver's own refusal is an ordinary answer.
    pub(super) fn beside(&self) -> bool {
        self.observed.beside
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
    if control::permits(session, method, params, guard) {
        return true;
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
        ("begin", None) => Gesture::decode(params).is_some_and(|g| g.begin(target, version) == *params),
        ("inspect", None) => token(&params["operation"]).is_ok_and(|op| *params == inspect(target, op)),
        ("execute", Some(WriteGuard::Directed(submission))) => *params == submission.params(),
        _ => false,
    }
}

fn empty(v: &Value) -> bool {
    v.as_array().is_some_and(Vec::is_empty)
}

fn identity(v: &Value) -> bool {
    v.as_str().is_some_and(|s| !s.trim().is_empty())
}

fn background_context(input: &Value, target: &Value) -> bool {
    // Minimum context may redact an identity as null, but never omit a
    // required field or identify the approved surface as the active one.
    [
        "foregroundSurface",
        "keyboardSurface",
        "focusedNode",
        "editor",
        "editorOwner",
    ]
    .iter()
    .all(|key| input.get(*key).is_some_and(|v| v.is_null() || identity(v)))
        && input["foregroundSurface"] != target["surface"]
        && input["keyboardSurface"] != target["surface"]
        && input["focusAncestors"]
            .as_array()
            .is_some_and(|ids| ids.len() <= 128 && ids.iter().all(identity))
        && matches!(input["selectionKnown"].as_str(), Some("yes" | "no" | "unknown"))
        && input["geometryCurrent"] == "yes"
        && input["windowRoute"] == "yes"
        && input.get("currentReceiver").is_none()
        && input.get("pointerRoute").is_none_or(|v| v == "yes")
}

fn pointer_context<'a>(facts: &'a Value, target: &Value) -> Result<&'a [Value]> {
    if facts["kind"] != "inputContext"
        || facts["binding"] != *target
        || !complete(facts)
        || token(&facts["observed"]).is_err()
        || !identity(&facts["targetLabel"])
        || facts["identity"] != "yes"
        || facts["withinScope"] != "yes"
        // Minimum v6 returns unknown for an image point. This is only
        // a candidate offer. The independent Win32 recipient proof is
        // mandatory both at selection and in the guarded pipe write.
        || !(facts["enabled"] == "yes"
            || (facts["enabled"] == "unknown"
                && facts["targetLabel"] == "Original window point"
                && target.get("node").is_some_and(Value::is_null)
                && token(&target["capture"]).is_ok()
                && empty(&facts["within"])
                && facts["input"]["pointerRoute"] == "yes"
                && facts["primitives"].as_array().is_some_and(|p| p.len() == 1)))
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
        || !background_context(&facts["input"], target)
    {
        return Err(DENIED);
    }
    facts["primitives"]
        .as_array()
        .filter(|p| p.len() <= 256)
        .map(Vec::as_slice)
        .ok_or(DENIED)
}

fn ready_pointer(p: &Value) -> bool {
    p["unit"] == "pointer_sequence"
        && p["channel"] == "pointer"
        && p["supported"] == "yes"
        && p["readiness"] == "yes"
        && p["globalInput"] == "no"
        && matches!(p["backgroundPreparation"].as_str(), Some("yes" | "no"))
        && empty(&p["pending"])
        && [
            "action",
            "textRoute",
            "mechanismFamily",
            "keyboardEditing",
            "satisfiesIntent",
        ]
        .iter()
        .all(|key| p.get(*key).is_none())
        && p.get("preparationImpact").is_none_or(|v| {
            ["activation", "mouse", "keyboard", "clipboard"]
                .iter()
                .all(|k| v[*k] == "no")
        })
}

fn surface_offer<'a>(facts: &'a Value, target: &Value) -> Result<(&'a str, &'a str)> {
    let primitives = pointer_context(facts, target)?;
    let mut ids = std::collections::HashSet::new();
    let mut selected = None;
    for p in primitives {
        let id = token(&p["id"]).map_err(|_| DENIED)?;
        if !ids.insert(id) || !p["click"].is_object() {
            return Err(DENIED);
        }
        let click = &p["click"];
        if click["delivery"] != "surface_pointer" {
            continue;
        }
        if selected.is_some()
            || !ready_pointer(p)
            || p.get("preparationOptions").is_some()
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

fn action_context(context: &Value) -> bool {
    context.is_null()
        || (identity(&context["after"])
            && identity(&context["scope"])
            && context.get("window").is_some_and(|v| {
                v.is_null()
                    || v.as_str().is_some_and(|id| {
                        !id.is_empty() && (id == "0" || !id.starts_with('0')) && id.bytes().all(|b| b.is_ascii_digit())
                    })
            }))
}

fn confirmed(reply: &Value, target: &Value, family: &str) -> bool {
    let click = &reply["click"];
    let transport = &click["transportEvidence"];
    let next = &click["continuation"];
    // Posted messages may report no event counts. A partial count or a
    // mismatch contradicts a complete gesture, even on RPC success.
    let count = match (transport.get("submitted"), transport.get("expected")) {
        (Some(Value::Null), Some(Value::Null)) => true,
        (Some(n), Some(m)) if n == m => n.as_u64().is_some_and(|n| n > 0),
        _ => false,
    };
    dispatched(reply, target, false)
        && empty(&click["preparationEvidence"])
        && transport["kind"] == "posted"
        && transport["callEntered"] == true
        && transport["callReturned"] == true
        && count
        && next["target"] == *target
        && next["routeFamily"] == family
        && matches!(next["kind"].as_str(), Some("observe" | "stop"))
}

// Windows reports an unavailable semantic confirmation even when all
// messages were sent. The caller always returns a dispatch-only status.
fn dispatched(reply: &Value, target: &Value, drag: bool) -> bool {
    let handoff = drag && reply["preparation"] == json!(["dragHandoff"]);
    reply["target"] == *target
        && reply["dispatch"] == "dispatched"
        && reply["cleanup"] == "complete"
        && complete(reply)
        && identity(&reply["detail"])
        && reply.get("context").is_some_and(action_context)
        && reply.get("errorCode").is_some_and(Value::is_null)
        && reply.get("retryReason").is_some_and(Value::is_null)
        && reply.get("inputProgress").is_none()
        && reply.get("satisfiedIntent").is_none()
        && reply.get("observationIntent").is_none()
        && reply.get("observeWindowLayout").is_none()
        && reply.get("application").is_none()
        && matches!(
            reply["confirmation"].as_str(),
            Some("confirmed" | "notRequested" | "unavailable")
        )
        && (empty(&reply["preparation"]) || handoff)
        && undisturbed(&reply["impact"], handoff)
}

fn desktop_unchanged(changes: &Value) -> bool {
    // The six mandatory desktop fields are positive evidence. Protocol 6
    // also allows capture and cursor confinement evidence under v1.
    [
        "keyboardFocus",
        "cursor",
        "targetOrder",
        "clipboard",
        "inputActivity",
        "globalInput",
    ]
    .iter()
    .all(|k| changes[*k] == "no")
        && changes.as_object().is_some_and(|o| o.values().all(|v| v == "no"))
}

fn local_pointer_effects(value: &Value, handoff: bool) -> bool {
    let Some(effects) = value.as_array().filter(|effects| effects.len() <= 128) else {
        return false;
    };
    let mut invoked = false;
    let mut shield = false;
    let mut point = false;
    for e in effects {
        if !e["mechanism"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 512)
        {
            return false;
        }
        if e["state"] == "notInvoked" {
            continue;
        }
        if e["device"] != "mouse" || e["transport"] != "process" || e["state"] != "invoked" {
            return false;
        }
        match (e["stage"].as_str(), e["mechanism"].as_str()) {
            (Some("input"), _) => invoked = true,
            // A client-thread position message is local to the addressed
            // queue. The drag shield is a temporary takeover surface.
            (Some("preparation"), Some("PostThreadMessageW(WM_MOUSEMOVE)")) if !point && !invoked => point = true,
            (Some("preparation"), Some("dragHandoff")) if !shield && !invoked && handoff => shield = true,
            _ => return false,
        }
    }
    invoked && shield == handoff
}

fn consistent_observations(value: &Value) -> bool {
    value.as_array().is_some_and(|items| {
        // Windows uses a cumulative activation stamp. A positive stamp
        // needs both ends of the observation, with no intervening change.
        let stamp = items.first().and_then(|o| o["activations"].as_u64());
        let stages = matches!(items.as_slice(), [first, last] if first["stage"]=="start" && last["stage"]=="finish")
            || matches!(items.as_slice(), [first, before, last] if first["stage"]=="start" && before["stage"]=="before" && last["stage"]=="after");
        items.len() <= 4
            && stamp.is_some()
            && (stamp == Some(0) || stages)
            && items.iter().all(|item| {
                matches!(item["stage"].as_str(), Some("start" | "before" | "after" | "finish"))
                    && item["timeMs"].as_f64().is_some_and(|ms| ms >= 0.0)
                    && item["source"] == "desktop"
                    && item["foreground"] == "other"
                    && item["activations"].as_u64() == stamp
                    && item["focusKnown"] == true
                    && item["activityKnown"] == true
            })
    })
}

fn undisturbed(impact: &Value, handoff: bool) -> bool {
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
        && desktop_unchanged(&impact["desktopChanges"])
        && local_pointer_effects(&impact["effects"], handoff)
        && impact.get("observations").is_none_or(consistent_observations)
}

impl Driver {
    pub(in crate::native_agent::desktop) fn connect_directed(
        exe: &Path,
        cancel: &Arc<AtomicBool>,
        door: Door,
    ) -> Result<Self> {
        Self::connect_behind(exe, cancel, Access::Directed, None, door)
    }

    pub(in crate::native_agent::desktop) fn capture_directed(
        &mut self,
        app: &str,
        profile: DirectedProfile,
        pin: Option<&Pin>,
        image_shared: bool,
        cancel: &Arc<AtomicBool>,
    ) -> Result<(Frame, Directed)> {
        if self.access != Access::Directed || !profile.permits_read(app, image_shared, pin.map(Pin::origin)) {
            return Err(DENIED);
        }
        let captured = Instant::now();
        let changed = pin.filter(|pin| pin.changed);
        if let Some(pin) = changed {
            // As below: no picture is taken of a window that came in its place.
            self.same_window(app, &pin.window, cancel)?;
        }
        let prior = pin.filter(|pin| !pin.changed).map(|p| (&p.target, &p.window));
        let (frame, window, target) = self.capture_exact(app, prior, cancel)?;
        if changed.is_some_and(|pin| !pin.window.same(&window)) {
            return Err(DENIED);
        }
        Image::fresh(captured)?;
        // The caller explicitly authorized this local metadata check.
        // A read can still succeed without conferring editing authority.
        let beside = input_monitor::lenient();
        let editor = if profile.editor() && image_shared {
            window.editor(beside).ok().map(Box::new)
        } else {
            None
        };
        let proof = Directed {
            profile,
            editor,
            app: app.to_owned(),
            target,
            focus: window.focus().ok(),
            beside,
            window,
            image: frame.image.clone(),
            captured,
        };
        Ok((frame, proof))
    }

    pub(in crate::native_agent::desktop) fn dispatch_directed(
        &mut self,
        mut approved: Directed,
        profile: DirectedProfile,
        pin: Option<&Pin>,
        input: Input<'_>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Frame> {
        approved.check_origin(profile, pin)?;
        approved.beside = input_monitor::lenient();
        match input {
            Input::Type(_) | Input::Key(_) if profile.editor() => self.edit_directed(approved, input, cancel),
            Input::Click { .. } | Input::Scroll { .. } | Input::Drag { .. } => {
                self.pointer_directed(approved, input, cancel)
            }
            _ => Err(DENIED),
        }
    }

    fn edit_directed(&mut self, approved: Directed, input: Input<'_>, cancel: &Arc<AtomicBool>) -> Result<Frame> {
        if self.access != Access::Directed
            || approved.target.binding["session"] != self.session
            || !matches!(input, Input::Key(_) | Input::Type(_))
            || !input_monitor::armed()
        {
            return Err(NO_EDITOR);
        }
        check_cancel(cancel)?;
        input_monitor::before_dispatch()?;
        let editor = approved.approved_editor().map_err(|reason| approved.changed(reason))?;
        let scope = Some((&approved.target, &approved.window));
        let image = self.capture_exact(&approved.app, scope, cancel)?.0.image;
        verified_capture(&approved.image, &image).map_err(|reason| approved.changed(reason))?;
        approved.check()?;
        // Addressed editor messages do not create system input. In Act any
        // change to the human input counter must interrupt the operation.
        // Beside the person the text box has to stay as it is.
        let recheck = || {
            check_cancel(cancel)?;
            input_monitor::before_dispatch()?;
            if !input_monitor::armed() || approved.window.editor(approved.beside).ok().as_ref() != Some(&editor) {
                return Err(approved.changed(NO_EDITOR));
            }
            Image::fresh(approved.captured)?;
            check_cancel(cancel)?;
            input_monitor::before_dispatch()
        };
        input_monitor::still_quiet()?;
        let result = (|| {
            input_monitor::dispatching();
            let person = approved.beside.then_some(&approved.window);
            typing::send(&editor, input, person, recheck).inspect_err(|reason| {
                // Any other reason comes before its first message.
                if *reason != UNKNOWN {
                    input_monitor::withheld();
                }
            })?;
            // No input retry, even if this following frame cannot be read.
            let after = (|| {
                recheck()?;
                approved.check()?;
                let frame = self.capture_exact(&approved.app, scope, cancel)?.0;
                if !frame.image.successor_of(&image) || !frame.image.successor_of(&approved.image) {
                    return Err(UNKNOWN);
                }
                recheck()?;
                Ok(frame)
            })();
            after.map_err(|_| UNKNOWN)
        })();
        if result.is_err() {
            self.retired = true;
        }
        result
    }

    fn pointer_directed(&mut self, approved: Directed, input: Input<'_>, cancel: &Arc<AtomicBool>) -> Result<Frame> {
        if self.access != Access::Directed || approved.target.binding["session"] != self.session {
            return Err(DENIED);
        }
        check_cancel(cancel)?;
        approved.check()?;
        approved.untouched()?;
        let gesture = Gesture::checked(input, &approved.image)?;
        let recipients = Box::new(Recipients::capture(&approved, gesture)?);
        let prior = Some((&approved.target, &approved.window));
        let image = self.capture_exact(&approved.app, prior, cancel)?.0.image;
        verified_capture(&approved.image, &image).map_err(|reason| approved.changed(reason))?;
        approved.check()?;
        let mut target = approved.target.binding.clone();
        target["capture"] = json!(image.capture_id());
        let version = self.click_contract.ok_or(DENIED)?;
        let opened = self.call("begin", gesture.begin(&target, version), None, cancel)?;
        let Ok(operation) = gesture.operation(&opened, &target, version) else {
            self.retired = true;
            return Err(DENIED);
        };
        let facts = self.call("inspect", inspect(&target, operation), None, cancel)?;
        let ready = recipients
            .check(&approved)
            .and_then(|_| approved.untouched())
            .and_then(|_| Press::new(&approved.window, &recipients.start.receiver, &Live))
            .map_err(|_| approved.changed(DENIED))
            .and_then(|press| Ok((gesture.select(&facts, &target)?, press)))
            .and_then(|ready| input_monitor::still_quiet().map(|()| ready));
        let (offer, press) = match ready {
            Ok(ready) => ready,
            Err(reason) => {
                self.finish(operation, cancel)?;
                return Err(reason);
            }
        };
        let observed = Arc::new(approved);
        let submission = Submission {
            recipients,
            observed: observed.clone(),
            target: target.clone(),
            operation: operation.into(),
            primitive: offer.id().into(),
        };
        // Leave hands-off monitoring armed through this operation's single
        // guarded dispatch, cleanup and the verification read.
        input_monitor::dispatching();
        let params = submission.params();
        let guard = Some(WriteGuard::Directed(submission));
        let reply = match self.call("execute", params, guard, cancel) {
            Ok(reply) if observed.beside => beside::without_the_person(reply),
            Ok(reply) => reply,
            Err(reason) if !self.retired => {
                input_monitor::withheld();
                self.finish(operation, cancel)?;
                return Err(reason);
            }
            Err(reason) => {
                if self.unanswered {
                    self.let_go(&press, &Live);
                }
                return Err(super::outcome(reason));
            }
        };
        let result = (|| {
            self.finish(operation, cancel)?;
            if !offer.confirmed(&reply, &target) {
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

#[test]
fn every_dispatch_requires_its_exact_read_origin_and_pin() {
    use DirectedProfile::{Bar, BarEditor, Handoff, HandoffEditor, Mcp, McpEditor};
    let profiles = [Mcp, McpEditor, Bar, BarEditor, Handoff, HandoffEditor];
    let identity = ("Notes", 11, 22);
    for issued in profiles {
        let proof = (issued, identity);
        for requested in profiles {
            let valid = requested == issued;
            let needs_pin = matches!(issued, Bar | BarEditor | Handoff | HandoffEditor);
            assert_eq!(same_origin(requested, proof, None), valid && !needs_pin);
            for pinned in profiles {
                let pin = Some((pinned, identity));
                assert_eq!(
                    same_origin(requested, proof, pin),
                    valid && needs_pin && issued == pinned
                );
            }
            for other in [("Mail", 11, 22), ("Notes", 12, 22), ("Notes", 11, 23)] {
                assert!(!same_origin(requested, proof, Some((issued, other))));
            }
        }
    }
}

#[cfg(test)]
mod tests;
