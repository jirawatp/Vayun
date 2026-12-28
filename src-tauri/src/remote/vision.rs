//! The app supplies a previously observed window, only once, only to the opted-in destination.
//! The MCP request has no image, endpoint, key or executable action fields.

use super::status::{enabled, identifier};
use super::{RemoteAction, RemoteHub, Reply};
use crate::settings::Settings;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FRESH: Duration = Duration::from_secs(3);
const MAX_IMAGE: usize = 6 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisionOption {
    pub kind: String,
    pub when: String,
}

#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisionCheck {
    pub(crate) task: String,
    id: String,
    step: String,
    pub(crate) goal: String,
    pub(crate) options: Vec<VisionOption>,
}

impl std::fmt::Debug for VisionCheck {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt.debug_struct("VisionCheck")
            .field("options", &self.options.len())
            .finish()
    }
}

fn short(text: &str, bound: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= bound && !text.chars().any(char::is_control)
}

impl VisionCheck {
    pub(super) fn parse(mut value: Value) -> Option<Self> {
        value.as_object_mut()?.remove("type");
        let check: Self = serde_json::from_value(value).ok()?;
        let valid = check.options.iter().all(|o| {
            matches!(
                o.kind.as_str(),
                "click" | "double_click" | "type" | "key" | "scroll" | "wait"
            ) && short(&o.when, 180)
        });
        (identifier(&check.id)
            && identifier(&check.step)
            && short(&check.task, 256)
            && short(&check.goal, 240)
            && (2..=6).contains(&check.options.len())
            && valid)
            .then_some(check)
    }

    pub(crate) fn result(&self, choice: i32) -> String {
        let choice = if (0..=self.options.len() as i32).contains(&choice) {
            choice
        } else {
            -1
        };
        json!({"type":"vision_result","task":self.task,"id":self.id,"choice":choice}).to_string()
    }
}

#[derive(Clone, PartialEq)]
struct Destination {
    provider: String,
    address: String,
    model: String,
}

impl Destination {
    fn allowed(s: &Settings) -> Option<Self> {
        if !s.decision_vision || !enabled(s) {
            return None;
        }
        crate::decision::validate(&s.decision_provider, &s.decision_address, &s.decision_model).ok()?;
        Some(Self {
            provider: s.decision_provider.clone(),
            address: s.decision_address.clone(),
            model: s.decision_model.clone(),
        })
    }
}

struct Frame {
    observed: Instant,
    data: Arc<Mutex<Option<String>>>,
}

struct Read {
    task: String,
    id: String,
    app: String,
    frame: Option<Frame>,
}

#[derive(Default)]
pub(super) struct Windows {
    allowed: Option<Destination>,
    read: Option<Read>,
}

pub(crate) struct VisualRequest {
    pub image: String,
    ticket: u64,
    destination: Destination,
}

impl Windows {
    pub(super) fn configure(&mut self, settings: &Settings) {
        self.clear();
        self.allowed = Destination::allowed(settings);
    }

    pub(super) fn clear(&mut self) {
        self.read = None;
    }

    pub(super) fn step(&mut self, action: &RemoteAction) {
        if self.allowed.is_none() {
            return;
        }
        let RemoteAction::Step {
            task,
            id,
            code,
            risky: Some(_),
            ..
        } = action
        else {
            return;
        };
        let Some(literal) = code
            .strip_prefix("computer.app(")
            .and_then(|s| s.strip_suffix(").read(view=\"image\")"))
        else {
            return;
        };
        let Ok(app) = serde_json::from_str::<String>(literal) else {
            return;
        };
        if !identifier(id) || !short(&app, 180) || app.chars().all(char::is_numeric) {
            return;
        }
        self.read = Some(Read {
            task: task.clone(),
            id: id.clone(),
            app,
            frame: None,
        });
    }

    pub(super) fn answered(&mut self, id: &str, line: &str) {
        let Some(read) = &mut self.read else { return };
        if read.id != id {
            return;
        }
        let Some(data) = window_image(line, id, &read.app) else {
            self.clear();
            return;
        };
        // A client can disappear after observing. Expire even if no further step ever arrives.
        let frame = Arc::new(Mutex::new(Some(data)));
        let weak = Arc::downgrade(&frame);
        read.frame = Some(Frame {
            observed: Instant::now(),
            data: frame,
        });
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(FRESH).await;
            if let Some(frame) = weak.upgrade() {
                frame.lock().unwrap().take();
            }
        });
    }

    fn take(&mut self, check: &VisionCheck, ticket: u64, now: Instant) -> Option<VisualRequest> {
        let read = self.read.as_ref()?;
        if read.task != check.task || read.id != check.step {
            return None;
        }
        let frame = self.read.take()?.frame?;
        if now.saturating_duration_since(frame.observed) >= FRESH {
            return None;
        }
        let image = frame.data.lock().unwrap().take()?;
        Some(VisualRequest {
            image,
            ticket,
            destination: self.allowed.clone()?,
        })
    }
}

impl RemoteHub {
    pub(crate) fn take_vision(&self, check: &VisionCheck, reply: &Reply) -> Option<VisualRequest> {
        if !self.owns_task(&check.task, reply) {
            return None;
        }
        let mut checks = self.checks.lock().unwrap();
        let ticket = checks.generation;
        checks.vision.take(check, ticket, Instant::now())
    }

    pub(crate) fn viewing(
        &self,
        check: &VisionCheck,
        reply: &Reply,
        request: &VisualRequest,
        settings: &Settings,
    ) -> bool {
        self.current_check(&check.task, reply, request.ticket)
            && Destination::allowed(settings).as_ref() == Some(&request.destination)
    }
}

pub(crate) fn caption_matches(caption: &str, app: &str) -> bool {
    if caption.contains("Coordinate mapping: stale")
        || caption.contains("Coordinate mapping: unavailable")
        || caption.contains("coordinate mapping=unavailable")
    {
        return false;
    }
    // The driver can put a separate "Image: Window 0" marker and the window state in
    // the observation body, then dimensions and a reference in the picture's own caption.
    let mut lines = caption.lines().filter_map(|l| l.strip_prefix("Image: window "));
    let Some(dimensions) = lines.next().and_then(|s| s.split_once(" px")) else {
        return false;
    };
    if lines.next().is_some() {
        return false;
    }
    let Some((w, h)) = dimensions.0.split_once('x') else {
        return false;
    };
    if ![w, h]
        .iter()
        .all(|v| v.parse::<u32>().is_ok_and(|d| (1..=8192).contains(&d)))
    {
        return false;
    }
    let mut windows = caption
        .lines()
        .filter_map(|l| l.strip_prefix("Window "))
        .filter(|s| s.as_bytes().first().is_some_and(u8::is_ascii_digit));
    let Some((title, name)) = windows.next().and_then(|s| s.rsplit_once(", App: ")) else {
        return false;
    };
    if windows.next().is_some() {
        return false;
    }
    let number = title.split(':').next().unwrap_or_default();
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let header = format!("Image: Window {number}");
    let reference = format!("Window reference: {number}");
    let note = format!("Image note (Window {number}): Window state ");
    if caption.lines().any(|line| {
        (line.starts_with("Image: ") && !line.starts_with("Image: window ") && line != header)
            || (line.starts_with("Window reference") && line != reference)
            || (line.starts_with("Image note (Window ") && !line.starts_with(&note))
    }) {
        return false;
    }
    let name = name.split_once("; ").map_or(name, |(first, _)| first).trim();
    let name = serde_json::from_str::<String>(name).unwrap_or_else(|_| name.to_owned());
    // A window title may contain "onScreen=true". A false/unknown driver sample always vetoes.
    name.to_lowercase() == app.to_lowercase()
        && caption.contains("onScreen=true")
        && caption.split("onScreen=").skip(1).all(|s| s.starts_with("true"))
        && caption.lines().any(|line| {
            (line.starts_with("Window state ") || line.starts_with(&note)) && line.contains("onScreen=true")
        })
}

fn window_image(line: &str, id: &str, app: &str) -> Option<String> {
    if line.len() > MAX_IMAGE + 1024 * 1024 {
        return None;
    }
    let mut result: Value = serde_json::from_str(line).ok()?;
    if result["dir"] != "reply"
        || result["type"] != "step_result"
        || result["outcome"] != "ran"
        || result["note"] != ""
        || result["is_error"] != false
        || result["id"] != id
    {
        return None;
    }
    let mut caption = String::new();
    let mut png = None;
    for block in result["content"].as_array_mut()? {
        match block["type"].as_str()? {
            "text" => {
                caption.push_str(block["text"].as_str()?);
                caption.push('\n');
                if caption.len() > 128 * 1024 {
                    return None;
                }
            }
            "image" if png.is_none() && block["mimeType"] == "image/png" => {
                let Value::String(data) = block["data"].take() else {
                    return None;
                };
                if data.len() > MAX_IMAGE || !data.starts_with("iVBORw0KGgo") {
                    return None;
                }
                png = Some(data);
            }
            _ => return None,
        }
    }
    if !caption_matches(&caption, app) {
        return None;
    }
    png
}

#[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
mod tests;
