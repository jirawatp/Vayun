//! The area mode of `watch_and_click`: click the kind of block the person
//! agreed to, wherever it shows inside an area they agreed to. This file is
//! the loop and its reasons to stop, ported from `AreaClicker` in
//! watch_area.py. The desktop is behind `World`, so that every reason has a
//! test. No picture or window text is kept, logged or put into an answer.
mod place;
mod preview;
#[cfg(test)]
mod tests;

pub(super) use place::{area_box, model_scale, shown_text, Asking};
use place::{model_view, EDGE};
pub(super) use preview::preview;

use std::time::Duration;
use vayun_vision::{
    block::{self, Block},
    grid::{self, Grid},
    labels,
    watch::words::{self, Word},
    Rect, Rgb,
};

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// From asking for a picture to a click on it.
const MAX_AGE: Duration = ms(600);
const STALE_LIMIT: u32 = 2;
const FIRST_STALE_LIMIT: u32 = 3;
const MIN_GAP: Duration = ms(100);
const NO_REACTION: u32 = 3;
const ABSENT_FRAMES: u32 = 15;
const ABSENT_TIME: Duration = Duration::from_secs(3);
/// Without a new frame for this long the driver is read instead.
const STILL_WAIT: Duration = ms(150);
/// How long a clicked block may take to change in the frames.
const REACT_WAIT: Duration = ms(300);
const FIRST_FRAME_WAIT: Duration = Duration::from_secs(1);
/// The frames have no text and no title. The driver looks this often.
const CHECK_EVERY: Duration = Duration::from_secs(1);
const CHECK_DEADLINE: Duration = Duration::from_secs(1);
/// A look again before a click that Windows would join to the last one.
const APART: Duration = ms(100);
/// How often it is asked whether the person has finished speaking.
const HELD: Duration = ms(20);
/// Under this score the model found nothing.
const MIN_SCORE: f64 = 0.15;

pub(super) type Lines = Vec<(String, [u32; 4])>;

/// Every way out, before the question and after the yes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Why {
    LimitSeconds,
    LimitClicks,
    Paused,
    UserInput,
    NoStopKey,
    FrontChanged,
    FrontUnknown,
    NoPicture,
    WindowChanged,
    OutsideChanged,
    Covered,
    NewText,
    Absent,
    NoReaction,
    Edge,
    ClickFailed,
    DriverTimeout,
    Model,
    TooSlow,
    ChangedWhileAsked,
    NotABlock,
    BadArea,
    NoPreview,
}

impl Why {
    fn text(self) -> &'static str {
        match self {
            Self::LimitSeconds => "the time limit",
            Self::LimitClicks => "the click limit",
            Self::Paused => "the run was paused",
            Self::UserInput => "you used the mouse or keyboard",
            Self::NoStopKey => "the overlay could not step aside and hold the stop key, so nothing was clicked",
            Self::FrontChanged => "another app came to the front",
            Self::FrontUnknown => "the app in front cannot be read",
            Self::NoPicture => "no usable picture of the window",
            Self::WindowChanged => "the window is not the one agreed to any more",
            Self::OutsideChanged => "the window around the area changed",
            Self::Covered => "something came over the area",
            Self::NewText => "new words showed in the area",
            Self::Absent => "the target did not show in the area",
            Self::NoReaction => "the clicks did not change anything",
            Self::Edge => "the target is at the area's edge",
            Self::ClickFailed => "a click failed",
            Self::DriverTimeout => "the driver did not answer in time",
            Self::Model => "the local model could not answer",
            Self::TooSlow => "the pictures were too old to click on, several in a row",
            Self::ChangedWhileAsked => "the window changed while you were asked, so nothing was clicked",
            Self::NotABlock => "the first candidate is not a block that can be held to",
            Self::BadArea => "the area cannot be used",
            Self::NoPreview => "the question could not show the area",
        }
    }
}

/// Why it ended, in words of our own. `cut` marks a target that may lie past
/// the edge of the area.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct End {
    pub(super) why: Why,
    detail: String,
    cut: bool,
}

impl End {
    pub(super) fn new(why: Why, detail: impl Into<String>) -> Self {
        Self {
            why,
            detail: detail.into(),
            cut: false,
        }
    }

    pub(super) fn missed(miss: Miss) -> Self {
        Self {
            why: Why::Absent,
            cut: miss.cut,
            detail: miss.text,
        }
    }

    pub(super) fn not_a_block(why: block::Why) -> Self {
        let miss = Miss::block(why, None);
        Self {
            why: Why::NotABlock,
            detail: miss.text,
            cut: miss.cut,
        }
    }

    /// For the end before any click, the question included.
    pub(super) fn not_run(&self, area: Option<(Rect, [i32; 2])>) -> String {
        format!("Not run: {}{}", self.reason(), self.hint(area))
    }

    fn reason(&self) -> String {
        if self.detail.is_empty() {
            format!("{}.", self.why.text())
        } else {
            format!("{} ({}).", self.why.text(), self.detail)
        }
    }

    fn hint(&self, area: Option<(Rect, [i32; 2])>) -> String {
        match area {
            Some(([l, t, r, b], [w, h])) if self.cut => format!(
                " The region [{l}, {t}, {r}, {b}] may cut off part of the grid, or be in other pixels than the \
                 window's {w}x{h} px picture: look at the window again and give its whole grid or game area, last \
                 row and column included, in that picture's pixels."
            ),
            _ => String::new(),
        }
    }
}

/// The model or the colour found nothing to click this time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Miss {
    text: String,
    cut: bool,
}

impl Miss {
    fn low(score: f64) -> Self {
        Self {
            text: format!("nothing stood out (score {score:.2})"),
            cut: false,
        }
    }

    fn outside([x, y]: [i32; 2]) -> Self {
        Self {
            text: format!("the model pointed outside the area, at ({x}, {y})"),
            cut: true,
        }
    }

    fn block(why: block::Why, kept: Option<Block>) -> Self {
        let hex = |[r, g, b]: [u8; 3]| format!("#{r:02x}{g:02x}{b:02x}");
        let [w, h] = kept.map_or([0, 0], Block::size);
        Self {
            cut: why == block::Why::PastEdge,
            text: match why {
                block::Why::OutsideArea => "the point is outside the area".into(),
                block::Why::TooLarge if kept.is_none() => {
                    "the block at the point fills too much of the area to be a target".into()
                }
                block::Why::TooLarge => "the block of the point's colour is larger than a target can be here".into(),
                block::Why::TooSmall => "the point is on something too small to be told by its colour".into(),
                block::Why::PastEdge => "the block of the point's colour runs past the area's edge".into(),
                block::Why::OtherColour(colour) => format!(
                    "the colour there ({}) is not the agreed one ({})",
                    hex(colour),
                    hex(kept.map_or([0; 3], |kept| kept.colour))
                ),
                block::Why::OtherSize([bw, bh]) => {
                    format!("the block there is {bw}x{bh} px, not about {w}x{h} px as agreed")
                }
                block::Why::Uneven => "the block is not of one even colour (words or an icon may be on it)".into(),
                // The words themselves stay on this computer.
                block::Why::TextOnBlock(_) => "there is text on the block".into(),
            },
        }
    }
}

/// One picture of the whole window. `at` is on the clock of the `World`.
pub(super) struct Picture {
    pub(super) size: [u32; 2],
    pub(super) rgb: Vec<u8>,
    pub(super) at: Duration,
    /// Only a picture from the driver has text lines.
    pub(super) lines: Option<Lines>,
    /// Counts the frames of the stream. Zero for the driver.
    pub(super) sequence: u64,
}

impl Picture {
    pub(super) fn frame(&self) -> Result<Rgb<'_>, End> {
        Rgb::new(self.size[0] as usize, self.size[1] as usize, &self.rgb)
            .ok_or_else(|| End::new(Why::NoPicture, "its size is unusable"))
    }

    fn grid(&self) -> Result<Grid, End> {
        grid::grid(self.frame()?, self.size.map(|side| side as usize))
            .ok_or_else(|| End::new(Why::NoPicture, "its size is unusable"))
    }

    /// The text of the window. A line that cannot be placed is not no text.
    pub(super) fn words(&self) -> Result<Vec<Word>, End> {
        self.lines
            .as_ref()
            .and_then(|lines| Word::read(self.frame().ok()?, lines))
            .ok_or_else(|| End::new(Why::NoPicture, "its text could not be read"))
    }
}

pub(super) enum Shot {
    New(Picture),
    /// Nothing newer. The screen did not change, or the frame is too old.
    Still,
    /// The stream cannot be used any more.
    Lost,
}

/// The local model: a picture, its size and the part of it that it may see.
/// The answer is a point in the picture and its score. `None` when it was told
/// to stop, or failed.
pub(super) type Look<'a> = &'a mut dyn FnMut(&[u8], [u32; 2], Rect, &dyn Fn() -> bool) -> Option<([i32; 2], f64)>;

pub(super) enum Pointed {
    At([i32; 2]),
    Absent(Miss),
    Silent,
}

/// What the model points at inside the area. It also sees a band around it.
pub(super) fn point(look: Look, picture: &Picture, area: Rect, stop: &dyn Fn() -> bool) -> Pointed {
    let view = model_view(area, picture.size.map(|side| side as i32));
    let Some(([x, y], score)) = look(&picture.rgb, picture.size, view, stop) else {
        return Pointed::Silent;
    };
    if score < MIN_SCORE {
        Pointed::Absent(Miss::low(score))
    } else if x < area[0] || y < area[1] || x >= area[2] || y >= area[3] {
        Pointed::Absent(Miss::outside([x, y]))
    } else {
        Pointed::At([x, y])
    }
}

/// All that the loop asks of the desktop and the person's own hands.
pub(super) trait World {
    /// Never goes back. Where it starts does not matter.
    fn now(&self) -> Duration;
    fn sleep(&mut self, time: Duration);
    /// A pause, a stop, or the person's own mouse and keyboard.
    fn stopped(&self) -> Option<End>;
    /// The person is speaking, and may be saying "stop". Nothing new starts.
    fn held(&self) -> bool;
    /// The driver's own picture of the same window, with its text.
    fn read(&mut self) -> Result<Picture, End>;
    /// The same window, title, place and size, in front, with nothing over it.
    fn window(&mut self) -> Result<(), End>;
    /// Starts the frames of the window. False when there are none.
    fn open(&mut self) -> bool;
    fn frame(&mut self, after: u64, wait: Duration) -> Shot;
    fn close(&mut self);
    /// How long until a click here is no longer joined to the last one.
    fn apart(&self, at: [i32; 2]) -> Duration;
    /// One left click, which must be on its way by `before`.
    fn click(&mut self, at: [i32; 2], before: Duration) -> Result<(), End>;
}

/// What the person said yes to.
pub(super) struct Terms {
    pub(super) area: Rect,
    pub(super) block: Block,
    pub(super) time: Duration,
    pub(super) clicks: u32,
}

/// What the picture in the question showed. It has no pixels.
pub(super) struct Asked {
    size: [u32; 2],
    around: Grid,
    words: Vec<Word>,
}

impl Asked {
    pub(super) fn of(picture: &Picture) -> Result<Self, End> {
        Ok(Self {
            size: picture.size,
            around: picture.grid()?,
            words: picture.words()?,
        })
    }
}

/// How a run that was agreed to ended.
#[derive(Debug)]
pub(super) struct Report {
    pub(super) clicks: u32,
    pub(super) time: Duration,
    pub(super) end: End,
}

impl Report {
    /// It could not even begin.
    pub(super) fn nothing(end: End) -> Self {
        Self {
            clicks: 0,
            time: Duration::ZERO,
            end,
        }
    }

    /// Ours alone: counts, the reason and the assistant's name for its target.
    pub(super) fn answer(&self, target: &str, area: Rect, size: [u32; 2]) -> String {
        format!(
            "Clicked “{target}” {} times in {:.1} s inside the area; stopped: {}{}",
            self.clicks,
            self.time.as_secs_f64(),
            self.end.reason(),
            self.end.hint(Some((area, size.map(|side| side as i32))))
        )
    }
}

struct Run<'a, W> {
    world: &'a mut W,
    look: Look<'a>,
    terms: &'a Terms,
    asked: &'a Asked,
    begun: Duration,
    clicks: u32,
    /// The window around the area as it was just after the yes.
    reference: Option<Grid>,
    previous: Option<Grid>,
    /// Where text was in the last picture of the driver.
    boxes: Vec<Rect>,
    streaming: bool,
    sequence: u64,
    checked: Duration,
    last_click: Option<Duration>,
    clicked: Option<Block>,
    no_reaction: u32,
    stale: u32,
    misses: u32,
    seen: Duration,
    /// The last click left its block as it was, and none was sent since.
    doubt: bool,
}

/// Runs until something ends it. The caller has the yes, has made the overlay
/// step aside, and takes it back afterwards.
pub(super) fn run(world: &mut impl World, look: Look, terms: &Terms, asked: &Asked) -> Report {
    let begun = world.now();
    let mut run = Run {
        world,
        look,
        terms,
        asked,
        begun,
        clicks: 0,
        reference: None,
        previous: None,
        boxes: words::boxes(&asked.words),
        streaming: false,
        sequence: 0,
        checked: begun,
        last_click: None,
        clicked: None,
        no_reaction: 0,
        stale: 0,
        misses: 0,
        seen: begun,
        doubt: false,
    };
    let end = loop {
        if let Err(end) = run.cycle() {
            break end;
        }
    };
    run.world.close();
    Report {
        clicks: run.clicks,
        time: run.elapsed(),
        end,
    }
}

impl<W: World> Run<'_, W> {
    fn stop(&mut self) -> Result<(), End> {
        self.world.stopped().map_or(Ok(()), Err)
    }

    fn elapsed(&self) -> Duration {
        self.world.now().saturating_sub(self.begun)
    }

    fn in_time(&self) -> Result<(), End> {
        if self.elapsed() >= self.terms.time {
            return Err(End::new(Why::LimitSeconds, ""));
        }
        Ok(())
    }

    /// The person's hands come before the reason they caused.
    fn or_stopped(&mut self, end: End) -> End {
        self.world.stopped().unwrap_or(end)
    }

    fn close(&mut self) {
        self.world.close();
        self.streaming = false;
    }

    fn read(&mut self) -> Result<Picture, End> {
        let picture = self.world.read().map_err(|end| self.or_stopped(end))?;
        if picture.size != self.asked.size {
            return Err(End::new(
                Why::WindowChanged,
                "its title or size is not the one asked about",
            ));
        }
        Ok(picture)
    }

    /// Words that were not there when the person was asked.
    fn text(&mut self, picture: &Picture) -> Result<(), End> {
        let now = picture.words()?;
        let area = self.terms.area;
        if labels::new_text(&words::in_area(&self.asked.words, area), &words::in_area(&now, area)).is_some() {
            return Err(End::new(Why::NewText, ""));
        }
        self.boxes = words::boxes(&now);
        Ok(())
    }

    fn around(&self, reference: &Grid, now: &Grid) -> Result<(), String> {
        match grid::outside(reference, now, self.terms.area) {
            None => Ok(()),
            Some(grid::Stop::Outside(moved, total)) => Err(format!(
                "{moved} of {total} parts of the window around the area changed (a dialog or another page)"
            )),
            Some(grid::Stop::Size) => Err("the window's size changed".into()),
            Some(_) => Err("a patch around the area changed (a dialog or a notice)".into()),
        }
    }

    /// The driver's look beside the frames, once a second.
    fn check(&mut self) -> Result<(), End> {
        let begun = self.world.now();
        if !self.streaming || begun.saturating_sub(self.checked) < CHECK_EVERY {
            return Ok(());
        }
        let picture = self.read()?;
        if let Some(reference) = &self.reference {
            self.around(reference, &picture.grid()?)
                .map_err(|why| End::new(Why::OutsideChanged, why))?;
        }
        self.text(&picture)?;
        self.checked = self.world.now();
        if self.checked.saturating_sub(begun) > CHECK_DEADLINE {
            // Too slow to stand beside the frames. Every cycle reads it now.
            self.close();
        }
        Ok(())
    }

    /// The newest frame. After a click it is the newest one in which the
    /// clicked block changed, so a short flash does not pass for a reaction.
    fn frame(&mut self) -> Option<Picture> {
        let begun = self.world.now();
        let mut held = None;
        loop {
            let wait = if held.is_some() { Duration::ZERO } else { STILL_WAIT };
            let picture = match self.world.frame(self.sequence, wait) {
                Shot::New(picture) if picture.size == self.asked.size => picture,
                Shot::Still => return held,
                _ => {
                    self.close();
                    return None;
                }
            };
            self.sequence = picture.sequence;
            let Some(clicked) = self.clicked else {
                return Some(picture);
            };
            let late = self.world.now().saturating_sub(begun) >= REACT_WAIT;
            if picture.frame().is_ok_and(|frame| block::changed(frame, clicked)) {
                held = Some(picture);
            } else if late {
                return Some(picture);
            } else {
                held = None;
            }
            if late {
                return held;
            }
        }
    }

    fn look(&mut self) -> Result<Picture, End> {
        if self.streaming {
            self.world.window().map_err(|end| self.or_stopped(end))?;
            if let Some(picture) = self.frame() {
                return Ok(picture);
            }
        }
        self.read()
    }

    /// The frames are used only if the first one shows the same window.
    fn open(&mut self) {
        if !self.world.open() {
            return;
        }
        let shown = match self.world.frame(0, FIRST_FRAME_WAIT) {
            Shot::New(picture) if picture.size == self.asked.size => self.agrees(&picture).then_some(picture),
            _ => None,
        };
        if let Some(picture) = shown {
            self.sequence = picture.sequence;
            self.checked = self.world.now();
            self.streaming = true;
        } else {
            self.world.close();
        }
    }

    fn agrees(&self, picture: &Picture) -> bool {
        let (Some(reference), Ok(now), Ok(frame)) = (&self.reference, picture.grid(), picture.frame()) else {
            return false;
        };
        self.around(reference, &now).is_ok()
            && block::find(frame, self.terms.area, self.terms.block, &self.boxes).is_some()
    }

    /// The first picture after the yes must still be what was agreed to.
    fn begin(&mut self, picture: &Picture, now: &Grid) -> Result<(), End> {
        let Terms { area, block, .. } = *self.terms;
        let changed = |why| End::new(Why::ChangedWhileAsked, why);
        self.around(&self.asked.around, now).map_err(changed)?;
        let boxes = words::boxes(&picture.words()?);
        if block::find(picture.frame()?, area, block, &boxes).is_none() {
            return Err(changed(format!(
                "{} no longer shows anywhere in the area",
                block.describe()
            )));
        }
        Ok(())
    }

    fn uncovered(&self, now: &Grid) -> Result<(), End> {
        let stop = self
            .previous
            .as_ref()
            .and_then(|previous| grid::over(previous, now, self.terms.area));
        let detail = match stop {
            None => return Ok(()),
            Some(grid::Stop::Cover(moved, total)) => {
                format!("something covering {moved} of the area's {total} parts appeared over it")
            }
            Some(_) => "the window's size changed".into(),
        };
        Err(End::new(Why::Covered, detail))
    }

    /// Whether the last click changed the block it was for.
    fn reaction(&mut self, picture: &Picture) -> Result<(), End> {
        let Some(clicked) = self.clicked.take() else {
            return Ok(());
        };
        self.doubt = !block::changed(picture.frame()?, clicked);
        self.no_reaction = if self.doubt { self.no_reaction + 1 } else { 0 };
        if self.no_reaction >= NO_REACTION {
            return Err(End::new(
                Why::NoReaction,
                format!("{NO_REACTION} clicks in a row left their block as it was"),
            ));
        }
        Ok(())
    }

    /// Where the block is now. The colour alone decides when only one block
    /// fits. Just after a click without effect the model does.
    fn find(&mut self, picture: &Picture) -> Pointed {
        let doubt = std::mem::take(&mut self.doubt);
        let Terms { area, block, .. } = *self.terms;
        let only = |frame| block::only(frame, area, block, &self.boxes);
        if let Some(only) = picture.frame().ok().filter(|_| !doubt).and_then(only) {
            return Pointed::At(only.middle());
        }
        let world = &*self.world;
        let stop = || world.stopped().is_some() || world.now() >= picture.at + MAX_AGE;
        point(self.look, picture, area, &stop)
    }

    fn missed(&mut self, miss: Miss) -> Result<(), End> {
        self.misses += 1;
        if self.misses >= ABSENT_FRAMES || self.world.now().saturating_sub(self.seen) >= ABSENT_TIME {
            return Err(End::missed(miss));
        }
        Ok(())
    }

    fn age(&self, picture: &Picture) -> Duration {
        self.world.now().saturating_sub(picture.at)
    }

    /// Too old to click on. Look again, but not for ever.
    fn late(&mut self, picture: &Picture) -> Result<(), End> {
        self.stale += 1;
        let limit = if self.clicks > 0 {
            STALE_LIMIT
        } else {
            FIRST_STALE_LIMIT
        };
        if self.stale >= limit {
            let age = self.age(picture).as_secs_f64();
            return Err(End::new(
                Why::TooSlow,
                format!("{age:.2} s from asking for the picture"),
            ));
        }
        Ok(())
    }

    fn cycle(&mut self) -> Result<(), End> {
        let Terms {
            area,
            block,
            time,
            clicks,
        } = *self.terms;
        if self.clicks >= clicks {
            return Err(End::new(Why::LimitClicks, ""));
        }
        self.in_time()?;
        self.stop()?;
        if self.world.held() {
            // The time limit goes on, and what comes next is a new look.
            self.world.sleep(HELD);
            self.seen = self.world.now();
            return Ok(());
        }
        self.check()?;
        let picture = self.look()?;
        let now = picture.grid()?;
        if let Some(reference) = &self.reference {
            self.around(reference, &now)
                .map_err(|why| End::new(Why::OutsideChanged, why))?;
            self.uncovered(&now)?;
            if picture.lines.is_some() {
                self.text(&picture)?;
            }
        } else {
            self.begin(&picture, &now)?;
            self.text(&picture)?;
            self.reference = Some(picture.grid()?);
            self.open();
        }
        self.previous = Some(now);
        self.reaction(&picture)?;
        self.stop()?;
        let behind = picture.lines.is_some() && self.streaming;
        if behind && !matches!(self.world.frame(self.sequence, Duration::ZERO), Shot::Still) {
            // The screen has changed since. A click follows the newest frame.
            return Ok(());
        }
        let at = match self.find(&picture) {
            Pointed::At(at) => at,
            Pointed::Absent(miss) => return self.missed(miss),
            Pointed::Silent => {
                self.stop()?;
                if self.age(&picture) < MAX_AGE {
                    return Err(End::new(Why::Model, "it gave no answer"));
                }
                return self.late(&picture);
            }
        };
        let hit = match block::matches(picture.frame()?, at[0], at[1], area, block, &self.boxes) {
            Ok(hit) => hit,
            Err(why) => return self.missed(Miss::block(why, Some(block))),
        };
        self.misses = 0;
        self.seen = self.world.now();
        if !place::clear_of_edge(area, at) {
            return Err(End::new(
                Why::Edge,
                format!("({}, {}) is within {EDGE} px of the area's edge", at[0], at[1]),
            ));
        }
        let joined = self.world.apart(at).min(APART);
        if !joined.is_zero() {
            // Two presses there now would be a double click. The window is
            // looked at again, so that the picture does not get old meanwhile.
            self.world.sleep(joined);
            return Ok(());
        }
        if let Some(last) = self.last_click {
            let gap = (last + MIN_GAP).saturating_sub(self.world.now());
            if !gap.is_zero() {
                self.world.sleep(gap);
            }
        }
        self.stop()?;
        self.world.window().map_err(|end| self.or_stopped(end))?;
        if self.age(&picture) > MAX_AGE {
            return self.late(&picture);
        }
        self.stop()?;
        self.in_time()?;
        if self.world.held() {
            return Ok(());
        }
        self.stale = 0;
        self.last_click = Some(self.world.now());
        if let Err(end) = self.world.click(at, (self.begun + time).min(picture.at + MAX_AGE)) {
            let end = self.or_stopped(end);
            if end.why == Why::TooSlow {
                self.in_time()?;
            }
            return Err(end);
        }
        self.clicks += 1;
        self.clicked = Some(hit);
        Ok(())
    }
}
