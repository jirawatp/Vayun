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

struct Click {
    point: [i32; 2],
    button: &'static str,
    count: u8,
    sensitive: bool,
}

impl Observed {
    fn click(&self, data: &Value) -> Result<Click> {
        use super::protocol::Input;
        if data["app"].as_str() != Some(self.app.as_str()) {
            return Err(STALE);
        }
        let resolved;
        let (action, sensitive) = if let Some(element) = data.get("element") {
            let id = element.as_u64().ok_or(STALE)?;
            let text = self.text.as_ref().ok_or(STALE)?;
            let (projected, None) = visual::project(data, text.point(id)?)? else {
                return Err(STALE);
            };
            resolved = projected;
            (&resolved, text.sensitive(id)?)
        } else if self.image_shared {
            (data, true)
        } else {
            return Err(STALE);
        };
        let Action::Write(Some(_), Input::Click { x, y, count, button }) = Action::parse(action)? else {
            return Err(STALE);
        };
        if x < 0 || y < 0 || x as u32 >= self.size[0] || y as u32 >= self.size[1] {
            return Err(STALE);
        }
        self.proof.check()?;
        Ok(Click {
            point: [x, y],
            button,
            count,
            sensitive,
        })
    }
}

impl Desktop {
    pub(in crate::native_agent) fn directed_target(&self, data: &Value) -> Result<(String, bool)> {
        let Click {
            point: [x, y],
            sensitive,
            ..
        } = self.directed.as_ref().ok_or(STALE)?.click(data)?;
        Ok((format!("window pixel ({x}, {y})"), sensitive))
    }

    pub(in crate::native_agent) fn perform_directed(
        &mut self,
        data: &Value,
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
            let Click {
                point, button, count, ..
            } = previous.click(data)?;
            let driver = self.driver.as_mut().ok_or(STALE)?;
            let result = driver.click_directed(previous.proof, point, button, count, cancel);
            let after = self.finish_request(result, cancel)?;
            check_cancel(cancel)?;
            input_monitor::before_dispatch()?;
            // A posted click proves delivery only. Never treat a pixel
            // difference as success of the requested task or retry it.
            let note = if after.image.fingerprint() != &previous.hash {
                "The background window changed after dispatch. Read again to verify the result."
            } else {
                "No visible change after dispatch. Do not repeat the click. Read again to verify."
            };
            return Ok(vec![serde_json::json!({"type":"text","text":note})]);
        }
        let result = self.directed_read(data, false, cancel)?;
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
        let out = self.directed_read(data, true, cancel)?;
        let image = super::WindowImage::checked(app, out.png, &out.bytes)?;
        Ok((out.label, image))
    }

    fn directed_read(&mut self, data: &Value, pin: bool, cancel: &Arc<AtomicBool>) -> Result<Readout> {
        let Action::Read(Some(app)) = Action::parse(data)? else {
            return Err(STALE);
        };
        self.open_driver(cancel, Driver::connect_directed)?;
        let result = self
            .driver
            .as_mut()
            .ok_or(STALE)?
            .capture_directed(app, self.background_pin.as_deref(), cancel);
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

#[test]
fn background_captions_never_claim_focus_or_provide_a_global_input_target() {
    for only_text in [false, true] {
        let value = caption(Some("1 visual Text".into()), "Notes", [32, 48], only_text);
        assert_eq!(value.contains("32x48"), !only_text);
        assert!(value.starts_with("1 visual Text"));
        assert!(!value.contains("ownerForeground") && !value.contains("Desktop rectangle"));
    }
}
