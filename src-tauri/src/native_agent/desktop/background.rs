//! A background capture never populates the foreground observation cache.
//! A separate approval and resolution are required even for an identical read.
use super::super::{background_drive, input_monitor, ocr};
use super::{check_cancel, protocol::Frame, visual, Action, Desktop, Driver, Image, Instant, Readout, Result, STALE};
use serde_json::Value;
use std::sync::{atomic::AtomicBool, Arc};

impl Desktop {
    pub(in crate::native_agent) fn read_background(
        &mut self,
        action: &Value,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<Value>> {
        let Action::Read(Some(app)) = Action::parse(action)? else {
            return Err(background_drive::REFUSAL);
        };
        if !background_drive::allows(action) || self.shared.is_some() || !input_monitor::armed() {
            return Err(background_drive::REFUSAL);
        }
        self.invalidate();
        check_cancel(cancel)?;
        input_monitor::before_dispatch()?;
        let driver = self.open_driver(cancel, Driver::connect_background)?;
        let start = Instant::now();
        let result = driver.capture_background(app, cancel);
        let (Frame { image, png, bytes }, window) = self.finish_request(result, cancel)?;
        check_cancel(cancel)?;
        input_monitor::before_dispatch()?;
        let serial = self.serial.checked_add(1).ok_or(STALE)?;
        let text = if action["view"] == "image" {
            None
        } else {
            let size = [image.width, image.height];
            let index = visual::Index::new(ocr::lines(&bytes, size)?, size)?;
            Some(index.render_background(app, serial, image.fingerprint()))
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

// Never hand an observation to the foreground driver. Only the pixels or
// numbered OCR labels that were returned to the client may be addressed.
pub(super) struct Observed {
    app: String,
    proof: super::driver::Directed,
    text: Option<visual::Index>,
    size: [u32; 2],
    image_shared: bool,
    hash: [u8; 32],
}

use super::protocol::Input;
use std::borrow::Cow;

// Keep the original request borrowed for raw pixels. A numbered OCR
// target is projected locally, never turned into a driver node.
struct Pointer<'a> {
    data: Cow<'a, Value>,
    sensitive: bool,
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
        });
    }
    if !image_shared {
        return Err(STALE);
    }
    Ok(Pointer {
        data: Cow::Borrowed(data),
        sensitive: true,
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

impl Observed {
    fn pointer<'a>(&self, data: &'a Value) -> Result<Pointer<'a>> {
        let pointer = resolve(&self.app, self.text.as_ref(), self.image_shared, data)?;
        self.proof.check()?;
        Ok(pointer)
    }
}

impl Desktop {
    pub(in crate::native_agent) fn directed_target(&self, data: &Value) -> Result<(String, bool)> {
        let observed = self.directed.as_ref().ok_or(STALE)?;
        if editor_request(&observed.app, observed.image_shared, data)?.is_some() {
            return Ok((observed.proof.editor_location()?, true));
        }
        let pointer = observed.pointer(data)?;
        Ok((pointer.location(observed.size)?, pointer.sensitive))
    }

    pub(in crate::native_agent) fn perform_directed(
        &mut self,
        data: &Value,
        editor_enabled: bool,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<Value>> {
        let previous = self.directed.take();
        self.invalidate();
        if self.shared.is_some() || !input_monitor::armed() {
            return Err(background_drive::DIRECTED_REFUSAL);
        }
        check_cancel(cancel)?;
        input_monitor::before_dispatch()?;
        if !background_drive::allows(data) {
            let previous = previous.ok_or(STALE)?;
            let editor = editor_request(&previous.app, previous.image_shared, data)?;
            let driver = self.driver.as_mut().ok_or(STALE)?;
            let result = if let Some(input) = editor {
                if !editor_enabled || self.background_pin.is_some() {
                    return Err(STALE);
                }
                driver.edit_directed(previous.proof, input, cancel)
            } else {
                let pointer = previous.pointer(data)?;
                let input = pointer.input(previous.size)?;
                driver.pointer_directed(previous.proof, input, cancel)
            };
            let after = self.finish_request(result, cancel)?;
            check_cancel(cancel)?;
            input_monitor::before_dispatch()?;
            // A delivery receipt proves dispatch only. Never treat a pixel
            // difference as success of the requested task or retry it.
            let note = if after.image.fingerprint() != &previous.hash {
                "The background window changed after dispatch. Read again to verify the result."
            } else {
                "No visible change after dispatch. Do not repeat the action. Read again to verify."
            };
            return Ok(vec![serde_json::json!({"type":"text","text":note})]);
        }
        let result = self.directed_read(data, false, editor_enabled, cancel)?;
        Ok(result.blocks(data["view"] == "tree"))
    }

    pub(in crate::native_agent) fn background_image(
        &mut self,
        data: &Value,
        cancel: &Arc<AtomicBool>,
    ) -> Result<(String, super::WindowImage)> {
        self.invalidate();
        if self.shared.is_some()
            || !input_monitor::armed()
            || data["view"] != "image"
            || !background_drive::allows(data)
        {
            return Err(STALE);
        }
        check_cancel(cancel)?;
        input_monitor::before_dispatch()?;
        let app = data["app"].as_str().ok_or(STALE)?;
        let out = self.directed_read(data, true, false, cancel)?;
        let image = super::WindowImage::checked(app, out.png, &out.bytes)?;
        Ok((out.label, image))
    }

    fn directed_read(
        &mut self,
        data: &Value,
        pin: bool,
        editor_enabled: bool,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Readout> {
        let Action::Read(Some(app)) = Action::parse(data)? else {
            return Err(STALE);
        };
        self.open_driver(cancel, Driver::connect_directed)?;
        let result = self.driver.as_mut().ok_or(STALE)?.capture_directed(
            app,
            self.background_pin.as_deref(),
            editor_enabled && !pin && data["view"] != "tree",
            cancel,
        );
        let (Frame { image, png, bytes }, proof) = self.finish_request(result, cancel)?;
        check_cancel(cancel)?;
        input_monitor::before_dispatch()?;
        let serial = self.serial.checked_add(1).ok_or(STALE)?;
        let size = [image.width, image.height];
        let text = if data["view"] == "image" {
            None
        } else {
            Some(visual::Index::new(ocr::lines(&bytes, size)?, size)?)
        };
        let mut label = text
            .as_ref()
            .map(|i| i.render_background(app, serial, image.fingerprint()))
            .unwrap_or_default();
        let image_shared = data["view"] != "tree";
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
        if pin && self.background_pin.is_none() {
            self.background_pin = Some(Box::new(proof.pin()));
        }
        self.directed = Some(Box::new(Observed {
            app: app.to_owned(),
            proof,
            text,
            size,
            image_shared,
            hash: *image.fingerprint(),
        }));
        Ok(Readout { label, png, bytes })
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
