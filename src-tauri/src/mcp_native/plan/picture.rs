//! Bind a visual choice to one on-screen window and its exact PNG. Delivery IDs
//! may change between reads. Neither the caption nor the image goes into a plan result.
use crate::remote::vision::caption_matches;
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::digest::{digest, SHA256};
use serde_json::Value;

const MAX_ENCODED: usize = 6 * 1024 * 1024;
const MAX_CAPTION: usize = 128 * 1024;
// caption_matches already requires a unique dimension line. Keep the
// stricter canonical spelling, including the Unicode word boundary after px.
fn dimensions(caption: &str) -> Option<(u32, u32)> {
    let row = caption.lines().find_map(|s| s.strip_prefix("Image: window "))?;
    let (size, suffix) = row.split_once(" px")?;
    if suffix.chars().next().is_some_and(regex_syntax::is_word_character) {
        return None;
    }
    let (w, h) = size.split_once('x')?;
    let number = |s: &str| {
        if !(1..=4).contains(&s.len()) || s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse().ok()
    };
    Some((number(w)?, number(h)?))
}

#[derive(PartialEq, Eq)]
pub(super) struct Fingerprint {
    pub(super) title: String,
    pub(super) sha256: [u8; 32],
}

fn window_title<'a>(caption: &'a str, app: &str, window: u64) -> Option<&'a str> {
    // The app checks the sampled visibility, mapping, app name and all references.
    // Also bind the window number to the preceding tree and reject conflicting headers.
    if !caption_matches(caption, app) || caption.contains(['\u{0085}', '\u{2028}', '\u{2029}']) {
        return None;
    }
    let mut header = None;
    for line in caption.lines() {
        if line.contains('\r') {
            return None;
        }
        if let Some(name) = line.strip_prefix("App: ") {
            let name = serde_json::from_str::<String>(name.strip_suffix('.').unwrap_or(name)).ok()?;
            if name.to_lowercase() != app.to_lowercase() {
                return None;
            }
        }
        if let Some(row) = line.strip_prefix("Window ").filter(|s| s.starts_with(char::is_numeric)) {
            if header.replace(row).is_some() {
                return None;
            }
        }
    }
    let (heading, _) = header?.rsplit_once(", App: ")?;
    let suffix = heading.strip_prefix(&window.to_string())?;
    if suffix.is_empty() {
        return Some("");
    }
    suffix.strip_prefix(": \"")?.strip_suffix('"')
}

pub(super) fn fingerprint(reply: &Value, app: &str, window: u64) -> Option<Fingerprint> {
    if reply["dir"] != "reply" || reply["type"] != "step_result" || !super::ran(reply) {
        return None;
    }
    let mut caption = String::new();
    let mut image = None;
    for block in reply["content"].as_array()? {
        match block["type"].as_str()? {
            "text" => {
                let text = block["text"].as_str()?;
                if text.len() >= MAX_CAPTION - caption.len() {
                    return None;
                }
                caption.push_str(text);
                caption.push('\n');
            }
            "image" if image.is_none() && block["mimeType"] == "image/png" => {
                image = Some(block["data"].as_str()?);
            }
            _ => return None,
        }
    }
    let encoded = image.filter(|s| !s.is_empty() && s.len() <= MAX_ENCODED)?;
    let title = window_title(&caption, app, window)?;
    let (width, height) = dimensions(&caption)?;
    let png = STANDARD.decode(encoded).ok()?;
    if !crate::decision::valid_png(&png)
        || width != u32::from_be_bytes(png[16..20].try_into().ok()?)
        || height != u32::from_be_bytes(png[20..24].try_into().ok()?)
    {
        return None;
    }
    Some(Fingerprint {
        title: title.to_owned(),
        sha256: digest(&SHA256, &png).as_ref().try_into().ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dimensions_preserve_the_original_unicode_boundaries() {
        let pattern = regex::Regex::new(r"(?m)^Image: window ([1-9][0-9]{0,3})x([1-9][0-9]{0,3}) px\b").unwrap();
        for size in ["1x1", "9999x9999", "0x1", "+1x3", "01x1", "12x3x4", "1x10000", "1x๔"] {
            for tail in ["", " note", ".", "2", "ข", "_", "\u{301}", "日", "🙂", "\r\n"] {
                let text = format!("before\nImage: window {size} px{tail}\nrest");
                let expected = pattern
                    .captures(&text)
                    .map(|m| (m[1].parse().unwrap(), m[2].parse().unwrap()));
                assert_eq!(dimensions(&text), expected);
            }
        }
    }

    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    const HEADER: &str = "Window 0: \"Draft\", App: \"Notes\"; computer.app('instance:1').read(window=0).\n\
        Image: Window 0\nImage note (Window 0): Window state (independent samples during capture): onScreen=true;";
    const CAPTION: &str = "Image 1.1\nImage: window 1x1 px\nWindow reference: 0";

    fn reply(header: &str, caption: &str) -> Value {
        json!({"dir":"reply", "type":"step_result", "outcome":"ran", "note":"", "is_error":false,
            "content":[{"type":"text", "text":header}, {"type":"text", "text":caption},
                       {"type":"image", "mimeType":"image/png", "data":PNG}]})
    }

    #[test]
    fn compares_title_and_png_across_different_deliveries() {
        let first = fingerprint(&reply(HEADER, CAPTION), "Notes", 0).unwrap();
        let later = reply(HEADER, &CAPTION.replace("1.1", "4.2"));
        assert!(first == fingerprint(&later, "notes", 0).unwrap());
        let single = "Image: window 1x1 px\nWindow 0: \"Draft\", App: Notes\nWindow state (sample): onScreen=true.";
        assert!(first == fingerprint(&reply(single, ""), "Notes", 0).unwrap());
        let renamed = reply(&HEADER.replace("Draft", "New"), CAPTION);
        assert!(first != fingerprint(&renamed, "Notes", 0).unwrap());
        let mut changed = later.clone();
        changed["content"][2]["data"] =
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNgYAAAAAMAASsJTYQAAAAASUVORK5CYII=".into();
        assert!(first != fingerprint(&changed, "Notes", 0).unwrap());
        assert!(fingerprint(&later, "Notes", 1).is_none());
        assert!(fingerprint(&later, "Other", 0).is_none());
    }

    #[test]
    fn a_covered_window_is_never_a_picture_for_the_decision_model() {
        let tree = format!("Window 0, App: \"Notes\"; Visual: {}", "0".repeat(64));
        let note = "Background window of \"Notes\", 1x1 px. Use window pixels.";
        for header in [note.to_owned(), format!("{tree}\n{note}")] {
            assert!(fingerprint(&reply(&header, ""), "Notes", 0).is_none());
        }
    }

    #[test]
    fn rejects_ambiguous_or_unusable_windows() {
        for (key, value) in [
            ("is_error", json!(true)),
            ("outcome", json!("not_run")),
            ("note", json!("review")),
        ] {
            let mut bad = reply(HEADER, CAPTION);
            bad[key] = value;
            assert!(fingerprint(&bad, "Notes", 0).is_none());
        }
        for (old, new) in [
            ("onScreen=true", "onScreen=false"),
            ("onScreen=true", "onScreen=unknown"),
            ("Draft", "onScreen=false"),
            ("Image: Window 0", "Image: desktop"),
            ("Image: Window 0", "Image: Window 1"),
            ("Image note (Window 0)", "Image note (Window 1)"),
            ("Window 0:", "Window 1:"),
            ("Window 0:", "App: \"Other\".\nWindow 0:"),
            ("Window 0:", "Window 0, App: Notes\nWindow 0:"),
        ] {
            assert!(fingerprint(&reply(&HEADER.replace(old, new), CAPTION), "Notes", 0).is_none());
        }
        for bad in [
            "Image: window 1x1 px",
            "Window reference: 1",
            "Coordinate mapping: stale",
            "Coordinate mapping: unavailable",
            "coordinate mapping=unavailable",
        ] {
            assert!(fingerprint(&reply(HEADER, &format!("{CAPTION}\n{bad}")), "Notes", 0).is_none());
        }
    }

    #[test]
    fn requires_one_valid_png_and_matching_dimensions() {
        let valid = reply(HEADER, CAPTION);
        let mut altered = valid.clone();
        altered["content"].as_array_mut().unwrap().pop();
        assert!(fingerprint(&altered, "Notes", 0).is_none());
        let mut altered = valid.clone();
        altered["content"]
            .as_array_mut()
            .unwrap()
            .push(valid["content"][2].clone());
        assert!(fingerprint(&altered, "Notes", 0).is_none());
        for (key, value) in [
            ("mimeType", "image/jpeg"),
            ("data", ""),
            ("data", "!"),
            ("data", "iVBORw0KGgo="),
        ] {
            let mut altered = valid.clone();
            altered["content"][2][key] = value.into();
            assert!(fingerprint(&altered, "Notes", 0).is_none());
        }
        for size in ["1x2 px", "2x1 px", "01x1 px", "1x1 pxs"] {
            assert!(fingerprint(&reply(HEADER, &CAPTION.replace("1x1 px", size)), "Notes", 0).is_none());
        }
        let mut altered = reply(HEADER, &CAPTION.replace("1x1", "4097x4096"));
        let mut png = STANDARD.decode(PNG).unwrap();
        png[16..20].copy_from_slice(&4097u32.to_be_bytes());
        png[20..24].copy_from_slice(&4096u32.to_be_bytes());
        altered["content"][2]["data"] = STANDARD.encode(png).into();
        assert!(fingerprint(&altered, "Notes", 0).is_none());
    }
}
