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
