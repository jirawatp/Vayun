//! Pure validation for the MCP subset and Windows driver protocol 6.
//! Captions, driver error strings and image data never enter error messages.
use super::Result;
use crate::desktop_driver::digest::Digest;
use crate::mcp_native::action::{seconds, typed};
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::digest::{digest, SHA256};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub(super) const STALE: &str = "The observed foreground window is no longer valid. Read it again.";
pub(super) const TITLE: &str = "Window title lookup did not identify one unique, visible native window.";
pub(super) const NO_CAPTION: &str = "The app catalogue contained no matching window caption.";
pub(super) const CATALOGUE: &str = "The window catalogue could not confirm the same foreground window.";
pub(super) use super::NOT_FRONT;
const TWINS: &str = "Two windows share this title and cannot be told apart. Give one a different title or close it, then read again. No input was sent.";
const COORDINATES: &str = "The window image has an invalid physical coordinate mapping.";
const PNG: &str = "The window capture did not return a valid, bounded PNG.";
const NO_DIGEST: &str = "The driver could not compare the window with the approved picture. Read it again.";
pub(super) const UNSUPPORTED: &str =
    "Unsupported native action. Use a window image, a pointer move, a click, scroll, drag, a key or text.";
#[cfg(windows)]
const WHOLE_DESKTOP: &str =
    "Name an app to read its text. A read without an app returns only a picture of the whole screen.";
#[cfg(not(windows))]
const WHOLE_DESKTOP: &str =
    "Name an app to read its text. A read without an app returns only the image of the window in front.";
const NO_CONTROLS: &str = "Read the whole app window. One control cannot be read alone.";
pub(super) const INVALID: &str = "Invalid desktop driver response. Read again before continuing.";
pub(super) const MAX_DIMENSION: u32 = 1280;

#[derive(Debug)]
pub(super) enum Action<'a> {
    List,
    Read(Option<&'a str>),
    Write(Option<&'a str>, Input<'a>),
    // Open an app, bring it forward or wait. The session runs these.
    Reach,
}

/// Why a request that the client grammar takes cannot run here. The reason
/// says what to send instead.
pub(super) fn refusal(v: &Value) -> Option<&'static str> {
    if v["kind"] == "read" && v.get("element").is_some() {
        return Some(NO_CONTROLS);
    }
    match Action::parse(v) {
        Err(reason) if reason != UNSUPPORTED => Some(reason),
        _ => None,
    }
}

#[derive(Debug)]
pub(super) enum Input<'a> {
    Point([i32; 2]),
    Click {
        x: i32,
        y: i32,
        button: &'static str,
        count: u8,
    },
    Scroll {
        at: [i32; 2],
        direction: &'a str,
        pages: f64,
    },
    Drag {
        from: [i32; 2],
        to: [i32; 2],
    },
    Type(&'a str),
    Paste(&'a str),
    Key(String),
}

// Protocol 6 has no independent pointer move. Keep it distinct from a
// driver's click, held-drag, and key primitives all the way to dispatch.
#[derive(Debug, PartialEq)]
pub(super) enum Dispatch {
    Move([i32; 2]),
    Driver(Value, Option<[i32; 2]>),
}

/// Match the driver's absolute mouse coordinate convention. Select the
/// midpoint of this physical pixel's interval and verify the inverse map.
pub(super) fn normalized_pointer([x, y]: [i32; 2], [l, t, r, b]: [i32; 4]) -> Result<[i32; 2]> {
    let map = |value, origin, end| {
        let extent = i64::from(end) - i64::from(origin);
        let offset = i64::from(value) - i64::from(origin);
        if !(1..=65536).contains(&extent) || !(0..extent).contains(&offset) {
            return Err("Pointer target is outside the physical desktop.");
        }
        let absolute = ((2 * offset + 1) * 32768) / extent;
        if absolute * extent / 65536 != offset {
            return Err("Pointer target cannot be mapped to an exact physical pixel.");
        }
        Ok(absolute as i32)
    };
    Ok([map(x, l, r)?, map(y, t, b)?])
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
                .filter(|n| (app.is_none() && kind != "point") || *n >= 0)
                .ok_or(UNSUPPORTED)
        };
        match kind {
            "list_apps" if fields(&[]) && app.is_none() => Ok(Self::List),
            "point" if fields(&["x", "y"]) && app.is_none() => {
                Ok(Self::Write(None, Input::Point([coordinate("x")?, coordinate("y")?])))
            }
            // A text read has no smaller form here. Without full it returns
            // the same full text, never a difference the client cannot see.
            "read"
                if fields(&["view", "full"])
                    && v.get("full").is_none_or(Value::is_boolean)
                    && v.get("view")
                        .is_none_or(|view| view == "image" || view == "both" || view == "tree") =>
            {
                if app.is_none() && v.get("view").is_some_and(|view| view != "image") {
                    return Err(WHOLE_DESKTOP);
                }
                Ok(Self::Read(app))
            }
            "open" | "activate" if fields(&[]) => {
                app.filter(|name| super::activate::app_name(name))
                    .ok_or(super::activate::NAME)?;
                Ok(Self::Reach)
            }
            "wait" if fields(&["seconds"]) && app.is_some() && seconds(v).is_some() => Ok(Self::Reach),
            "click" | "double_click" | "right_click" if fields(&["x", "y"]) => Ok(Self::Write(
                app,
                Input::Click {
                    x: coordinate("x")?,
                    y: coordinate("y")?,
                    count: if kind == "double_click" { 2 } else { 1 },
                    button: if kind == "right_click" { "right" } else { "left" },
                },
            )),
            "scroll" if fields(&["x", "y", "direction", "pages"]) => {
                let direction = v["direction"]
                    .as_str()
                    .filter(|s| matches!(*s, "up" | "down" | "left" | "right"))
                    .ok_or(UNSUPPORTED)?;
                let pages = v
                    .get("pages")
                    .map_or(Some(1.0), Value::as_f64)
                    .filter(|n| *n > 0.0 && *n <= 10.0)
                    .ok_or(UNSUPPORTED)?;
                Ok(Self::Write(
                    app,
                    Input::Scroll {
                        at: [coordinate("x")?, coordinate("y")?],
                        direction,
                        pages,
                    },
                ))
            }
            "drag" if fields(&["x", "y", "end_x", "end_y"]) => {
                let from = [coordinate("x")?, coordinate("y")?];
                let to = [coordinate("end_x")?, coordinate("end_y")?];
                if from == to {
                    return Err("A drag needs two distinct points.");
                }
                Ok(Self::Write(app, Input::Drag { from, to }))
            }
            "type" | "key" | "paste" if fields(&["text"]) => {
                let text = v["text"].as_str().ok_or(UNSUPPORTED)?;
                let input = match kind {
                    "key" if line(text, 200) => Input::Key(chord(text)?),
                    "type" if typed(text) => Input::Type(text),
                    "paste" if typed(text) && app.is_some() => Input::Paste(text),
                    _ => return Err(UNSUPPORTED),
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
    Ok(super::keys::Chord::parse(text)?.driver())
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

pub(super) fn complete(reply: &Value) -> bool {
    reply
        .get("stopReasons")
        .is_none_or(|stops| stops.as_array().is_some_and(Vec::is_empty))
        && reply.get("complete").is_none_or(|v| v == true)
}

// Settings stores the picker's displayName. Never let an alias, process
// basename or case-insensitive comparison widen that selection. The
// common binding below still verifies the session, live foreground row,
// complete title lookup, unique HWND tokens and native surface.
pub(super) fn private_directory(directory: &Value, requested: Option<&str>) -> bool {
    let Some(name) = requested.filter(|n| !n.trim().is_empty()) else {
        return false;
    };
    let Some([app]) = directory["applications"].as_array().map(Vec::as_slice) else {
        return false;
    };
    directory["kind"] == "applications"
        && directory["windowTitle"]["complete"] == true
        && app["displayName"] == name
        && app["isRunning"] == true
        && complete(directory)
        && complete(&directory["windowTitle"])
        && complete(app)
}

// Only for a foreground process already pinned by Win32. NativeRead
// supplies the process stem as its single alias when the Shell label
// differs. Never accept a display label as a substitute for that stem.
#[cfg(windows)]
pub(super) fn current_directory(directory: &Value, process: &str) -> bool {
    let app = &directory["applications"][0];
    let Some(display) = app["displayName"].as_str() else {
        return false;
    };
    if !super::super::private_drive::valid_name(process)
        || !super::super::private_drive::valid_name(display)
        || !private_directory(directory, Some(display))
    {
        return false;
    }
    match app.get("aliases") {
        None => display == process,
        Some(aliases) => matches!(aliases.as_array().map(Vec::as_slice), Some([name]) if name == process),
    }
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
        || catalogue["kind"] != "windowCatalogue"
        || catalogue["appName"] != process
    {
        return Err("Driver directory reply did not match the window search.");
    }
    if directory["windowTitle"]["complete"] != true {
        return Err("Window title lookup was ambiguous or incomplete.");
    }
    let [app] = directory["applications"].as_array().ok_or(INVALID)?.as_slice() else {
        return Err(TITLE);
    };
    let [one] = app["windows"].as_array().ok_or(INVALID)?.as_slice() else {
        return Err(TITLE);
    };
    let name = |s: &str| {
        s.eq_ignore_ascii_case(process) || app["displayName"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(s))
    };
    if requested.is_some_and(|s| !name(s)) {
        return Err(NOT_FRONT);
    }
    let mut matching = catalogue["windows"]
        .as_array()
        .ok_or(INVALID)?
        .iter()
        .filter(|row| row["window"]["title"] == title);
    let row = matching.next().ok_or(NO_CAPTION)?;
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
        return Err(CATALOGUE);
    }
    Ok(
        json!({"session": session, "instance": w["instance"], "rootWindow": w["window"],
        "surface": token(&w["surface"])?, "node": null, "capture": null}),
    )
}

/// The foreground belongs to one other app that the driver could name fully.
pub(super) fn other_app(directory: &Value, requested: Option<&str>) -> bool {
    let name = directory["applications"][0]["displayName"].as_str();
    name.is_some() && name != requested && private_directory(directory, name)
}

/// Window titles from a catalogue for `app`. Anything unexpected gives none.
pub(super) fn captions(session: &str, app: &str, catalogue: &Value) -> Result<Vec<String>> {
    if catalogue["session"] != session
        || catalogue["platform"] != "windows"
        || catalogue["kind"] != "windowCatalogue"
        || catalogue["appName"] != app
    {
        return Err(INVALID);
    }
    let rows = catalogue["windows"]
        .as_array()
        .filter(|rows| rows.len() <= 256)
        .ok_or(INVALID)?;
    Ok(rows
        .iter()
        .filter_map(|row| row["window"]["title"].as_str())
        .filter(|title| !title.is_empty() && title.len() < 16 * 1024)
        .map(str::to_owned)
        .collect())
}

fn ambiguous(directory: &Value) -> bool {
    directory["windowTitle"]["complete"] == false
        && directory["applications"].as_array().is_some_and(|apps| {
            let windows: usize = apps
                .iter()
                .map(|app| app["windows"].as_array().map_or(0, Vec::len))
                .sum();
            // The driver stops at the second exact caption.
            windows == 2
        })
}

/// Bind a window whose caption another window also has. The protocol has no
/// window handle, so accept only what identifies this one handle:
/// - its process has one visible window with this caption, or
/// - `known` names the tokens the same handle had in this driver session
///   when its caption was unique. The driver retires them with the window.
///
/// Anything else is refused. Never choose between two windows.
pub(super) fn twin_binding(
    session: &str,
    title: &str,
    process: &str,
    requested: Option<&str>,
    directory: &Value,
    catalogue: &Value,
    known: Option<&Value>,
) -> Result<Value> {
    for reply in [directory, catalogue] {
        if reply["session"] != session || reply["platform"] != "windows" {
            return Err(INVALID);
        }
    }
    if directory["windowTitle"]["title"] != title
        || !ambiguous(directory)
        || catalogue["kind"] != "windowCatalogue"
        || catalogue["appName"] != process
        || !complete(catalogue)
    {
        return Err(TWINS);
    }
    let same = |row: &&Value| row["window"]["title"] == title;
    let rows: Vec<&Value> = catalogue["windows"]
        .as_array()
        .ok_or(INVALID)?
        .iter()
        .filter(same)
        .collect();
    let row = match (rows.as_slice(), known) {
        ([row], _) => *row,
        (rows, Some(known)) => rows
            .iter()
            .copied()
            .find(|row| {
                row["window"]["instance"] == known["instance"] && row["window"]["window"] == known["rootWindow"]
            })
            .ok_or(TWINS)?,
        _ => return Err(TWINS),
    };
    let w = &row["window"];
    if row["appIsForeground"] != true
        || w["nativeWindow"] != true
        || w["accessibility"] != false
        || w["kind"] != "window"
    {
        return Err(CATALOGUE);
    }
    let selector = token(&row["selector"])?;
    let named = |name: &str| {
        name.eq_ignore_ascii_case(process)
            || directory["applications"].as_array().is_some_and(|apps| {
                apps.iter().any(|app| {
                    app["id"] == selector
                        && app["displayName"]
                            .as_str()
                            .is_some_and(|n| n.eq_ignore_ascii_case(name))
                })
            })
    };
    if requested.is_some_and(|name| !named(name)) {
        return Err(NOT_FRONT);
    }
    Ok(
        json!({"session": session, "instance": token(&w["instance"])?, "rootWindow": token(&w["window"])?,
        "surface": token(&w["surface"])?, "node": null, "capture": null}),
    )
}

#[derive(Clone, Debug)]
pub(super) struct Image {
    capture: String,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) rect: [i32; 4],
    /// Of the PNG. `None` for a picture that was only compared.
    hash: Option<[u8; 32]>,
    /// Of the pixels. `None` from a driver that does not offer it.
    pixels: Option<Digest>,
}

pub(super) struct Frame {
    pub(super) image: Image,
    pub(super) png: String,
    pub(super) bytes: Vec<u8>,
}

impl AsRef<Image> for Frame {
    fn as_ref(&self) -> &Image {
        &self.image
    }
}

impl AsRef<Image> for Image {
    fn as_ref(&self) -> &Image {
        self
    }
}

/// What this client makes of a capture reply, for the tests of the driver: the
/// size of the picture and its place on the screen.
#[cfg(test)]
pub(crate) fn read_capture(reply: Value, target: &Value) -> Result<([u32; 2], [i32; 4])> {
    let Frame { image, bytes, .. } = Image::unpack(reply, target)?;
    assert!(crate::decision::valid_png(&bytes));
    Ok(([image.width, image.height], image.rect))
}

/// Whether the window still shows what was approved, for the tests of the driver. The later reply is a picture or only
/// a digest.
#[cfg(test)]
pub(crate) fn still_shows(seen: Value, now: Value, target: &Value) -> Result<bool> {
    let seen = Image::unpack(seen, target)?.image;
    let now = match now["image"].get("png") {
        Some(_) => Image::unpack(now, target)?.image,
        None => Image::compared(&now, target)?,
    };
    Ok(now.successor_of(&seen) && now.matches(&seen))
}

impl Image {
    #[cfg(windows)]
    pub(super) fn capture_id(&self) -> &str {
        &self.capture
    }

    /// A picture of this size, from this place on the desktop.
    #[cfg(test)]
    pub(super) fn blank([width, height]: [u32; 2], rect: [i32; 4]) -> Self {
        Self {
            capture: "blank".into(),
            width,
            height,
            rect,
            hash: Some([7; 32]),
            pixels: None,
        }
    }

    #[cfg(test)]
    pub(super) fn decode(response: Value, target: &Value) -> Result<(Self, String)> {
        let Frame { image, png, .. } = Self::unpack(response, target)?;
        Ok((image, png))
    }

    pub(super) fn successor_of(&self, previous: &Self) -> bool {
        self.capture != previous.capture
            && self.width == previous.width
            && self.height == previous.height
            && self.rect == previous.rect
    }

    pub(super) fn unpack(response: Value, target: &Value) -> Result<Frame> {
        Self::of_window(&response, target)?;
        Self::parts(response)
    }

    /// A picture that only the driver has, to compare it with an approved one.
    pub(super) fn compared(response: &Value, target: &Value) -> Result<Self> {
        Self::of_window(response, target)?;
        let image = &response["image"];
        let digest = image["digest"].as_str().and_then(Digest::read);
        if digest.is_none() || image.get("png").is_some() {
            return Err(NO_DIGEST);
        }
        Ok(Self {
            pixels: digest,
            ..Self::placed(response)?
        })
    }

    fn of_window(response: &Value, target: &Value) -> Result<()> {
        let image = &response["image"];
        if response["kind"] != "capture"
            || response["binding"] != *target
            || image["kind"] != "window"
            || image["scope"] != target["surface"]
        {
            return Err("Window capture returned a different binding or surface.");
        }
        if image.get("stopReasons").is_some() {
            return Err("The driver could not confirm a complete compositor window capture.");
        }
        Ok(())
    }

    /// The same for a picture of the display with this name.
    #[cfg(any(test, windows))]
    pub(super) fn unpack_display(response: Value, name: &str) -> Result<Frame> {
        let image = &response["image"];
        if response["kind"] != "displayCapture" || image["kind"] != "display" || image["scope"] != name {
            return Err("The driver returned a picture of something else than the screen.");
        }
        if image.get("stopReasons").is_some() {
            return Err("The screen could not be captured completely. Read it again.");
        }
        Self::parts(response)
    }

    /// Its size and its place, without anything about its pixels.
    fn placed(response: &Value) -> Result<Self> {
        let image = &response["image"];
        let coords = &response["coordinates"];
        if coords["space"] != "window-pixels"
            || coords["nativeSpace"] != "screen-pixels"
            || coords["origin"] != "top-left"
        {
            return Err(COORDINATES);
        }
        let capture = token(&image["id"])?.to_owned();
        let dim = |k: &str| {
            image[k]
                .as_u64()
                .filter(|n| (1..=u64::from(MAX_DIMENSION)).contains(n))
                .map(|n| n as u32)
                .ok_or(PNG)
        };
        let (width, height) = (dim("width")?, dim("height")?);
        let [sx, xy, yx, sy, x, y]: [f64; 6] =
            serde_json::from_value(coords["toNative"].clone()).map_err(|_| COORDINATES)?;
        let scalar = |n: f64| {
            if n.is_finite() && (n.round() - n).abs() < 1e-5 && n.abs() <= 100_000.0 {
                Ok(n.round() as i32)
            } else {
                Err(COORDINATES)
            }
        };
        if xy != 0.0 || yx != 0.0 || sx < 1.0 || sy < 1.0 {
            return Err(COORDINATES);
        }
        let rect = [
            scalar(x)?,
            scalar(y)?,
            scalar(sx * f64::from(width))?,
            scalar(sy * f64::from(height))?,
        ];
        Ok(Self {
            capture,
            width,
            height,
            rect,
            hash: None,
            pixels: None,
        })
    }

    fn parts(mut response: Value) -> Result<Frame> {
        let place = Self::placed(&response)?;
        let Value::String(png) = response["image"]["png"].take() else {
            return Err(PNG);
        };
        if png.len() > 10 * 1024 * 1024 {
            return Err(PNG);
        }
        let decoded = STANDARD.decode(png.as_bytes()).map_err(|_| PNG)?;
        if decoded.len() < 45
            || !decoded.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
            || decoded[16..20] != place.width.to_be_bytes()
            || decoded[20..24] != place.height.to_be_bytes()
            || !decoded.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82")
        {
            return Err(PNG);
        }
        let mut hash = [0u8; 32];
        hash.copy_from_slice(digest(&SHA256, &decoded).as_ref());
        Ok(Frame {
            image: Self {
                hash: Some(hash),
                // Without a good one the next check compares the PNG.
                pixels: response["image"]["digest"].as_str().and_then(Digest::read),
                ..place
            },
            png,
            bytes: decoded,
        })
    }

    pub(super) fn fresh(captured: Instant) -> Result<()> {
        if captured.elapsed() > Duration::from_secs(15) {
            Err("The approved window image has expired. Read it again.")
        } else {
            Ok(())
        }
    }

    /// The same pixels at the same place. Whatever both know of the pixels has
    /// to agree, and it has to be something.
    pub(super) fn matches(&self, previous: &Self) -> bool {
        let files = self.hash.zip(previous.hash).map(|(now, then)| now == then);
        let pixels = self.pixels.zip(previous.pixels).map(|(now, then)| now == then);
        let known = [files, pixels];
        known.contains(&Some(true))
            && !known.contains(&Some(false))
            && self.width == previous.width
            && self.height == previous.height
            && self.rect == previous.rect
    }

    /// Of the PNG that the model or the client got.
    pub(super) fn fingerprint(&self) -> Result<&[u8; 32]> {
        self.hash.as_ref().ok_or(STALE)
    }

    /// Whether a later picture can be compared with it without its PNG.
    #[cfg(windows)]
    pub(super) fn has_digest(&self) -> bool {
        self.pixels.is_some()
    }

    /// Return both the image pixel and its projection onto the physical desktop.
    /// Never round an absolute request to a different point on a scaled image.
    fn project(&self, [x, y]: [i32; 2], app_pixels: bool) -> Result<([i32; 2], [i32; 2])> {
        let [left, top, w, h] = self.rect;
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
                return Err("The requested point is outside the observed window image.");
            }
            let physical = i64::from(origin) + pixel * extent / size;
            if !app_pixels && physical != i64::from(n) {
                return Err("The desktop pixel has no exact image pixel. Read and use the app's image coordinates.");
            }
            Ok((pixel as i32, i32::try_from(physical).map_err(|_| STALE)?))
        };
        let (px, dx) = map(x, left, w, self.width)?;
        let (py, dy) = map(y, top, h, self.height)?;
        Ok(([px, py], [dx, dy]))
    }

    pub(super) fn physical(&self, xy: [i32; 2], app_pixels: bool) -> Result<[i32; 2]> {
        Ok(self.project(xy, app_pixels)?.1)
    }

    pub(super) fn intent(&self, mut binding: Value, input: Input<'_>, app_pixels: bool) -> Result<Dispatch> {
        let mut point = None;
        let (kind, parameters) = match input {
            Input::Point([x, y]) => {
                // MCP point is an absolute physical pixel, even when WGC
                // downscaled the approved window. Never clamp to the window.
                let [left, top, width, height] = self.rect;
                let inside = |n: i32, origin: i32, extent: i32| {
                    n.checked_sub(origin)
                        .is_some_and(|offset| (0..extent).contains(&offset))
                };
                if app_pixels || x < 0 || y < 0 || !inside(x, left, width) || !inside(y, top, height) {
                    return Err("Pointer move is outside the observed desktop window.");
                }
                return Ok(Dispatch::Move([x, y]));
            }
            // One line break is one Return key, as the SDK sends it.
            Input::Type(text) => ("insert", json!({"text": text.replace('\n', "\r")})),
            // The caller has put the approved text on the clipboard.
            Input::Paste(_) => ("key", json!({"key": "ctrl+v"})),
            Input::Key(key) => ("key", json!({"key": key})),
            Input::Scroll { at, direction, pages } => {
                let [x, y] = self.physical(at, app_pixels)?;
                point = Some([x, y]);
                ("scroll", json!({"x":x, "y":y, "direction":direction, "pages":pages}))
            }
            Input::Drag { from, to } => {
                let [x, y] = self.physical(from, app_pixels)?;
                let [tx, ty] = self.physical(to, app_pixels)?;
                point = Some([x, y]);
                ("drag", json!({"fromX":x, "fromY":y, "toX":tx, "toY":ty}))
            }
            Input::Click { x, y, button, count } => {
                let ([px, py], [dx, dy]) = self.project([x, y], app_pixels)?;
                point = Some([dx, dy]);
                binding["capture"] = json!(self.capture);
                (
                    "click",
                    json!({"button": button, "count": count,
                    "windowPoint": {"target": binding, "point": {"x": px, "y": py}}}),
                )
            }
        };
        Ok(Dispatch::Driver(
            json!({"kind": kind, "globalInput": true, "parameters": parameters}),
            point,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_visual_text_read_requires_an_explicit_app() {
        let visual = json!({"version":1, "kind":"read", "app":"Editor", "view":"tree", "full":true});
        assert!(matches!(Action::parse(&visual), Ok(Action::Read(Some("Editor")))));
        let both = json!({"version":1,"kind":"read","app":"Editor","view":"both"});
        assert!(matches!(Action::parse(&both), Ok(Action::Read(Some("Editor")))));
        // A text read is always the full text, whatever the client asks for.
        for request in [
            json!({"version":1,"kind":"read","view":"tree","app":"Editor"}),
            json!({"version":1,"kind":"read","view":"tree","app":"Editor","full":false}),
        ] {
            assert!(matches!(Action::parse(&request), Ok(Action::Read(Some("Editor")))));
        }
        for request in [
            json!({"version":1,"kind":"read","view":"both"}),
            json!({"version":1,"kind":"read","view":"tree","full":true}),
        ] {
            assert_eq!(Action::parse(&request).unwrap_err(), WHOLE_DESKTOP);
            assert_eq!(refusal(&request), Some(WHOLE_DESKTOP));
        }
        let control = json!({"version":1,"kind":"read","view":"tree","app":"Editor","full":true,"element":1});
        assert!(Action::parse(&control).is_err());
        assert_eq!(refusal(&control), Some(NO_CONTROLS));
    }

    #[test]
    fn point_is_one_absolute_input_without_an_app_or_button() {
        let valid = json!({"version":1,"kind":"point","x":310,"y":420});
        assert!(matches!(Action::parse(&valid), Ok(Action::Write(None, _))));
        for invalid in [
            json!({"version":1,"kind":"point","x":310}),
            json!({"version":1,"kind":"point","x":310,"y":-1}),
            json!({"version":1,"kind":"point","x":310,"y":420,"app":"edit"}),
            json!({"version":1,"kind":"point","x":310,"y":420,"button":"left"}),
            json!({"version":1,"kind":"point","x":310,"y":420,"element":1}),
        ] {
            assert!(Action::parse(&invalid).is_err());
        }
    }

    #[test]
    fn a_move_uses_physical_pixels_and_can_never_become_a_click_or_drag() {
        let mut capture = captured();
        capture["coordinates"]["toNative"] = json!([2, 0, 0, 2, 100, 200]);
        let target = json!({"surface":"s"});
        let (image, _) = Image::decode(capture, &target).unwrap();
        let movement = |x, y, app| {
            let op = json!({"version":1,"kind":"point","x":x,"y":y});
            let Action::Write(None, input) = Action::parse(&op)? else {
                return Err(STALE);
            };
            image.intent(target.clone(), input, app)
        };
        for [x, y] in [[100, 200], [107, 205]] {
            assert_eq!(movement(x, y, false).unwrap(), Dispatch::Move([x, y]));
        }
        for [x, y] in [[99, 200], [108, 200], [100, 199], [100, 206], [i32::MAX, 201]] {
            assert!(movement(x, y, false).is_err());
        }
        assert!(movement(101, 201, true).is_err());
    }

    #[test]
    fn absolute_mouse_coordinates_round_trip_on_a_virtual_desktop() {
        let screen = [-1920, -200, 2560, 1440];
        for [x, y] in [[0, 0], [2559, 1439], [320, 180]] {
            let [dx, dy] = normalized_pointer([x, y], screen).unwrap();
            assert_eq!(dx * 4480 / 65536 - 1920, x);
            assert_eq!(dy * 1640 / 65536 - 200, y);
        }
        assert!(normalized_pointer([2560, 100], screen).is_err());
        assert!(normalized_pointer([0, 0], [0, 0, 0, 0]).is_err());
        assert!(normalized_pointer([0, 0], [i32::MIN, 0, i32::MAX, 30]).is_err());
    }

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
    fn a_picture_of_a_screen_is_only_that_of_the_one_asked_for() {
        const NAME: &str = r"\\.\DISPLAY2";
        let mut whole = captured();
        whole["kind"] = json!("displayCapture");
        whole.as_object_mut().unwrap().remove("binding");
        whole["image"]["kind"] = json!("display");
        whole["image"]["scope"] = json!(NAME);
        let image = Image::unpack_display(whole.clone(), NAME).unwrap().image;
        assert_eq!((image.rect, image.width, image.height), ([-8, 20, 8, 6], 4, 3));
        let refused = |reply: &Value| Image::unpack_display(reply.clone(), NAME).err();
        for (part, value) in [
            ("/kind", json!("capture")),
            ("/image/kind", json!("window")),
            ("/image/scope", json!(r"\\.\DISPLAY1")),
            ("/coordinates/nativeSpace", json!("window-pixels")),
            ("/image/width", json!(5)),
        ] {
            let mut other = whole.clone();
            *other.pointer_mut(part).unwrap() = value;
            assert!(refused(&other).is_some(), "{part}");
        }
        // Neither can stand for the other.
        assert!(Image::unpack(whole.clone(), &json!({"surface":NAME})).is_err());
        assert!(refused(&captured()).is_some());
        whole["image"] = json!({"kind":"display","scope":NAME,"stopReasons":["The picture did not come."]});
        assert!(refused(&whole).unwrap().contains("Read it again."));
    }

    #[test]
    fn private_binding_permits_only_the_exact_running_picker_display_name() {
        let one = json!({"id":"proc", "displayName":"Notes","isRunning":true,"aliases":["Mail"]});
        let directory = json!({"kind":"applications","windowTitle":{"complete":true},
            "applications":[one.clone()], "stopReasons":[]});
        assert!(private_directory(&directory, Some("Notes")));
        for app in [
            None,
            Some(""),
            Some("notes"),
            Some("Mail"),
            Some("proc"),
            Some(" Notes"),
        ] {
            assert!(!private_directory(&directory, app));
        }
        for (key, value) in [
            ("stopReasons", json!(["partial"])),
            ("complete", json!(false)),
            ("applications", json!([one.clone(), one])),
            ("windowTitle", json!({"complete":false})),
            ("applications", json!([{"displayName":"Notes","isRunning":false}])),
        ] {
            let mut bad = directory.clone();
            bad[key] = value;
            assert!(!private_directory(&bad, Some("Notes")));
        }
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

    fn twins(rows: &[(&str, &str)], apps: Value) -> (Value, Value) {
        let directory = json!({"session":"test","platform":"windows","kind":"applications",
            "windowTitle":{"title":"A","complete":false},"applications":apps});
        let windows: Vec<_> = rows
            .iter()
            .map(|(title, id)| {
                json!({"selector":"app","appIsForeground":true,"window":{
                "kind":"window","window":format!("w{id}"),"instance":format!("i{id}"),"surface":format!("s{id}"),
                "title":title,"nativeWindow":true,"accessibility":false}})
            })
            .collect();
        let catalogue = json!({"session":"test","platform":"windows","kind":"windowCatalogue","stopReasons":[],
            "appName":"edit","windows":windows});
        (directory, catalogue)
    }

    #[test]
    fn an_equal_title_in_another_app_still_leaves_one_window_of_this_process() {
        let apps = json!([
            {"id":"app","displayName":"Editor","windows":[{"selector":"i1","window":"w1"}]},
            {"id":"other","displayName":"Viewer","windows":[{"selector":"x","window":"y"}]}]);
        let (directory, catalogue) = twins(&[("A", "1"), ("B", "2")], apps);
        let bind = |name, directory: &Value, catalogue: &Value| {
            twin_binding("test", "A", "edit", name, directory, catalogue, None)
        };
        for name in [None, Some("Editor"), Some("EDIT")] {
            let bound = bind(name, &directory, &catalogue).unwrap();
            assert_eq!((&bound["rootWindow"], &bound["surface"]), (&json!("w1"), &json!("s1")));
        }
        // The other app's name never selects this window.
        assert_eq!(bind(Some("Viewer"), &directory, &catalogue), Err(NOT_FRONT));
        for (path, value) in [
            ("/stopReasons", json!(["partial"])),
            ("/appName", json!("viewer")),
            ("/session", json!("old")),
            ("/windows/0/appIsForeground", json!(false)),
            ("/windows/0/window/nativeWindow", json!(false)),
        ] {
            let mut bad = catalogue.clone();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(bind(None, &directory, &bad).is_err(), "{path}");
        }
        // One match with an unfinished search proves nothing about others.
        let mut one = directory.clone();
        one["applications"].as_array_mut().unwrap().pop();
        assert_eq!(bind(None, &one, &catalogue), Err(TWINS));
    }

    #[test]
    fn two_windows_of_one_app_with_one_title_are_never_guessed() {
        let apps = json!([{"id":"app","displayName":"Editor",
            "windows":[{"selector":"i1","window":"w1"},{"selector":"i2","window":"w2"}]}]);
        let (directory, catalogue) = twins(&[("A", "1"), ("A", "2")], apps);
        let bind =
            |known: Option<&Value>| twin_binding("test", "A", "edit", Some("Editor"), &directory, &catalogue, known);
        assert_eq!(bind(None), Err(TWINS));
        // The same handle was bound before, when its title was its own.
        let known = json!({"instance":"i2","rootWindow":"w2"});
        assert_eq!(bind(Some(&known)).unwrap()["surface"], "s2");
        for stale in [
            json!({"instance":"i2","rootWindow":"w1"}),
            json!({"instance":"i3","rootWindow":"w3"}),
        ] {
            assert_eq!(bind(Some(&stale)), Err(TWINS));
        }
    }

    #[test]
    fn a_private_read_can_say_that_its_app_is_not_in_front_and_nothing_more() {
        let directory = json!({"kind":"applications","windowTitle":{"complete":true},
            "applications":[{"displayName":"Mail","isRunning":true}]});
        assert!(other_app(&directory, Some("Notes")));
        assert!(!other_app(&directory, Some("Mail")));
        let mut partial = directory.clone();
        partial["windowTitle"]["complete"] = json!(false);
        let mut unnamed = directory.clone();
        unnamed["applications"][0]["displayName"] = json!(null);
        for bad in [partial, unnamed, json!({})] {
            assert!(!other_app(&bad, Some("Notes")));
        }
    }

    #[test]
    fn captions_come_only_from_the_requested_catalogue() {
        let reply = json!({"session":"s","platform":"windows","kind":"windowCatalogue","appName":"Notes",
            "windows":[{"window":{"title":"a"}},{"window":{"title":""}},{"window":{}}]});
        assert_eq!(captions("s", "Notes", &reply).unwrap(), ["a"]);
        assert!(captions("old", "Notes", &reply).is_err());
        assert!(captions("s", "Mail", &reply).is_err());
        assert!(captions("s", "Notes", &json!({"session":"s"})).is_err());
    }

    #[test]
    fn app_actions_carry_only_a_name() {
        for (kind, app) in [("open", "Paint"), ("activate", "สมุดจด")] {
            let action = json!({"version":1,"kind":kind,"app":app});
            assert!(matches!(Action::parse(&action), Ok(Action::Reach)));
        }
        for app in [
            "C:\\Windows\\notepad.exe",
            "https://example.test",
            "a/b",
            "shell:AppsFolder",
            "-app",
            "..\\x",
            " Paint",
            "Paint \u{202e}",
        ] {
            for kind in ["open", "activate"] {
                assert!(
                    Action::parse(&json!({"version":1,"kind":kind,"app":app})).is_err(),
                    "{app}"
                );
            }
        }
        for bad in [
            json!({"version":1,"kind":"open"}),
            json!({"version":1,"kind":"open","app":"Paint","arguments":"/x"}),
            json!({"version":1,"kind":"open","app":"Paint","text":"x"}),
            json!({"version":1,"kind":"wait","app":"Paint"}),
            json!({"version":1,"kind":"wait","app":"Paint","seconds":0}),
            json!({"version":1,"kind":"wait","app":"Paint","seconds":10.5}),
            json!({"version":1,"kind":"wait","seconds":1}),
        ] {
            assert!(Action::parse(&bad).is_err());
        }
        let wait = json!({"version":1,"kind":"wait","app":"Paint","seconds":0.5});
        assert!(matches!(Action::parse(&wait), Ok(Action::Reach)));
    }

    #[test]
    fn only_validated_window_pixels_can_authorize_input() {
        let target = json!({"surface":"s"});
        let (image, _) = Image::decode(captured(), &target).unwrap();
        let mut replacement = image.clone();
        replacement.capture = "image-2".into();
        assert!(image.matches(&replacement));
        assert_eq!(image.fingerprint(), replacement.fingerprint());
        replacement.hash.as_mut().unwrap()[0] ^= 1;
        assert!(!image.matches(&replacement));
        assert_ne!(image.fingerprint(), replacement.fingerprint());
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
        let Dispatch::Driver(intent, point) = click(3, 2, true).unwrap() else {
            panic!()
        };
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
        assert!(matches!(physical(-2), Ok(Dispatch::Driver(_, Some([-2, 24])))));
        assert!(physical(-1).is_err());
        assert!(physical(i32::MIN).is_err());
    }

    fn gesture(op: &Value) -> Result<Dispatch> {
        let target = json!({"surface":"s"});
        let (image, _) = Image::decode(captured(), &target)?;
        let Action::Write(app, input) = Action::parse(op)? else {
            return Err(STALE);
        };
        image.intent(target, input, app.is_some())
    }

    #[test]
    fn wheel_is_anchored_and_does_not_emit_an_extra_click() {
        for direction in ["left", "right", "up", "down"] {
            let request = json!({"version":1,"kind":"scroll","app":"Edit","x":3,"y":2,
                "direction":direction,"pages":0.5});
            let expected = json!({"kind":"scroll","globalInput":true,
                "parameters":{"x":-2,"y":24,"direction":direction,"pages":0.5}});
            assert_eq!(gesture(&request).unwrap(), Dispatch::Driver(expected, Some([-2, 24])));
        }
        let valid = json!({"version":1,"kind":"scroll","x":-8,"y":20,"direction":"up"});
        let Dispatch::Driver(intent, _) = gesture(&valid).unwrap() else {
            panic!()
        };
        assert_eq!(intent["parameters"]["pages"], 1.0);
        for (field, value) in [
            ("direction", json!("next")),
            ("x", json!(-9)),
            ("y", json!(21)),
            ("pages", json!(0)),
            ("pages", json!(10.01)),
            ("pages", Value::Null),
            ("element", json!(1)),
            ("button", json!("right")),
        ] {
            let mut bad = valid.clone();
            bad[field] = value;
            assert!(gesture(&bad).is_err());
        }
    }

    #[test]
    fn drag_is_one_bounded_gesture_with_two_distinct_points() {
        let valid = json!({"version":1,"kind":"drag","app":"Edit","x":0,"y":0,"end_x":3,"end_y":2});
        let expected = json!({"kind":"drag","globalInput":true,
            "parameters":{"fromX":-8,"fromY":20,"toX":-2,"toY":24}});
        assert_eq!(gesture(&valid).unwrap(), Dispatch::Driver(expected, Some([-8, 20])));
        for (field, value) in [
            ("x", json!(-1)),
            ("end_x", json!(4)),
            ("end_y", json!(3)),
            ("end_x", Value::Null),
            ("button", json!("left")),
        ] {
            let mut bad = valid.clone();
            bad[field] = value;
            assert!(gesture(&bad).is_err());
        }
        let mut same = valid;
        same["x"] = json!(3);
        same["y"] = json!(2);
        assert!(gesture(&same).is_err());
    }

    #[test]
    fn allow_navigation_aliases_but_reserve_system_shortcuts() {
        use super::super::keys::Chord;
        assert_eq!(chord("Ctrl+ArrowLeft"), Ok("ctrl+Left".into()));
        assert_eq!(chord("Page Down"), Ok("Page_Down".into()));
        assert_eq!(chord("spacebar"), Ok("space".into()));
        // A system shortcut is sent only behind a question that names it.
        for (reserved, sent) in [
            ("Alt+Tab", "alt+Tab"),
            ("win+r", "super+r"),
            ("ctrl+shift+Esc", "ctrl+shift+Escape"),
            ("Cmd+K", "super+k"),
        ] {
            assert_eq!(chord(reserved), Ok(sent.into()));
            let chord = Chord::parse(reserved).unwrap();
            assert!(chord.risk().is_some() && chord.leaves() && chord.warning().is_some());
        }
        // Esc stays the person's stop key. Every form of it needs the handshake.
        for reserved in ["Esc", "Escape", "ctrl+shift+Esc"] {
            assert!(Chord::parse(reserved).unwrap().escape());
        }
        for refused in ["ctrl+alt+Delete", "ctrl+hyper+a", "ctrl+", "Escape now"] {
            assert!(chord(refused).is_err());
        }
    }

    #[test]
    fn typed_actions_are_explicit_and_never_fall_back_to_code_or_elements() {
        assert!(Action::parse(&json!({"kind":"read","app":"Edit","full":true})).is_ok());
        assert!(Action::parse(&json!({"version":1,"kind":"key","text":"Escape now"})).is_err());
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
                "one\ntwo",
                json!({"kind":"insert","globalInput":true,"parameters":{"text":"one\rtwo"}}),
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
            assert_eq!(
                image.intent(json!({}), input, true).unwrap(),
                Dispatch::Driver(expected, None)
            );
        }
        // The approved text goes to the clipboard as it is. The driver only gets the keys.
        let request = json!({"version":1,"kind":"paste","app":"edit","text":"one\ntwo"});
        let Action::Write(Some("edit"), input) = Action::parse(&request).unwrap() else {
            panic!()
        };
        assert!(matches!(input, Input::Paste("one\ntwo")));
        assert_eq!(
            image.intent(json!({}), input, true).unwrap(),
            Dispatch::Driver(
                json!({"kind":"key","globalInput":true,"parameters":{"key":"ctrl+v"}}),
                None
            )
        );
        for request in [
            json!({"kind":"read","view":"tree"}),
            json!({"version":1,"kind":"launch","app":"edit"}),
            json!({"version":1,"kind":"click","element":1,"app":"edit"}),
            json!({"version":1,"kind":"type","text":"one\ttwo"}),
            json!({"version":1,"kind":"paste","text":"no app"}),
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
