//! The picture of one approved window for a model that runs elsewhere, as
//! screenshot_budget.py and live_brain.py send it. Each request takes the
//! newest one along and drops it, and the history never gets it. A model that
//! takes none goes on with short captions. The session asks before all of it.
use super::{
    batch, dry, failure::TOO_LARGE, guide, instructions, interrupted, numbered, parse_json, proposal_with, restart,
    screen, visual, AtomicBool, Expect, Invocation, Planner, Request, Turn, Value, WindowImage, WindowList, INVALID,
    LOCAL, READ_FIRST, STEP_BYTES, STOPPED,
};
use crate::native_agent::hosted;
use crate::picture::{encode, Fit, Map, Recipe, Refused, Source};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::json;
use std::{
    borrow::Cow,
    cell::Cell,
    rc::Rc,
    sync::{Mutex, MutexGuard, PoisonError},
};

/// IMAGE_BUDGET of screenshot_budget.py, in characters of the data URL.
const BUDGET: usize = 768 * 1024;
/// A whole request. Every text in it has a smaller bound of its own.
const MAX_REQUEST: usize = 1024 * 1024;
/// PICTURE_B64_MAX of live_brain.py. The realtime servers hang up on more.
const REALTIME: usize = 200_000;
/// As in Python, the lowest quality still goes after a 413 if it misses the smaller limit but helps.
const LAST_TRY: Recipe = Recipe {
    qualities: &[30],
    max_bytes: Recipe::CHAT.max_bytes,
    ..Recipe::CHAT_COMPACT
};
const LONGEST: &str = "VAYUN_BRAIN_PICTURE_MAX";
const NO_PICTURE: &str =
    "Vayun could not make a picture of this window that is small enough to send. Nothing was sent.";
pub(super) const TAKES_NONE: &str =
    "This model takes no pictures. Start the task again, and Vayun asks to share text from the window instead.";

/// A covered window has nothing else to work from.
pub(in crate::native_agent) const NEEDS: &str =
    "This model takes no pictures, and a task in the background needs them. Choose a model that can see images.";

/// The same once a task found it out. The next one can work from the window's controls.
pub(in crate::native_agent) const REFUSED: &str = "This model takes no pictures. Start the background task again, and Vayun asks to share the window's controls as text instead. Or choose a model that can see images.";

/// Models that refused a picture since Vayun started, so that no task pays to learn it twice.
static BLIND: Mutex<Vec<String>> = Mutex::new(Vec::new());
const MOST_BLIND: usize = 64;

fn blind() -> MutexGuard<'static, Vec<String>> {
    BLIND.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A name never leaves the list. A task could otherwise ask about captions and then send pictures.
fn remember(blind: &mut Vec<String>, name: &str) {
    if blind.len() < MOST_BLIND && !blind.iter().any(|known| known == name) {
        blind.push(name.to_owned());
    }
}

/// The provider, the model and the address of the person's own server. Never a key.
fn name(launch: &Invocation) -> String {
    let values: Vec<_> = launch.env.iter().map(|(_, value)| value.as_str()).collect();
    values.join("\n")
}

/// Whether the tasks of this worker send pictures. Its question says the same.
pub(in crate::native_agent) fn takes(launch: &Invocation) -> bool {
    hosted::worker(launch).is_some_and(|worker| worker.pictures) && !takes_none(launch)
}

/// Whether this model refused a picture since Vayun started. The next task can then work from the controls.
pub(crate) fn takes_none(launch: &Invocation) -> bool {
    blind().contains(&name(launch))
}

/// What a request with a picture found out, also if it was cut off.
#[derive(Clone, Copy, Default)]
struct Found {
    /// Requests made after the first one.
    more: usize,
    /// The server takes only a smaller picture.
    compact: bool,
    /// The model takes none.
    refused: bool,
}

/// Anthropic's server makes a larger picture smaller by itself, and the model's points are then pixels of that one,
/// as its guide to coordinates in pictures says. These limits hold for every one of its models.
const ANTHROPIC_EDGE: u32 = 1568;
const ANTHROPIC_PATCHES: u32 = 1568;
const PATCH: u32 = 28;

/// The size a picture must have so that this server never scales it.
fn unscaled(size: [u32; 2]) -> [u32; 2] {
    let fits = |[width, height]: [u32; 2]| {
        width.max(height).next_multiple_of(PATCH) <= ANTHROPIC_EDGE
            && width.div_ceil(PATCH) * height.div_ceil(PATCH) <= ANTHROPIC_PATCHES
    };
    if fits(size) {
        return size;
    }
    let longest = size[0].max(size[1]).min(ANTHROPIC_EDGE);
    let mut smaller = (1..=longest).rev().map(|edge| Fit::Longest(edge).size(size));
    smaller.find(|size| fits(*size)).unwrap_or(size)
}

/// What the numbers of a point count, for a window's picture as the driver took it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Points {
    Pixels,
    /// Realtime models point on a grid of 0 to 1000, as in live_brain.py.
    Grid([u32; 2]),
    /// Pixels of the smaller picture that was sent.
    Scaled(Map),
}

impl Points {
    /// The window picture's pixel. None outside the picture: the model then meant something else.
    pub(super) fn there(self, at: u64, axis: usize) -> Option<u64> {
        match self {
            Self::Pixels => Some(at),
            Self::Grid(size) => (at <= 1000).then(|| pixel(at, size[axis])),
            Self::Scaled(map) => along(axis, at, |point| map.to_source(point)),
        }
    }

    /// The point that `there` brings to this pixel.
    pub(super) fn back(self, at: u64, axis: usize) -> Option<u64> {
        match self {
            Self::Pixels => Some(at),
            Self::Grid(size) => Some(grid(at, size[axis])),
            Self::Scaled(map) => along(axis, at, |point| map.to_sent(point)),
        }
    }
}

fn along(axis: usize, at: u64, map: impl FnOnce([u32; 2]) -> Option<[u32; 2]>) -> Option<u64> {
    let mut point = [0; 2];
    point[axis] = u32::try_from(at).ok()?;
    Some(map(point)?[axis].into())
}

pub(super) struct Sight {
    on: bool,
    /// What the first question said of this task. A refused picture does not change it.
    began_on: bool,
    grid: bool,
    /// The model is Anthropic's own, also behind a router.
    anthropic: bool,
    compact: bool,
    name: String,
    size: Option<[u32; 2]>,
    points: Points,
    found: Rc<Cell<Found>>,
}

impl Sight {
    pub(super) fn new(launch: &Invocation) -> Self {
        let on = takes(launch);
        Self {
            on,
            began_on: on,
            grid: hosted::worker(launch).is_some_and(|worker| worker.origin.realtime()),
            // The provider's name, or the start of the model's name at a router.
            anthropic: launch
                .env
                .iter()
                .take(2)
                .any(|(_, value)| value.to_ascii_lowercase().contains("anthropic")),
            compact: false,
            name: name(launch),
            size: None,
            points: Points::Pixels,
            found: Default::default(),
        }
    }

    pub(super) fn on(&self) -> bool {
        self.on
    }

    pub(super) fn began_on(&self) -> bool {
        self.began_on
    }

    /// The pixels of the picture that goes with the next request.
    pub(super) fn size(&self) -> Option<[u32; 2]> {
        self.size
    }

    /// How this model counts the points of a window's picture, and the size it gets it in.
    pub(super) fn points(&self, source: [u32; 2]) -> (Points, [u32; 2]) {
        let sent = if self.anthropic { unscaled(source) } else { source };
        if self.grid {
            (Points::Grid(source), sent)
        } else if sent != source {
            (Points::Scaled(Map { source, sent }), sent)
        } else {
            (Points::Pixels, sent)
        }
    }

    /// A point of the window's picture in the words of an answer to this model.
    pub(super) fn place(&self, at: [i32; 2], source: [u32; 2]) -> String {
        let (points, [w, h]) = if self.on {
            self.points(source)
        } else {
            (Points::Pixels, source)
        };
        let back = |axis: usize| points.back(u64::try_from(at[axis]).ok()?, axis);
        let (Some(x), Some(y)) = (back(0), back(1)) else {
            return "a point that cannot be told".into();
        };
        match points {
            Points::Grid(_) => format!("({x}, {y}) on the 0 to 1000 grid of the app's latest picture"),
            _ => format!("({x}, {y}) in the app's latest picture ({w}x{h} px)"),
        }
    }

    /// After a 413 in an earlier turn.
    #[cfg(test)]
    pub(super) fn small(launch: &Invocation) -> Self {
        Self {
            compact: true,
            ..Self::new(launch)
        }
    }
}

const PIXELS: &str = "Use integer pixels from its top left, never desktop or normalized coordinates.";
const GRID: &str = "Give points as integers from 0 to 1000 across that image: x from its left edge to its right edge, y from its top edge to its bottom edge. Never give pixels.";

fn rules(guided: Option<bool>, grid: bool) -> String {
    match guided {
        None if grid => visual::RULES.replace(PIXELS, GRID),
        None => visual::RULES.into(),
        Some(false) => guide::START.replace("propose a caption read", "propose a read"),
        Some(true) => guide::rules(guide::Evidence::Picture(if grid { GRID } else { PIXELS })),
    }
}

/// What each of the background rules says of points, for a model that points on a grid.
const BACKGROUND: [(&str, &str); 3] = [
    (
        "Use exact integer window pixels from the top left of the latest approved image. Never guess. No element IDs, desktop or normalized coordinates,",
        "Use the latest approved image. Never guess. No element IDs, desktop coordinates,",
    ),
    (
        "Use only integer pixels inside the latest approved image of that same window. Measure both points from its top left. No guesses, normalized or desktop coordinates,",
        "Use only the latest approved image of that same window. No guesses, desktop coordinates,",
    ),
    (
        "Use only integer pixels inside the latest approved image, from its top left.",
        "Use only the latest approved image.",
    ),
];

fn background(pixels: &str, grid: bool) -> String {
    if !grid {
        return pixels.to_owned();
    }
    let rules = BACKGROUND
        .iter()
        .fold(pixels.to_owned(), |rules, (pixels, image)| rules.replace(pixels, image));
    format!("{rules}\n{GRID}")
}

/// `_pixel` of live_brain.py, for the window's picture as the driver took it.
fn pixel(at: u64, side: u32) -> u64 {
    (at as f64 / 1000. * f64::from(side.saturating_sub(1))).round_ties_even() as u64
}

/// The point of the grid that `pixel` brings back to this one.
fn grid(at: u64, side: u32) -> u64 {
    (at as f64 * 1000. / f64::from(side.saturating_sub(1).max(1))).round_ties_even() as u64
}

const AXES: [(&str, usize); 4] = [("x", 0), ("y", 1), ("end_x", 0), ("end_y", 1)];

/// None if a point is outside the picture. It is never moved into it.
fn to_pixels(action: &mut Value, points: Points) -> Option<()> {
    for (field, axis) in AXES {
        if let Some(at) = action.get_mut(field) {
            *at = points.there(at.as_u64()?, axis)?.into();
        }
    }
    Some(())
}

/// How the answer to a request with a picture is read.
pub(super) struct Seen {
    frame: visual::Frame,
    guide: bool,
    dry: Option<dry::Ask>,
    points: Points,
}

impl Seen {
    pub(super) fn read(&self, content: &str) -> Option<Turn> {
        if let Some(ask) = &self.dry {
            return dry::decode(content, ask);
        }
        if self.guide {
            let size = self.frame.size();
            let there = |at, axis: usize| self.points.there(at, axis).filter(|at| *at < u64::from(size[axis]));
            return guide::decode(content, &self.frame.app, there).or_else(|| proposal_with(content, |_| false));
        }
        if content.len() > STEP_BYTES {
            return None;
        }
        let mut root = parse_json(content.as_bytes())?;
        if let Some(action) = root.get_mut("action").filter(|_| self.points != Points::Pixels) {
            to_pixels(action, self.points)?;
        }
        super::framed(root, content.len(), &self.frame)
    }

    /// The same turn without the picture.
    pub(super) fn captions(&self) -> Expect {
        if let Some(ask) = &self.dry {
            Expect::Dry(ask.clone())
        } else if self.guide {
            Expect::Guide(Some(self.frame.app.clone()))
        } else {
            Expect::Step
        }
    }

    /// A queue of steps goes with a picture only, as for a local model.
    pub(super) fn plans(&self) -> bool {
        self.frame.capacity != 0
    }
}

pub(super) struct Picture<'a> {
    media: &'static str,
    data: Cow<'a, str>,
}

impl Picture<'_> {
    fn head(&self) -> usize {
        "data:;base64,".len() + self.media.len()
    }

    /// Characters of the data URL, which Python's limits count.
    pub(super) fn size(&self) -> usize {
        self.head() + self.data.len()
    }
}

/// One request with one picture. No Debug or Clone.
pub(super) struct Shown {
    /// The provider's form, still without the picture.
    pub(super) body: Value,
    /// The same request for a model that takes no pictures. None if the task needs them.
    pub(super) captions: Option<Value>,
    pub(super) expect: Expect,
    png: String,
    /// The size that the model's points are for.
    fit: Fit,
    compact: bool,
    /// Whether the task has one more request left.
    pub(super) spare: bool,
    found: Rc<Cell<Found>>,
}

impl Shown {
    fn note(&self, change: impl FnOnce(&mut Found)) {
        let mut found = self.found.get();
        change(&mut found);
        self.found.set(found);
    }

    /// Called just before a second request, so that it counts even if it is cut off.
    pub(super) fn again(&self) {
        self.note(|found| found.more += 1);
    }

    pub(super) fn refused(&self) {
        self.note(|found| found.refused = true);
    }

    fn original(&self) -> Picture<'_> {
        Picture {
            media: "image/png",
            data: Cow::Borrowed(&self.png),
        }
    }

    /// None if no quality fits the recipe's limit.
    fn jpeg(&self, recipe: &Recipe, stop: &AtomicBool) -> Result<Option<Picture<'_>>, &'static str> {
        let png = STANDARD.decode(&self.png).map_err(|_| NO_PICTURE)?;
        let mut recipe = *recipe;
        if self.fit != Fit::Same {
            recipe.fit = self.fit;
        }
        match encode(Source::Png(&png), &recipe, &|| interrupted(stop)) {
            Ok(jpeg) => Ok(Some(Picture {
                media: "image/jpeg",
                data: Cow::Owned(STANDARD.encode(jpeg.bytes())),
            })),
            Err(Refused::Cancelled) => Err(STOPPED),
            Err(Refused::OverLimit) => Ok(None),
            Err(_) => Err(NO_PICTURE),
        }
    }

    fn small(&self, stop: &AtomicBool) -> Result<Option<Picture<'_>>, &'static str> {
        let jpeg = match self.jpeg(&Recipe::CHAT_COMPACT, stop)? {
            None => self.jpeg(&LAST_TRY, stop)?,
            fits => fits,
        };
        Ok(jpeg.map(|jpeg| {
            let png = self.original();
            if self.fit != Fit::Same || jpeg.size() < png.size() {
                jpeg
            } else {
                png
            }
        }))
    }

    pub(super) fn picture(&self, stop: &AtomicBool) -> Result<Picture<'_>, &'static str> {
        if self.compact {
            if let Some(small) = self.small(stop)? {
                return Ok(small);
            }
        }
        let png = self.original();
        if self.fit == Fit::Same && png.size() <= BUDGET {
            return Ok(png);
        }
        self.jpeg(&Recipe::CHAT, stop)?.ok_or(NO_PICTURE)
    }

    /// After a 413: once, and only if it is smaller than what was `sent`.
    pub(super) fn smaller(&self, sent: usize, stop: &AtomicBool) -> Result<Option<Picture<'_>>, &'static str> {
        if self.compact || !self.spare {
            return Ok(None);
        }
        let small = self.small(stop)?.filter(|small| small.size() < sent);
        if small.is_some() {
            self.note(|found| found.compact = true);
        }
        Ok(small)
    }

    /// The whole request. An image block for Anthropic, and an image_url part for all who speak OpenAI's form.
    pub(super) fn wire(&self, provider: &str, picture: &Picture<'_>) -> Result<String, &'static str> {
        let (image, slot, head) = if provider == "anthropic" {
            let source = json!({"type":"base64","media_type":picture.media,"data":""});
            (json!({"type":"image","source":source}), r#""data":"""#, String::new())
        } else {
            let head = format!("data:{};base64,", picture.media);
            (json!({"type":"image_url","image_url":{"url":""}}), r#""url":"""#, head)
        };
        let mut body = self.body.clone();
        let user = body["messages"]
            .as_array_mut()
            .and_then(|all| all.last_mut())
            .ok_or(INVALID)?;
        let text = user["content"].take();
        user["content"] = json!([{"type":"text","text":text}, image]);
        let text = serde_json::to_string(&body).map_err(|_| INVALID)?;
        if text.len() + picture.size() > MAX_REQUEST {
            return Err(TOO_LARGE);
        }
        fill(&text, slot, &head, &picture.data).ok_or(INVALID)
    }

    fn realtime(&mut self, longest: u32, stop: &AtomicBool) -> Result<String, &'static str> {
        if longest == 0 && self.png.len() <= REALTIME {
            return Ok(std::mem::take(&mut self.png));
        }
        let jpeg = self.jpeg(&Recipe::realtime(longest), stop)?.ok_or(NO_PICTURE)?;
        Ok(jpeg.data.into_owned())
    }
}

/// Puts a picture into the one empty field `slot` of a request in JSON. Base64 needs no escape there, so its letters are
/// copied once and nothing else walks over them.
pub(super) fn fill(text: &str, slot: &str, head: &str, data: &str) -> Option<String> {
    // Every quote in a text is escaped, so only the empty field itself matches.
    let at = text.find(slot).filter(|at| text.rfind(slot) == Some(*at))? + slot.len() - 1;
    let mut wire = String::with_capacity(text.len() + head.len() + data.len());
    for part in [&text[..at], head, data, &text[at..]] {
        wire.push_str(part);
    }
    Some(wire)
}

/// A request in OpenAI's form with a window's PNG in its empty address.
pub(super) fn with_png(body: &Value, png: &str) -> Option<String> {
    let text = serde_json::to_string(body).ok()?;
    fill(&text, r#""url":"""#, "data:image/png;base64,", png)
}

fn longest(set: Option<&str>) -> u32 {
    set.and_then(|value| value.trim().parse().ok()).unwrap_or(0)
}

/// A request for a realtime model, whose texts go in messages of their own, and its picture as base64.
pub(super) fn realtime(request: Request, stop: &AtomicBool) -> Result<(Value, Expect, Option<String>), &'static str> {
    let Request::Picture(mut shown) = request else {
        let (body, expect) = request.text()?;
        return Ok((body, expect, None));
    };
    let longest = longest(crate::login_env::lookup(LONGEST).as_deref());
    let picture = shown.realtime(longest, stop)?;
    Ok((shown.body, shown.expect, Some(picture)))
}

impl Planner {
    /// The same request with the rules for pictures, and with the picture of the read just approved.
    pub(super) fn show(
        &mut self,
        request: Request,
        image: Option<WindowImage>,
        remaining: usize,
        list: Option<&WindowList>,
    ) -> Result<Request, &'static str> {
        let list = list.filter(|_| image.is_some());
        let c = &self.conversation;
        let (captions, guided, planned) = match request {
            Request::Json(body) => (body, None, None),
            Request::Guide(body, app) => (body, Some(app), None),
            Request::Dry(body, ask) => (body, None, Some(ask)),
            _ => return Err(LOCAL),
        };
        // In the background, and in the app picked in Private mode, an input is followed by a read of the same
        // window that the session asks about. The model never goes on from the input alone.
        if c.history.back().is_some_and(|step| {
            let action = &step["action"];
            (self.background && !visual::named_read(action))
                || c.private_app
                    .as_deref()
                    .is_some_and(|app| !super::super::private_drive::allowed(app, action))
        }) {
            return Err(READ_FIRST);
        }
        // A read that found no window has no picture either. The model starts again with a read.
        let last = c.history.back().filter(|step| !restart::lost(step));
        let read = last
            .map(|step| &step["action"])
            .filter(|action| action["kind"] == "read");
        let mut shown = match (read.and_then(|action| action["app"].as_str()), image) {
            (None, None) => None,
            (Some(app), Some(image)) => {
                let png = image.into_png(app)?;
                let mut frame = visual::Frame::from_png(app, &png)?;
                if guided.is_none() && !self.background && !screen::alone(app) {
                    // Zero in Private mode.
                    frame.capacity = self.batch_capacity(remaining);
                    frame.tools = self.tools;
                }
                Some((png, frame))
            }
            _ => return Err(READ_FIRST),
        };
        let mut rules = if self.background {
            let rules = background(
                &visual::background_rules(self.background_gestures, &self.background_editor)?,
                self.sight.grid,
            );
            numbered::covered(rules.into(), list).into_owned()
        } else if let Some(ask) = &planned {
            dry::rules(ask.look, dry::PICTURE)
        } else {
            rules(guided.as_ref().map(Option::is_some), self.sight.grid)
        };
        if guided.is_none() && planned.is_none() {
            rules.push_str(super::TITLES);
        }
        if c.private_app.is_some() {
            rules.push_str(super::PRIVATE);
        } else if guided.is_none() && planned.is_none() && !self.background && !self.takeover.ahead() {
            rules.push_str(&screen::rule());
        }
        rules.push_str(self.takeover.rules());
        let (mut points, mut fit) = (Points::Pixels, Fit::Same);
        if let Some((_, frame)) = &shown {
            let sent;
            (points, sent) = self.sight.points(frame.size());
            if let Points::Scaled(_) = points {
                fit = Fit::Longest(sent[0].max(sent[1]));
            }
            if !self.sight.grid {
                // The caption names the size of the window's picture, or none.
                rules.push_str(&format!(
                    "\nThe image is {}x{} pixels. Give points in these pixels, whatever size a caption names.",
                    sent[0], sent[1]
                ));
            }
        }
        if let Some((_, frame)) = shown.as_ref().filter(|(_, frame)| frame.capacity != 0) {
            rules = format!("{rules}\n{}", batch::rules(frame.capacity));
        }
        if let Some((_, frame)) = &mut shown {
            frame.points = points;
            rules.push_str(&frame.tools.rules());
            frame.numbered = list.is_some() && guided.is_none();
        }
        let mut body = captions.clone();
        if let Some(list) = list {
            if guided.is_some() {
                rules.push_str(numbered::guide());
            } else if !self.background {
                rules.push_str(&numbered::front());
            }
            numbered::attach(&mut body, list)?;
        }
        let system = match body.get_mut("system") {
            Some(system) => system,
            None => &mut body["messages"][0]["content"],
        };
        *system = instructions(&rules, c.previous.is_some(), c.notes.is_some(), c.answer_in());
        self.sight.size = shown.as_ref().map(|(_, frame)| frame.size());
        self.sight.points = points;
        let Some((png, frame)) = shown else {
            return Ok(match (guided, planned) {
                (_, Some(ask)) => Request::Dry(body, ask),
                (Some(app), None) => Request::Guide(body, app),
                (None, None) => Request::Json(body),
            });
        };
        let seen = Seen {
            frame,
            guide: guided.is_some(),
            dry: planned,
            points,
        };
        Ok(Request::Picture(Box::new(Shown {
            body,
            captions: (!self.background).then_some(captions),
            expect: Expect::Picture(seen),
            png,
            fit,
            compact: self.sight.compact,
            spare: remaining > 1,
            found: self.sight.found.clone(),
        })))
    }

    /// Keeps what the request found out and returns the requests left before its answer counts.
    pub(super) fn settle(&mut self, remaining: usize) -> usize {
        let found = self.sight.found.take();
        self.sight.compact |= found.compact;
        if found.refused {
            self.sight.on = false;
            self.sight.points = Points::Pixels;
            remember(&mut blind(), &self.sight.name);
        }
        let left = remaining.saturating_sub(found.more);
        self.held.before = left;
        left
    }

    /// The step just recorded has the window's pixels. The model hears of it as it wrote it.
    pub(super) fn keep_grid(&mut self) {
        self.sight.size = None;
        let points = std::mem::replace(&mut self.sight.points, Points::Pixels);
        if points == Points::Pixels {
            return;
        }
        let Some(step) = self.conversation.history.back_mut() else {
            return;
        };
        let points: serde_json::Map<String, Value> = AXES
            .into_iter()
            .filter_map(|(field, axis)| {
                let given = points.back(step["action"][field].as_u64()?, axis)?;
                Some((field.to_owned(), given.into()))
            })
            .collect();
        if !points.is_empty() {
            step["grid"] = Value::Object(points);
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
