//! Pure validation for the MCP subset and Windows driver protocol 6.
//! Captions, driver error strings and image data never enter error messages.
use super::Result;
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::digest::{digest, SHA256};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub(super) const STALE: &str = "The observed foreground window is no longer valid. Read it again.";
pub(super) const UNSUPPORTED: &str =
    "Unsupported native action. Use a window image, a click, a key or one line of text.";
pub(super) const INVALID: &str = "Invalid desktop driver response. Read again before continuing.";
pub(super) const MAX_DIMENSION: u32 = 1280;

pub(super) enum Action<'a> {
    List,
    Read(Option<&'a str>),
    Write(Option<&'a str>, Input<'a>),
}

pub(super) enum Input<'a> {
    Click {
        x: i32,
        y: i32,
        button: &'static str,
        count: u8,
    },
    Type(&'a str),
    Key(String),
}

fn line(s: &str, limit: usize) -> bool {
    !s.is_empty()
        && s.encode_utf16().count() <= limit
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

impl<'a> Action<'a> {
    pub(super) fn parse(v: &'a Value) -> Result<Self> {
        let obj = v.as_object().ok_or(UNSUPPORTED)?;
        let kind = v["kind"].as_str().ok_or(UNSUPPORTED)?;
        let internal = matches!(kind, "read" | "list_apps") && !obj.contains_key("version");
        if !internal && v["version"].as_u64() != Some(1) {
            return Err(UNSUPPORTED);
        }
        let app = match v.get("app") {
            None => None,
            Some(Value::String(s)) if line(s, 256) && !s.trim().is_empty() => Some(s.as_str()),
            _ => return Err(UNSUPPORTED),
        };
        let fields = |extra: &[&str]| {
            obj.keys()
                .all(|key| matches!(key.as_str(), "kind" | "version" | "app") || extra.contains(&key.as_str()))
        };
        let coordinate = |name: &str| {
            v[name]
                .as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .filter(|n| app.is_none() || *n >= 0)
                .ok_or(UNSUPPORTED)
        };
        match kind {
            "list_apps" if fields(&[]) && app.is_none() => Ok(Self::List),
            "read"
                if fields(&["view", "full"])
                    && v.get("view").is_none_or(|view| view == "image")
                    && v.get("full").is_none_or(Value::is_boolean) =>
            {
                Ok(Self::Read(app))
            }
            "click" | "double_click" | "right_click" if fields(&["x", "y"]) => Ok(Self::Write(
                app,
                Input::Click {
                    x: coordinate("x")?,
                    y: coordinate("y")?,
                    count: if kind == "double_click" { 2 } else { 1 },
                    button: if kind == "right_click" { "right" } else { "left" },
                },
            )),
            "type" | "key" if fields(&["text"]) => {
                let text = v["text"].as_str().filter(|s| line(s, 200)).ok_or(UNSUPPORTED)?;
                let input = if kind == "type" {
                    Input::Type(text)
                } else {
                    Input::Key(chord(text)?)
                };
                Ok(Self::Write(app, input))
            }
            _ => Err(UNSUPPORTED),
        }
    }
}

// Driver NativeKeys.Chord accepts case-sensitive names. Never type an
// unrecognized chord as text or expand it into multiple commands.
fn chord(text: &str) -> Result<String> {
    let mut terms = text.split('+').collect::<Vec<_>>();
    let key = terms.pop().ok_or(UNSUPPORTED)?.to_ascii_lowercase();
    if terms.len() > 2 {
        return Err(UNSUPPORTED);
    }
    let mut result = String::new();
    for modifier in terms {
        let tag = match modifier.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => "ctrl+",
            "shift" => "shift+",
            _ => return Err(UNSUPPORTED),
        };
        if result.contains(tag) {
            return Err(UNSUPPORTED);
        }
        result.push_str(tag);
    }
    let primary = match key.as_str() {
        "enter" | "return" => "Return",
        "backspace" => "BackSpace",
        // Esc remains reserved for the person to stop Vayun.
        "delete" | "del" => "Delete",
        "tab" => "Tab",
        "space" => "space",
        "left" => "Left",
        "right" => "Right",
        "up" => "Up",
        "down" => "Down",
        "home" => "Home",
        "end" => "End",
        "pageup" | "page_up" => "Page_Up",
        "pagedown" | "page_down" => "Page_Down",
        x if x.len() == 1 && x.as_bytes()[0].is_ascii_alphanumeric() => x,
        _ => return Err(UNSUPPORTED),
    };
    result.push_str(primary);
    Ok(result)
}

pub(super) fn token(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|s| line(s, 256) && !s.trim().is_empty())
        .ok_or(INVALID)
}

pub(super) fn confirmed(reply: &Value, target: &Value) -> bool {
    reply["target"] == *target
        && reply["dispatch"] == "dispatched"
        && reply["cleanup"] == "complete"
        && reply.get("errorCode").is_some_and(Value::is_null)
        && reply.get("click").is_none()
}

// Directory and catalogue are separate Win32-only protocol queries. The
// exact-caption query must identify precisely one live native window. Require
// the second query to return the very same opaque instance and window tokens.
pub(super) fn binding(
    session: &str,
    title: &str,
    process: &str,
    requested: Option<&str>,
    directory: &Value,
    catalogue: &Value,
) -> Result<Value> {
    for reply in [directory, catalogue] {
        if reply["session"] != session || reply["platform"] != "windows" {
            return Err(INVALID);
        }
    }
    if directory["kind"] != "applications"
        || directory["windowTitle"]["title"] != title
        || directory["windowTitle"]["complete"] != true
        || catalogue["kind"] != "windowCatalogue"
        || catalogue["appName"] != process
    {
        return Err(STALE);
    }
    let [app] = directory["applications"].as_array().ok_or(INVALID)?.as_slice() else {
        return Err(STALE);
    };
    let [one] = app["windows"].as_array().ok_or(INVALID)?.as_slice() else {
        return Err(STALE);
    };
    let name = |s: &str| {
        s.eq_ignore_ascii_case(process) || app["displayName"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(s))
    };
    if requested.is_some_and(|s| !name(s)) {
        return Err(STALE);
    }
    let mut matching = catalogue["windows"]
        .as_array()
        .ok_or(INVALID)?
        .iter()
        .filter(|row| row["window"]["title"] == title);
    let row = matching.next().ok_or(STALE)?;
    let w = &row["window"];
    if matching.next().is_some()
        || row["appIsForeground"] != true
        || token(&row["selector"])? != token(&app["id"])?
        || w["nativeWindow"] != true
        || w["accessibility"] != false
        || w["kind"] != "window"
        || token(&w["instance"])? != token(&one["selector"])?
        || token(&w["window"])? != token(&one["window"])?
    {
        return Err(STALE);
    }
    Ok(
        json!({"session": session, "instance": w["instance"], "rootWindow": w["window"],
        "surface": token(&w["surface"])?, "node": null, "capture": null}),
    )
}

#[derive(Clone, Debug)]
pub(super) struct Image {
    capture: String,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) rect: [i32; 4],
    hash: [u8; 32],
}

impl Image {
    pub(super) fn decode(mut response: Value, target: &Value) -> Result<(Self, String)> {
        let image = &response["image"];
        let coords = &response["coordinates"];
        if response["kind"] != "capture"
            || response["binding"] != *target
            || image["kind"] != "window"
            || image["scope"] != target["surface"]
            || image.get("stopReasons").is_some()
            || coords["space"] != "window-pixels"
            || coords["nativeSpace"] != "screen-pixels"
            || coords["origin"] != "top-left"
        {
            return Err(INVALID);
        }
        let capture = token(&image["id"])?.to_owned();
        let dim = |k: &str| {
            image[k]
                .as_u64()
                .filter(|n| (1..=u64::from(MAX_DIMENSION)).contains(n))
                .map(|n| n as u32)
                .ok_or(INVALID)
        };
        let (width, height) = (dim("width")?, dim("height")?);
        let [sx, xy, yx, sy, x, y]: [f64; 6] =
            serde_json::from_value(coords["toNative"].clone()).map_err(|_| INVALID)?;
        let scalar = |n: f64| {
            if n.is_finite() && (n.round() - n).abs() < 1e-5 && n.abs() <= 100_000.0 {
                Ok(n.round() as i32)
            } else {
                Err(INVALID)
            }
        };
        if xy != 0.0 || yx != 0.0 || sx < 1.0 || sy < 1.0 {
            return Err(INVALID);
        }
        let rect = [
            scalar(x)?,
            scalar(y)?,
            scalar(sx * f64::from(width))?,
            scalar(sy * f64::from(height))?,
        ];
        let Value::String(png) = response["image"]["png"].take() else {
            return Err(INVALID);
        };
        if png.len() > 10 * 1024 * 1024 {
            return Err(INVALID);
        }
        let decoded = STANDARD.decode(png.as_bytes()).map_err(|_| INVALID)?;
        if decoded.len() < 45
            || !decoded.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
            || decoded[16..20] != width.to_be_bytes()
            || decoded[20..24] != height.to_be_bytes()
            || !decoded.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82")
        {
            return Err(INVALID);
        }
        let mut hash = [0u8; 32];
        hash.copy_from_slice(digest(&SHA256, &decoded).as_ref());
        Ok((
            Self {
                capture,
                width,
                height,
                rect,
                hash,
            },
            png,
        ))
    }

    pub(super) fn fresh(captured: Instant) -> Result<()> {
        if captured.elapsed() > Duration::from_secs(15) {
            Err(STALE)
        } else {
            Ok(())
        }
    }

    pub(super) fn matches(&self, previous: &Self) -> bool {
        self.hash == previous.hash
            && self.width == previous.width
            && self.height == previous.height
            && self.rect == previous.rect
    }

    pub(super) fn intent(
        &self,
        mut binding: Value,
        input: Input<'_>,
        app_pixels: bool,
    ) -> Result<(Value, Option<[i32; 2]>)> {
        let mut point = None;
        let (kind, parameters) = match input {
            Input::Type(text) => ("insert", json!({"text": text})),
            Input::Key(key) => ("key", json!({"key": key})),
            Input::Click { x, y, button, count } => {
                let [left, top, w, h] = self.rect;
                // Match NativePointerCapture's projection exactly. Reject an
                // absolute coordinate that cannot be represented in this image.
                let map = |n: i32, origin: i32, extent: i32, size: u32| {
                    let offset = i64::from(n) - i64::from(origin);
                    let size = i64::from(size);
                    let extent = i64::from(extent);
                    let pixel = if app_pixels {
                        i64::from(n)
                    } else {
                        (offset * size + extent - 1) / extent
                    };
                    if !(0..size).contains(&pixel) {
                        return Err(STALE);
                    }
                    let physical = i64::from(origin) + pixel * extent / size;
                    if !app_pixels && physical != i64::from(n) {
                        return Err(STALE);
                    }
                    Ok((pixel, i32::try_from(physical).map_err(|_| STALE)?))
                };
                let (px, dx) = map(x, left, w, self.width)?;
                let (py, dy) = map(y, top, h, self.height)?;
                point = Some([dx, dy]);
                binding["capture"] = json!(self.capture);
                (
                    "click",
                    json!({"button": button, "count": count,
                    "windowPoint": {"target": binding, "point": {"x": px, "y": py}}}),
                )
            }
        };
        Ok((
            json!({"kind": kind, "globalInput": true, "parameters": parameters}),
            point,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn captured() -> Value {
        // Same 4x3 PNG as protocol/fixtures.jsonl.
        let png =
            "iVBORw0KGgoAAAANSUhEUgAAAAQAAAADCAIAAAA7ljmRAAAAE0lEQVR4nGPUz/7PAANMcBY6BwA66QGfSfzMgAAAAABJRU5ErkJggg==";
        json!({"kind":"capture", "binding":{"surface":"s"},
            "image":{"id":"image-1","kind":"window","scope":"s","width":4,"height":3,"png":png},
            "coordinates":{"space":"window-pixels","nativeSpace":"screen-pixels",
                "origin":"top-left","toNative":[2,0,0,2,-8,20]}})
    }

    #[test]
    fn a_unique_title_and_catalogue_must_identify_the_same_foreground_window() {
        let mut directory = json!({"session":"test", "platform":"windows", "kind":"applications",
            "windowTitle":{"title":"A","complete":true},
            "applications":[{"id":"app","displayName":"Editor",
                "windows":[{"selector":"i","window":"w"}]}]});
        let mut catalogue = json!({"session":"test","platform":"windows","kind":"windowCatalogue",
            "appName":"edit","windows":[{"selector":"app","appIsForeground":true,"window":{
                "kind":"window","window":"w","instance":"i","surface":"s","title":"A",
                "nativeWindow":true,"accessibility":false}}]});
        let bind =
            |app, directory: &Value, catalogue: &Value| binding("test", "A", "edit", Some(app), directory, catalogue);
        let bound = bind("Editor", &directory, &catalogue).unwrap();
        assert_eq!(bound["rootWindow"], "w");
        assert_eq!(bound["surface"], "s");
        assert!(bind("Other", &directory, &catalogue).is_err());
        directory["windowTitle"]["complete"] = json!(false);
        assert!(bind("edit", &directory, &catalogue).is_err());
        directory["windowTitle"]["complete"] = json!(true);
        catalogue["windows"][0]["appIsForeground"] = json!(false);
        assert!(bind("edit", &directory, &catalogue).is_err());
        catalogue["windows"][0]["appIsForeground"] = json!(true);
        catalogue["windows"][0]["window"]["instance"] = json!("changed");
        assert!(bind("edit", &directory, &catalogue).is_err());
    }

    #[test]
    fn only_validated_window_pixels_can_authorize_input() {
        let target = json!({"surface":"s"});
        let (image, _) = Image::decode(captured(), &target).unwrap();
        let mut replacement = image.clone();
        replacement.capture = "image-2".into();
        assert!(image.matches(&replacement));
        replacement.hash[0] ^= 1;
        assert!(!image.matches(&replacement));
        assert!(Image::fresh(Instant::now() - Duration::from_secs(16)).is_err());
        assert!(Image::decode(captured(), &json!({"surface":"other"})).is_err());
        for (field, value) in [
            ("stopReasons", json!(["fallback"])),
            ("kind", json!("desktop")),
            ("width", json!(5)),
            ("png", json!("bad")),
        ] {
            let mut bad = captured();
            bad["image"][field] = value;
            assert!(Image::decode(bad, &target).is_err());
        }
    }

    #[test]
    fn clicks_remain_bound_to_the_capture_and_exact_image_pixel() {
        let target = json!({"surface":"s"});
        let (image, _) = Image::decode(captured(), &target).unwrap();
        let click = |x, y, local| {
            let op = json!({"version":1,"kind":"right_click","app":"edit","x":x,"y":y});
            let Action::Write(Some("edit"), input) = Action::parse(&op)? else {
                return Err(STALE);
            };
            image.intent(target.clone(), input, local)
        };
        let (intent, point) = click(3, 2, true).unwrap();
        assert_eq!(point, Some([-2, 24]));
        assert_eq!(intent["parameters"]["windowPoint"]["target"]["capture"], "image-1");
        assert_eq!(intent["parameters"]["button"], "right");
        assert!(click(4, 2, true).is_err());
        let physical = |x| {
            image.intent(
                target.clone(),
                Input::Click {
                    x,
                    y: 24,
                    button: "left",
                    count: 1,
                },
                false,
            )
        };
        assert_eq!(physical(-2).unwrap().1, Some([-2, 24]));
        assert!(physical(-1).is_err());
        assert!(physical(i32::MIN).is_err());
    }

    #[test]
    fn typed_actions_are_explicit_and_never_fall_back_to_code_or_elements() {
        assert!(Action::parse(&json!({"kind":"read","app":"Edit","full":true})).is_ok());
        assert!(Action::parse(&json!({"version":1,"kind":"key","text":"Escape"})).is_err());
        assert!(matches!(
            Action::parse(&json!({"kind":"read","app":"Edit"})),
            Ok(Action::Read(Some("Edit")))
        ));
        let (image, _) = Image::decode(captured(), &json!({"surface":"s"})).unwrap();
        for (kind, text, expected) in [
            (
                "key",
                "Ctrl+A",
                json!({"kind":"key","globalInput":true,"parameters":{"key":"ctrl+a"}}),
            ),
            (
                "type",
                "สวัสดี",
                json!({"kind":"insert","globalInput":true,"parameters":{"text":"สวัสดี"}}),
            ),
        ] {
            let request = json!({"version":1,"kind":kind,"text":text});
            let Action::Write(None, input) = Action::parse(&request).unwrap() else {
                panic!()
            };
            assert_eq!(image.intent(json!({}), input, true).unwrap(), (expected, None));
        }
        for request in [
            json!({"kind":"read","view":"tree"}),
            json!({"version":1,"kind":"launch","app":"edit"}),
            json!({"version":1,"kind":"click","element":1,"app":"edit"}),
            json!({"version":1,"kind":"type","text":"one\ntwo"}),
            json!({"version":1,"kind":"key","text":"ctrl+ctrl+a"}),
            json!({"version":1,"kind":"type","text":"x","code":"x"}),
        ] {
            assert!(Action::parse(&request).is_err());
        }
    }

    #[test]
    fn ambiguous_input_receipts_are_not_success() {
        let target = json!({"session":"test","global":true});
        let receipt = json!({"target":target,"dispatch":"dispatched","cleanup":"complete","errorCode":null});
        assert!(confirmed(&receipt, &target));
        for (field, value) in [
            ("dispatch", json!("partial")),
            ("cleanup", json!("failed")),
            ("errorCode", json!("cancelled")),
            ("target", json!({})),
            ("click", json!({})),
        ] {
            let mut bad = receipt.clone();
            bad[field] = value;
            assert!(!confirmed(&bad, &target));
        }
    }
}
