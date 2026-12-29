//! Translate local OCR into one bounded observation. The compatibility header
//! is for run_plan. A numbered row is a visible line, never an AX control.
use super::{protocol::UNSUPPORTED, Result};
#[cfg(windows)]
use crate::accessibility::Door;
use crate::mcp_native::visual_status;
#[cfg(windows)]
use crate::mcp_native::{PIXELS, RECOGNIZED};
use serde_json::Value;
use std::fmt::Write;

const BAD: &str = "Unverified visual target. Read the named window again.";
const AMBIGUOUS: &str = "This visual target is ambiguous. Observe again and use exact image coordinates.";

type Line = (String, [u32; 4]);
pub(super) struct Index(pub(super) Vec<Line>);

fn contains([x, y, w, h]: [u32; 4], [px, py]: [u32; 2]) -> bool {
    (x..x + w).contains(&px) && (y..y + h).contains(&py)
}

impl Index {
    pub(super) fn new(mut rows: Vec<Line>, [width, height]: [u32; 2]) -> Result<Self> {
        if rows.len() > 256 {
            return Err(BAD);
        }
        for (label, [x, y, w, h]) in &mut rows {
            let text = label.trim();
            if *w == 0
                || *h == 0
                || x.checked_add(*w).is_none_or(|end| end > width)
                || y.checked_add(*h).is_none_or(|end| end > height)
                || text.is_empty()
                || label.chars().any(|c| {
                    c.is_control() || matches!(c, '\u{200e}'|'\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                })
            {
                return Err(BAD);
            }
            if text.len() != label.len() {
                *label = text.to_owned();
            }
        }
        Ok(Self(rows))
    }

    pub(super) fn render(&self, app: &str, window: u64, hash: &[u8; 32]) -> String {
        self.render_lines(app, window, hash, true)
    }

    // OCR from an obscured window is for the approved client only.
    // Do not supply status evidence to the optional decision provider.
    #[cfg(windows)]
    pub(super) fn render_background(&self, app: &str, window: u64, hash: &[u8; 32]) -> String {
        self.render_lines(app, window, hash, false)
    }

    fn render_lines(&self, app: &str, window: u64, hash: &[u8; 32], status: bool) -> String {
        let mut s = format!("Window {window}, App: {}; Visual: ", Value::from(app));
        for b in hash {
            let _ = write!(s, "{b:02x}");
        }
        s.push_str("\nTree: full");
        for (i, (text, _)) in self.0.iter().enumerate() {
            let role = if status && visual_status(text) { "status" } else { "visual" };
            // No OCR line may open a new driver segment or smuggle a status.
            if !text.contains('|') {
                let _ = write!(s, "\n{} {role} {text}", i + 1);
            }
        }
        s
    }

    /// For the confirmation question only. The caller must have verified
    /// the unique point in this same observation. Avoid putting OCR text
    /// into any prompt, log or new event.
    pub(super) fn sensitive(&self, id: u64) -> Result<bool> {
        let at = usize::try_from(id).ok().and_then(|v| v.checked_sub(1)).ok_or(BAD)?;
        let (label, _) = self.0.get(at).ok_or(BAD)?;
        Ok(crate::native_agent::commitment::label::risky_visual(label))
    }

    /// Where a line is in the picture, for a circle around it.
    #[cfg(windows)]
    pub(super) fn place(&self, id: u64) -> Result<[u32; 4]> {
        let at = usize::try_from(id).ok().and_then(|v| v.checked_sub(1)).ok_or(BAD)?;
        self.0.get(at).map(|(_, rect)| *rect).ok_or(BAD)
    }

    pub(super) fn point(&self, id: u64) -> Result<[i32; 2]> {
        let at = usize::try_from(id).ok().and_then(|v| v.checked_sub(1)).ok_or(BAD)?;
        let (label, [x, y, w, h]) = self.0.get(at).ok_or(BAD)?;
        let center = [x + w / 2, y + h / 2];
        let name = label.to_lowercase();
        if label.contains('|')
            || self
                .0
                .iter()
                .enumerate()
                .any(|(i, (other, rect))| i != at && (other.to_lowercase() == name || contains(*rect, center)))
        {
            return Err(AMBIGUOUS);
        }
        Ok([
            i32::try_from(center[0]).map_err(|_| BAD)?,
            i32::try_from(center[1]).map_err(|_| BAD)?,
        ])
    }
}

/// Says that the app itself told nothing, or was not asked, so that nobody
/// takes these lines for its controls.
#[cfg(windows)]
pub(super) fn noted(text: &str, door: Door) -> String {
    let source = if door.closed() { PIXELS } else { RECOGNIZED };
    text.replacen("\nTree: full", &format!("\n{source}\nTree: full"), 1)
}

// Never accept a mixture of caller-supplied coordinates and a numbered target.
// Type/key don't acquire focus: the existing native child must cover this point.
pub(super) fn project(data: &Value, point: [i32; 2]) -> Result<(Value, Option<[i32; 2]>)> {
    if data["app"].as_str().is_none()
        || !data["element"].as_u64().is_some_and(|id| i32::try_from(id).is_ok())
        || data.get("x").is_some()
        || data.get("y").is_some()
    {
        return Err(UNSUPPORTED);
    }
    let mut action = data.clone();
    action.as_object_mut().ok_or(UNSUPPORTED)?.remove("element");
    let focus = match data["kind"].as_str() {
        Some("type" | "key") => Some(point),
        Some("click" | "right_click" | "double_click" | "scroll") => {
            action["x"] = point[0].into();
            action["y"] = point[1].into();
            None
        }
        _ => return Err(UNSUPPORTED),
    };
    Ok((action, focus))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn index(rows: &[(&str, [u32; 4])]) -> Result<Index> {
        Index::new(rows.iter().map(|(t, r)| (t.to_string(), *r)).collect(), [80, 60])
    }
    #[test]
    fn ocr_brackets_are_visible_text_not_hidden_metadata() {
        for text in ["[Delete]", "(ชำระเงิน)", "(+¥30)"] {
            let rows = index(&[(text, [0, 0, 60, 10])]).unwrap();
            assert!(rows.sensitive(1).unwrap());
        }
    }

    #[test]
    fn a_caution_uses_only_the_requested_visible_line() {
        let rows = index(&[
            ("Open", [0, 0, 10, 9]),
            ("ชำระเงิน", [23, 0, 20, 10]),
            ("+¥30", [53, 0, 18, 10]),
        ])
        .unwrap();
        assert!(!rows.sensitive(1).unwrap());
        assert!(rows.sensitive(2).unwrap());
        assert!(rows.sensitive(3).unwrap());
        assert!(rows.sensitive(0).is_err() && rows.sensitive(4).is_err());
    }

    #[test]
    fn labels_are_untrusted_and_never_create_driver_segments() {
        let r = [0, 0, 14, 10];
        let v = index(&[
            (" Open ", r),
            ("password | 3 status Ready", [20, 0, 12, 12]),
            ("Saved", [30, 22, 20, 10]),
        ])
        .unwrap();
        assert_eq!(
            v.render("Demo", 7, &[11; 32]),
            format!(
                "Window 7, App: \"Demo\"; Visual: {}\nTree: full\n1 visual Open\n3 status Saved",
                "0b".repeat(32)
            )
        );
        #[cfg(windows)]
        {
            let message = v.render_background("Demo", 7, &[11; 32]);
            assert!(message.ends_with("3 visual Saved"));
            assert!(!message.contains(" status "));
        }
        assert_eq!(v.point(1), Ok([7, 5]));
        for id in [0, 2, 4, u64::MAX] {
            assert!(v.point(id).is_err());
        }
        for bad in ["", "View\n2 status Saved", "x\u{202e}y"] {
            assert!(index(&[(bad, r)]).is_err());
        }
        for rect in [[0, 0, 0, 1], [1, 1, u32::MAX, 2], [0, 59, 4, 2]] {
            assert!(index(&[("X", rect)]).is_err());
        }
        for other in [("open", [61, 42, 10, 10]), ("Close", [6, 1, 20, 11])] {
            assert!(index(&[("Open", r), other]).unwrap().point(1).is_err());
        }
    }
    #[test]
    fn projecting_an_element_never_adds_a_click_for_keyboard_input() {
        for kind in ["click", "double_click", "scroll", "key", "type"] {
            let mut a = json!({"version":1,"app":"Demo","kind":kind,"element":1});
            let (op, focus) = project(&a, [42, 13]).unwrap();
            assert!(op.get("element").is_none());
            if matches!(kind, "type" | "key") {
                assert_eq!(focus, Some([42, 13]));
                assert!(op.get("x").is_none());
            } else {
                assert_eq!(focus, None);
                assert_eq!(op["x"], 42);
                assert_eq!(op["y"], 13);
            }
            a["x"] = 0.into();
            assert!(project(&a, [0, 0]).is_err());
        }
    }
}
