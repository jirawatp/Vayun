//! A background capture never populates the foreground observation cache.
//! A separate approval and resolution are required even for an identical read.
use super::super::{background_drive, input_monitor, ocr};
use super::{
    check_cancel,
    elements::{Act, List, Mark, Way},
    protocol::Frame,
    visual, Access, Action, Desktop, DirectedProfile, Driver, Image, Instant, Readout, Result, STALE,
};
use serde_json::Value;
use std::sync::{atomic::AtomicBool, Arc};

impl Desktop {
    pub(in crate::native_agent) fn read_background(
        &mut self,
        action: &Value,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<Value>> {
        if self.door.closed() {
            return Err(PIXELS);
        }
        let Action::Read(Some(app)) = Action::parse(action)? else {
            return Err(background_drive::REFUSAL);
        };
        if !background_drive::allows(action)
            || self.shared.is_some()
            || self.background_pin.is_some()
            || !input_monitor::armed()
        {
            return Err(background_drive::REFUSAL);
        }
        self.invalidate();
        check_cancel(cancel)?;
        input_monitor::before_dispatch()?;
        let driver = self.open_driver(cancel, Access::Background)?;
        let start = Instant::now();
        let result = driver.capture_background(app, cancel);
        let (Frame { image, png, bytes }, window, target) = self.finish_request(result, cancel)?;
        check_cancel(cancel)?;
        input_monitor::before_dispatch()?;
        let serial = self.serial.checked_add(1).ok_or(STALE)?;
        let text = if action["view"] == "image" {
            None
        } else {
            let (_, text) = self.read_text(action, app, serial, (&target, &image, &bytes), cancel)?;
            Some(text)
        };
        let readout = Readout {
            label: caption(text, app, [image.width, image.height], action["view"] == "tree"),
            png,
            bytes,
        };
        check_cancel(cancel)?;
        window.check(&image)?;
        Image::fresh(start)?;
        input_monitor::before_dispatch()?;
        self.serial = serial;
        Ok(readout.blocks(action["view"] == "tree"))
    }
}

/// No request gets this far. The route refuses it, and so does the worker.
pub(super) const PIXELS: &str =
    "Visible pixels only is on, so no window in the background is read or used. No input was sent.";

const NO_TEXT_BOX: &str = "The app reports no text box here, so nothing can be typed into one. No input was sent.";

/// What a text read numbered.
enum Numbers {
    Lines(visual::Index),
    Controls(List),
}

// Never hand an observation to the foreground driver. Only the pixels or
// numbered labels that were returned to the client may be addressed.
pub(super) struct Observed {
    app: String,
    proof: super::driver::Directed,
    text: Option<Numbers>,
    image: Image,
    image_shared: bool,
}

impl Observed {
    /// The controls that go with the picture of this window.
    pub(super) fn beside(&self) -> Option<super::WindowList> {
        match &self.text {
            Some(Numbers::Controls(list)) if self.image_shared => Some(list.beside(&self.app, &self.image)),
            _ => None,
        }
    }
}

use super::protocol::Input;
use std::borrow::Cow;

// Keep the original request borrowed for raw pixels. A numbered OCR
// target is projected locally, never turned into a driver node.
struct Pointer<'a> {
    data: Cow<'a, Value>,
    sensitive: bool,
    /// The control it is meant for, and its words for the question.
    control: Option<(Mark, String)>,
}

fn resolve<'a>(app: &str, text: Option<&visual::Index>, image_shared: bool, data: &'a Value) -> Result<Pointer<'a>> {
    if data["app"].as_str() != Some(app) {
        return Err(STALE);
    }
    if let Some(element) = data.get("element") {
        let id = element.as_u64().ok_or(STALE)?;
        let text = text.ok_or(STALE)?;
        let (projected, None) = visual::project(data, text.point(id)?)? else {
            return Err(STALE);
        };
        return Ok(Pointer {
            data: Cow::Owned(projected),
            sensitive: text.sensitive(id)?,
            control: None,
        });
    }
    if !image_shared {
        return Err(STALE);
    }
    Ok(Pointer {
        data: Cow::Borrowed(data),
        sensitive: true,
        control: None,
    })
}

impl Pointer<'_> {
    fn input(&self, [width, height]: [u32; 2]) -> Result<Input<'_>> {
        let Action::Write(Some(_), input) = Action::parse(&self.data)? else {
            return Err(STALE);
        };
        let inside = |[x, y]: [i32; 2]| x >= 0 && y >= 0 && (x as u32) < width && (y as u32) < height;
        match &input {
            Input::Click { x, y, .. } if inside([*x, *y]) => Ok(input),
            Input::Scroll { at, .. } if inside(*at) => Ok(input),
            Input::Drag { from, to } if inside(*from) && inside(*to) && from != to => Ok(input),
            _ => Err(STALE),
        }
    }

    fn location(&self, size: [u32; 2]) -> Result<String> {
        if let Some((_, words)) = &self.control {
            return self.input(size).map(|_| words.clone());
        }
        match self.input(size)? {
            Input::Click { x, y, .. } | Input::Scroll { at: [x, y], .. } => Ok(format!("window pixel ({x}, {y})")),
            Input::Drag {
                from: [x, y],
                to: [end_x, end_y],
            } => Ok(format!("window pixels ({x}, {y}) to ({end_x}, {end_y})")),
            _ => Err(STALE),
        }
    }
}

// Editor requests never use a pointer, a numbered OCR row, a global
// target, or a window for which the client received only a text read.
fn editor_request<'a>(app: &str, image_shared: bool, data: &'a Value) -> Result<Option<Input<'a>>> {
    if !matches!(data["kind"].as_str(), Some("type" | "key")) {
        return Ok(None);
    }
    if !image_shared || data["app"].as_str() != Some(app) || !Desktop::supports_editor(data) {
        return Err(STALE);
    }
    let Action::Write(Some(_), input) = Action::parse(data)? else {
        return Err(STALE);
    };
    Ok(Some(input))
}

enum Request<'a> {
    Pointer(Pointer<'a>),
    Editor(Input<'a>),
    /// Windows hands the action to the app.
    Control {
        mark: Mark,
        act: Act,
        words: String,
        sensitive: bool,
    },
    /// The focused text box, named by its number.
    Field {
        mark: Mark,
        input: Input<'a>,
        words: String,
    },
}

/// An input to one listed control of a covered window. Its focus never moves.
fn control<'a>(
    profile: DirectedProfile,
    app: &str,
    list: &List,
    image: &Image,
    data: &'a Value,
) -> Result<Request<'a>> {
    if data["app"].as_str() != Some(app) || !super::elements::shape(data) {
        return Err(STALE);
    }
    let aim = list.aim(data, image)?;
    let (words, sensitive) = (list.describe(&aim, true), list.sensitive(&aim));
    let mark = aim.mark;
    match aim.way {
        Way::Act(act) => Ok(Request::Control {
            mark,
            act,
            words,
            sensitive,
        }),
        Way::Point(at) => {
            let (projected, None) = visual::project(data, at)? else {
                return Err(STALE);
            };
            Ok(Request::Pointer(Pointer {
                data: Cow::Owned(projected),
                sensitive,
                control: Some((mark, words)),
            }))
        }
        Way::Keys { .. } => {
            if !profile.editor() {
                return Err(STALE);
            }
            let kind = data["kind"].as_str().unwrap_or_default();
            let text = data["text"].as_str().ok_or(STALE)?;
            if !background_drive::editor_input(kind, text) {
                return Err(super::protocol::UNSUPPORTED);
            }
            let input = match kind {
                "type" => Input::Type(text),
                "key" => Input::Key(super::keys::Chord::parse(text)?.driver()),
                _ => return Err(STALE),
            };
            Ok(Request::Field { mark, input, words })
        }
    }
}

/// A click or scroll at one recognized line, for a planner without pictures.
fn line<'a>(app: &str, lines: &visual::Index, data: &'a Value) -> Result<Request<'a>> {
    match data["kind"].as_str() {
        _ if data.get("element").is_none() => Err(STALE),
        Some("click" | "right_click" | "double_click" | "scroll") => {
            resolve(app, Some(lines), false, data).map(Request::Pointer)
        }
        Some("type" | "key") => Err(NO_TEXT_BOX),
        _ => Err(STALE),
    }
}

fn request<'a>(
    profile: DirectedProfile,
    app: &str,
    text: Option<&visual::Index>,
    image_shared: bool,
    data: &'a Value,
) -> Result<Request<'a>> {
    // Pinned planners receive only pixels. Never resolve a numbered MCP label
    // or promote a text-only observation into an image for the planner.
    if profile.pinned() && (!image_shared || text.is_some() || data.get("element").is_some()) {
        return Err(STALE);
    }
    if let Some(input) = editor_request(app, image_shared, data)? {
        return profile.editor().then_some(Request::Editor(input)).ok_or(STALE);
    }
    if !matches!(
        data["kind"].as_str(),
        Some("click" | "right_click" | "double_click" | "scroll" | "drag")
    ) {
        return Err(STALE);
    }
    resolve(app, text, image_shared, data).map(Request::Pointer)
}

impl Observed {
    fn request<'a>(
        &self,
        profile: DirectedProfile,
        pin: Option<&super::driver::Pin>,
        data: &'a Value,
    ) -> Result<Request<'a>> {
        self.proof.check_origin(profile, pin)?;
        let lines = match &self.text {
            Some(Numbers::Controls(list)) if data.get("element").is_some() => {
                let request = control(profile, &self.app, list, &self.image, data)?;
                self.proof.check()?;
                return Ok(request);
            }
            // Only the list of a planner gets here with a pinned window.
            Some(Numbers::Lines(lines)) if profile.pinned() => {
                let request = line(&self.app, lines, data)?;
                self.proof.check()?;
                return Ok(request);
            }
            Some(Numbers::Lines(lines)) => Some(lines),
            _ => None,
        };
        let request = request(profile, &self.app, lines, self.image_shared, data)?;
        if matches!(request, Request::Pointer(_)) {
            self.proof.check()?;
        }
        Ok(request)
    }

    fn size(&self) -> [u32; 2] {
        [self.image.width, self.image.height]
    }
}

impl Desktop {
    pub(in crate::native_agent) fn directed_target(
        &self,
        data: &Value,
        profile: DirectedProfile,
    ) -> Result<(String, bool)> {
        #[cfg(test)]
        if let Some(script) = &self.script {
            return match data.get("element") {
                Some(_) => script.row(data),
                None => Ok(("window pixel (0, 0)".into(), false)),
            };
        }
        let observed = self.directed.as_ref().ok_or(STALE)?;
        match observed.request(profile, self.background_pin.as_deref(), data)? {
            Request::Editor(_) => Ok((observed.proof.editor_location()?, true)),
            Request::Pointer(pointer) => Ok((pointer.location(observed.size())?, pointer.sensitive)),
            Request::Control { words, sensitive, .. } => Ok((words, sensitive)),
            Request::Field { mark, words, .. } => {
                observed.proof.holds_editor(mark.rect)?;
                Ok((format!("{words}. {}", observed.proof.editor_location()?), true))
            }
        }
    }

    /// What the app is asked for if Windows hands it this click, for the
    /// question. `None`: it is a pointer or keyboard input.
    pub(in crate::native_agent) fn directed_act(&self, data: &Value, profile: DirectedProfile) -> Option<&'static str> {
        #[cfg(test)]
        if let Some(script) = &self.script {
            return script.control;
        }
        let observed = self.directed.as_ref()?;
        match observed.request(profile, self.background_pin.as_deref(), data) {
            Ok(Request::Control { act, .. }) => Some(act.noun()),
            _ => None,
        }
    }

    /// For run_plan. The window of the last approved text read, if it is still
    /// that window. No other window is looked up.
    pub(in crate::native_agent) fn background_window(&self, app: &str, profile: DirectedProfile) -> Result<String> {
        let observed = self.directed.as_ref().ok_or(STALE)?;
        if self.shared.is_some() || observed.app != app || observed.text.is_none() {
            return Err(STALE);
        }
        observed.proof.check_origin(profile, self.background_pin.as_deref())?;
        observed.proof.check()?;
        Ok(format!("app=0 window={} background", self.serial))
    }

    pub(in crate::native_agent) fn perform_directed(
        &mut self,
        data: &Value,
        profile: DirectedProfile,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<Value>> {
        #[cfg(test)]
        if let Some(script) = &mut self.script {
            return script.background().act(data);
        }
        let previous = self.directed.take();
        self.invalidate();
        if self.shared.is_some() || !input_monitor::armed() {
            return Err(background_drive::DIRECTED_REFUSAL);
        }
        check_cancel(cancel)?;
        input_monitor::before_dispatch()?;
        if !background_drive::allows(data) {
            input_monitor::settle(cancel)?;
            let previous = previous.ok_or(STALE)?;
            let pin = self.background_pin.as_deref();
            let request = previous.request(profile, pin, data)?;
            let size = previous.size();
            let before = *previous.image.fingerprint();
            let driver = self.driver.as_mut().ok_or(STALE)?;
            let target = previous.proof.binding().clone();
            let mut shown = false;
            let prove = |driver: &mut Driver, mark: &Mark, focused| driver.prove(&target, mark, focused, cancel);
            let result = match request {
                Request::Control { mark, act, .. } => driver
                    .act_directed(previous.proof, profile, pin, (&mark, act), cancel)
                    .map(|(frame, confirmed)| {
                        shown = confirmed;
                        frame
                    }),
                Request::Pointer(ref pointer) => {
                    let proved = pointer
                        .control
                        .as_ref()
                        .map_or(Ok(()), |(mark, _)| prove(driver, mark, false));
                    proved.and_then(|()| {
                        driver.dispatch_directed(previous.proof, profile, pin, pointer.input(size)?, cancel)
                    })
                }
                Request::Field { mark, input, .. } => previous
                    .proof
                    .holds_editor(mark.rect)
                    .and_then(|()| prove(driver, &mark, false))
                    .and_then(|()| driver.dispatch_directed(previous.proof, profile, pin, input, cancel)),
                Request::Editor(input) => driver.dispatch_directed(previous.proof, profile, pin, input, cancel),
            };
            let after = self.finish_request(result, cancel)?;
            check_cancel(cancel)?;
            input_monitor::before_dispatch()?;
            // A delivery receipt proves dispatch only. Never treat a pixel
            // difference as success of the requested task or retry it.
            let note = if shown {
                "Windows reports that the control now has the requested state. Read again to verify the result."
            } else if after.image.fingerprint() != &before {
                "The background window changed after dispatch. Read again to verify the result."
            } else {
                "No visible change after dispatch. Do not repeat the action. Read again to verify."
            };
            return Ok(vec![serde_json::json!({"type":"text","text":note})]);
        }
        if profile.pinned() || self.background_pin.is_some() {
            return Err(STALE);
        }
        let result = self.directed_read(data, profile, cancel)?;
        Ok(result.blocks(data["view"] == "tree"))
    }

    pub(in crate::native_agent) fn background_image(
        &mut self,
        data: &Value,
        profile: DirectedProfile,
        cancel: &Arc<AtomicBool>,
    ) -> Result<(String, super::WindowImage)> {
        #[cfg(test)]
        if let Some(script) = &mut self.script {
            assert!(profile.pinned());
            return script.background().image(data);
        }
        self.invalidate();
        if !profile.pinned()
            || self.shared.is_some()
            || !input_monitor::armed()
            || data["view"] != "image"
            || !background_drive::allows(data)
        {
            return Err(STALE);
        }
        check_cancel(cancel)?;
        input_monitor::before_dispatch()?;
        let app = data["app"].as_str().ok_or(STALE)?;
        let out = self.directed_read(data, profile, cancel)?;
        let image = super::WindowImage::checked(app, out.png, &out.bytes).inspect_err(|_| self.invalidate())?;
        Ok((out.label, image))
    }

    /// The same window for a planner whose model gets no picture: the proof,
    /// the pin and the checks are those of `background_image`.
    pub(in crate::native_agent) fn covered_list(
        &mut self,
        data: &Value,
        profile: DirectedProfile,
        cancel: &Arc<AtomicBool>,
    ) -> Result<super::WindowList> {
        #[cfg(test)]
        if let Some(script) = &mut self.script {
            assert!(profile.pinned());
            return script.background().list(data);
        }
        self.invalidate();
        if !profile.pinned()
            || self.shared.is_some()
            || !input_monitor::armed()
            || data["view"] != "tree"
            || data.get("full").is_some()
            || !background_drive::allows(data)
        {
            return Err(STALE);
        }
        check_cancel(cancel)?;
        input_monitor::before_dispatch()?;
        self.directed_read(data, profile, cancel)?;
        let observed = self.directed.as_ref().ok_or(STALE)?;
        match &observed.text {
            Some(Numbers::Controls(list)) => Ok(list.brief(&observed.app, &observed.image)),
            Some(Numbers::Lines(lines)) => Ok(lines.brief(&observed.app, &observed.image, self.door)),
            None => Err(STALE),
        }
    }

    fn directed_read(&mut self, data: &Value, profile: DirectedProfile, cancel: &Arc<AtomicBool>) -> Result<Readout> {
        if self.door.closed() {
            return Err(PIXELS);
        }
        let Action::Read(Some(app)) = Action::parse(data)? else {
            return Err(STALE);
        };
        let image_shared = data["view"] != "tree";
        let prior = self.background_pin.as_deref().map(super::driver::Pin::origin);
        // A planner has one kind of evidence. Its two callers check which.
        let evidence = image_shared || profile.pinned();
        if !profile.permits_read(app, evidence, prior) {
            return Err(STALE);
        }
        self.open_driver(cancel, Access::Directed)?;
        let result = self.driver.as_mut().ok_or(STALE)?.capture_directed(
            app,
            profile,
            self.background_pin.as_deref(),
            evidence,
            cancel,
        );
        let (Frame { image, png, bytes }, proof) = self.finish_request(result, cancel)?;
        check_cancel(cancel)?;
        input_monitor::before_dispatch()?;
        let serial = self.serial.checked_add(1).ok_or(STALE)?;
        let size = [image.width, image.height];
        let (text, mut label) = if data["view"] == "image" {
            let list = match self.beside {
                true => self.list(proof.binding(), cancel),
                false => Ok(None),
            };
            let list = self.finish_request(list, cancel)?;
            (list.map(Numbers::Controls), String::new())
        } else {
            let read = self.read_text(data, app, serial, (proof.binding(), &image, &bytes), cancel);
            // An ordinary failure to recognize text leaves the driver running.
            let nothing = read.is_err() && profile.pinned() && self.driver.is_some();
            let read = read.map_err(|reason| if nothing { super::UNREADABLE } else { reason })?;
            (Some(read.0), read.1)
        };
        if image_shared {
            if !label.is_empty() {
                label.push('\n');
            }
            label.push_str(&format!(
                "Background window of {}, {}x{} px. Use window pixels.",
                Value::from(app),
                size[0],
                size[1]
            ));
        }
        check_cancel(cancel)?;
        proof.check()?;
        input_monitor::before_dispatch()?;
        self.serial = serial;
        if profile.pinned() && self.background_pin.as_deref().is_none_or(super::driver::Pin::changed) {
            self.background_pin = Some(Box::new(proof.pin()?));
        }
        proof.check_origin(profile, self.background_pin.as_deref())?;
        self.directed = Some(Box::new(Observed {
            app: app.to_owned(),
            proof,
            text,
            image,
            image_shared,
        }));
        Ok(Readout { label, png, bytes })
    }
}

impl Desktop {
    /// The controls of the captured window, or the text in its picture.
    fn read_text(
        &mut self,
        data: &Value,
        app: &str,
        serial: u64,
        (target, image, bytes): (&Value, &Image, &[u8]),
        cancel: &Arc<AtomicBool>,
    ) -> Result<(Numbers, String)> {
        let list = self.list(target, cancel);
        let list = self.finish_request(list, cancel)?;
        let half = list
            .as_ref()
            .is_some_and(|list| data["view"] == "tree" && list.falls_short(data["full"] == true));
        let listed = |list: List| {
            let text = list.render(app, serial, image, true);
            (Numbers::Controls(list), text)
        };
        if !half {
            if let Some(list) = list {
                return Ok(listed(list));
            }
        }
        let size = [image.width, image.height];
        let lines = ocr::lines(bytes, size, &|| check_cancel(cancel).is_err());
        check_cancel(cancel)?;
        match lines.and_then(|lines| visual::Index::new(lines, size)) {
            Ok(index) => {
                let mut text = index.render_background(app, serial, image.fingerprint());
                if self.driver.as_ref().is_some_and(Driver::lists) {
                    text = visual::noted(&text, self.door);
                }
                Ok((Numbers::Lines(index), text))
            }
            // Only a list with a gap, but better than nothing.
            Err(reason) => list.map(listed).ok_or(reason),
        }
    }
}

fn caption(text: Option<String>, app: &str, [w, h]: [u32; 2], only_text: bool) -> String {
    let mut label = text.unwrap_or_default();
    if !only_text {
        if !label.is_empty() {
            label.push('\n');
        }
        label.push_str(&format!(
            "Read-only window image of {}, {w}x{h} px. No input available.",
            Value::from(app)
        ));
    }
    label
}

#[cfg(test)]
mod pointer_tests {
    use super::*;
    use serde_json::json;

    const SIZE: [u32; 2] = [80, 60];

    #[test]
    fn an_editor_profile_requires_an_app_image_and_a_permitted_edit() {
        use DirectedProfile::{Bar, BarEditor, Handoff, HandoffEditor, Mcp, McpEditor};
        let edits = [
            json!({"version":1,"kind":"type","app":"Notes","text":"สวัสดี"}),
            json!({"version":1,"kind":"key","app":"Notes","text":"ArrowLeft"}),
        ];
        let enter = json!({"version":1,"kind":"key","app":"Notes","text":"Enter"});
        for profile in [Mcp, McpEditor, Bar, BarEditor, Handoff, HandoffEditor] {
            for edit in &edits {
                let approved = request(profile, "Notes", None, true, edit);
                assert_eq!(
                    matches!(approved, Ok(Request::Editor(_))),
                    matches!(profile, McpEditor | BarEditor | HandoffEditor)
                );
                assert!(request(profile, "Notes", None, false, edit).is_err());
                assert!(request(profile, "Mail", None, true, edit).is_err());
            }
            assert!(request(profile, "Notes", None, true, &enter).is_err());
        }
    }

    #[test]
    fn a_bar_gesture_cannot_address_a_numbered_mcp_label() {
        use DirectedProfile::{Bar, BarEditor, Handoff, HandoffEditor, Mcp, McpEditor};
        let rows = visual::Index::new(vec![("Next".into(), [30, 20, 10, 10])], SIZE).unwrap();
        let label = json!({"version":1,"kind":"click","app":"Notes","element":1});
        let pixels = json!({"version":1,"kind":"click","app":"Notes","x":20,"y":15});
        for profile in [Mcp, McpEditor, Bar, BarEditor, Handoff, HandoffEditor] {
            assert!(matches!(
                request(profile, "Notes", None, true, &pixels),
                Ok(Request::Pointer(_))
            ));
            assert!(request(profile, "Notes", None, false, &pixels).is_err());
            for image in [true, false] {
                let action = request(profile, "Notes", Some(&rows), image, &label);
                if matches!(profile, Mcp | McpEditor) {
                    assert!(matches!(action, Ok(Request::Pointer(_))));
                } else {
                    assert!(action.is_err());
                }
            }
        }
    }

    #[test]
    fn a_new_read_cannot_reuse_another_planners_pin_even_for_the_same_app() {
        use DirectedProfile::{Bar, BarEditor, Handoff, HandoffEditor, Mcp, McpEditor};
        let profiles = [Mcp, McpEditor, Bar, BarEditor, Handoff, HandoffEditor];
        for requested in profiles {
            let mcp = matches!(requested, Mcp | McpEditor);
            assert!(requested.permits_read("Notes", true, None));
            assert_eq!(requested.permits_read("Notes", false, None), mcp);
            for prior in profiles {
                let pin = Some((prior, "Notes"));
                assert_eq!(requested.permits_read("Notes", true, pin), !mcp && prior == requested);
                assert!(!requested.permits_read("Notes", false, pin));
                assert!(!requested.permits_read("Mail", true, pin));
            }
        }
    }

    #[test]
    fn both_handoff_profiles_require_their_own_image_for_scroll_and_drag() {
        let drag = json!({"version":1,"kind":"drag","app":"Notes","x":0,"y":1,"end_x":79,"end_y":59});
        let scroll = json!({"version":1,"kind":"scroll","app":"Notes","x":79,"y":59,"direction":"down","pages":0.5});
        let rows = visual::Index::new(vec![("Next".into(), [30, 20, 10, 10])], SIZE).unwrap();
        for profile in [DirectedProfile::Handoff, DirectedProfile::HandoffEditor] {
            for data in [&drag, &scroll] {
                assert!(request(profile, "Notes", None, false, data).is_err());
                assert!(request(profile, "Notes", Some(&rows), true, data).is_err());
                assert!(request(profile, "Mail", None, true, data).is_err());
                let Ok(Request::Pointer(pointer)) = request(profile, "Notes", None, true, data) else {
                    panic!("Expected a pinned Handoff pointer");
                };
                assert!(pointer.input(SIZE).is_ok());
                assert!(pointer.input([79, 60]).is_err());
                assert!(pointer.input([80, 59]).is_err());
            }
        }
    }

    #[test]
    fn pointer_scope_rechecks_both_drag_endpoints_and_the_wheel_anchor() {
        let drag = json!({"version":1,"kind":"drag","app":"Notes","x":0,"y":1,"end_x":79,"end_y":59});
        let scroll = json!({"version":1,"kind":"scroll","app":"Notes","x":79,"y":59,"direction":"down","pages":0.5});
        for request in [&drag, &scroll] {
            assert!(resolve("Mail", None, true, request).is_err());
            assert!(resolve("Notes", None, false, request).is_err());
            let p = resolve("Notes", None, true, request).unwrap();
            assert!(p.sensitive);
            assert!(p.location(SIZE).unwrap().contains("(79, 59)"));
            assert!(p.input([79, 60]).is_err());
            assert!(p.input([80, 59]).is_err());
            assert!(p.input(SIZE).is_ok());
        }
        let invalid = |v: &Value| resolve("Notes", None, true, v).is_ok_and(|p| p.input(SIZE).is_err());
        for (key, bad) in [("x", -1), ("x", 80), ("y", 60), ("end_x", -5), ("end_y", 60)] {
            let mut other = drag.clone();
            other[key] = json!(bad);
            assert!(invalid(&other));
        }
        for value in [json!(0), json!(10.01), json!(-0.5), json!("1")] {
            let mut other = scroll.clone();
            other["pages"] = value;
            assert!(invalid(&other));
        }
        for kind in ["type", "key"] {
            assert!(invalid(&json!({"version":1,"kind":kind,"app":"Notes","text":"a"})));
        }
    }

    #[test]
    fn edits_are_bound_to_an_approved_image_not_a_numbered_label() {
        let type_text = json!({"version":1,"kind":"type","app":"Notes","text":"สวัสดี"});
        let key = json!({"version":1,"kind":"key","app":"Notes","text":"ArrowLeft"});
        for data in [type_text, key] {
            assert!(editor_request("Notes", true, &data).unwrap().is_some());
            assert!(editor_request("Notes", false, &data).is_err());
            assert!(editor_request("Mail", true, &data).is_err());
            for (k, v) in [
                ("x", json!(1)),
                ("element", json!(1)),
                ("app", Value::Null),
                ("foreground", json!(true)),
                ("text", json!("")),
            ] {
                let mut bad = data.clone();
                bad[k] = v;
                assert!(editor_request("Notes", true, &bad).is_err(), "{k}");
            }
        }
        assert!(editor_request("Notes", true, &json!({"kind":"click"}))
            .unwrap()
            .is_none());
    }

    #[test]
    fn a_scroll_uses_only_the_label_the_caller_saw() {
        let rows = visual::Index::new(vec![("Next".into(), [30, 20, 10, 10])], SIZE).unwrap();
        let mut data = json!({"version":1,"kind":"scroll","direction":"up","element":1,"app":"Notes"});
        assert!(resolve("Notes", None, true, &data).is_err());
        let p = resolve("Notes", Some(&rows), false, &data).unwrap();
        let Input::Scroll { at, direction, pages } = p.input(SIZE).unwrap() else {
            panic!()
        };
        assert_eq!(at, rows.point(1).unwrap());
        assert_eq!((direction, pages), ("up", 1.0));
        data["element"] = json!(2);
        assert!(resolve("Notes", Some(&rows), true, &data).is_err());
        data["element"] = json!(1);
        data["x"] = json!(1);
        assert!(resolve("Notes", Some(&rows), true, &data).is_err());
    }
}

#[test]
fn background_captions_never_claim_focus_or_provide_a_global_input_target() {
    for only_text in [false, true] {
        let value = caption(Some("1 visual Text".into()), "Notes", [32, 48], only_text);
        assert_eq!(value.contains("32x48"), !only_text);
        assert!(value.starts_with("1 visual Text"));
        assert!(!value.contains("ownerForeground") && !value.contains("Desktop rectangle"));
    }
}
