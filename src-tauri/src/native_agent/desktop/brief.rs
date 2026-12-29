//! One approved window as text, for a model that gets no picture of it: the
//! controls that the app reports, or else the text recognized in its picture.
//! Only the desktop makes one, and a single request uses it up.
#[cfg(any(windows, test))]
use super::{
    elements::{self, List},
    protocol::Image,
    visual::Index,
};
use super::{Result, Value};
#[cfg(any(windows, test))]
use crate::accessibility::Door;

/// A covered window has nothing else for such a model, so the task ends.
pub(in crate::native_agent) const UNREADABLE: &str = "This background window reports no controls, and no text was recognized in it. Choose a model that can see images, or do this task in front. No input was sent.";

/// Characters of one text. A small model on this PC has no room for more.
#[cfg(any(windows, test))]
const TEXT: usize = 12_000;
/// The same beside the picture of the window, which takes room too.
#[cfg(any(test, all(windows, feature = "native-runtime")))]
const BESIDE: usize = 6_000;
#[cfg(any(windows, test))]
const HEAD: usize = 1_000;
#[cfg(any(windows, test))]
const NAME: usize = 120;
#[cfg(any(windows, test))]
const VALUE: usize = 200;
#[cfg(any(windows, test))]
const PARTIAL: &str = "Partial: some of it was left out.";

// No Clone, Debug or serialization, as for a picture of a window.
pub(in crate::native_agent) struct WindowList {
    app: String,
    text: String,
    rows: Vec<(u64, String)>,
    /// Pixels of the picture that the places count in. Only the build without Python sends both.
    #[cfg_attr(not(all(windows, feature = "native-runtime")), allow(dead_code))]
    size: [u32; 2],
}

impl WindowList {
    /// For the one app that the read was approved for.
    pub(in crate::native_agent) fn of(self, app: &str) -> Result<Self> {
        (self.app == app)
            .then_some(self)
            .ok_or("The approved list belongs to another app.")
    }

    pub(in crate::native_agent) fn text(&self) -> &str {
        &self.text
    }

    /// Role, name and place of the thing with this number. It means the same
    /// in a later turn, when the number does not.
    pub(in crate::native_agent) fn row(&self, number: &Value) -> Option<&str> {
        let number = number.as_u64()?;
        let row = self.rows.iter().find(|(known, _)| *known == number);
        row.map(|(_, what)| what.as_str())
    }

    #[cfg(any(test, all(windows, feature = "native-runtime")))]
    pub(in crate::native_agent) fn size(&self) -> [u32; 2] {
        self.size
    }

    /// The same list with every place as `there` counts it, for a model that got the picture in another size or
    /// points on a grid. To be called before `scrubbed`, while text and rows still say the same.
    #[cfg(any(test, all(windows, feature = "native-runtime")))]
    pub(in crate::native_agent) fn placed(
        mut self,
        unit: &str,
        there: impl Fn([i32; 2]) -> Option<[i32; 2]>,
    ) -> Option<Self> {
        let [width, height] = self.size;
        let mut lines = self.text.lines();
        let head = lines.next()?;
        let named = format!("Window of {}, ", cut(&self.app, NAME));
        let counted = head
            .strip_prefix(&named)
            .and_then(|rest| rest.strip_prefix(&format!("{width}x{height} pixels.")));
        let mut text = counted.map_or_else(|| head.to_owned(), |rest| format!("{named}{unit}.{rest}"));
        for (number, what) in &mut self.rows {
            let state = lines.next()?.strip_prefix(&format!("{number} {what}"))?;
            let (name, place) = what.strip_suffix(']')?.rsplit_once('[')?;
            let mut sides = place.split(',').map(|side| side.parse::<i32>().ok());
            let [x, y, w, h] = [sides.next()??, sides.next()??, sides.next()??, sides.next()??];
            let ([left, top], [right, bottom]) = (there([x, y])?, there([x + w - 1, y + h - 1])?);
            let sides = [left, top, (right - left).max(1), (bottom - top).max(1)].map(|side| side.to_string());
            let moved = format!("{name}[{}]", sides.join(","));
            text.push_str(&format!("\n{number} {moved}{state}"));
            *what = moved;
        }
        self.text = text;
        Some(self)
    }

    /// Nothing in it can be named.
    pub(in crate::native_agent) fn empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Every secret in it is blanked by the session's own rules too, which
    /// know the person's keys.
    pub(in crate::native_agent) fn scrubbed(mut self, clean: impl Fn(&str) -> String) -> Self {
        self.text = clean(&self.text);
        for (_, row) in &mut self.rows {
            *row = clean(row);
        }
        self
    }

    /// The rows of a test, each with its number in front.
    #[cfg(test)]
    pub(in crate::native_agent) fn fixture(app: &str, rows: &str) -> Self {
        let split = |row: &str| {
            let (number, what) = row.split_once(' ')?;
            let end = what.rfind(']').map_or(what.len(), |at| at + 1);
            Some((number.parse().ok()?, what[..end].to_owned()))
        };
        Self {
            app: app.into(),
            text: rows.into(),
            rows: rows.lines().filter_map(split).collect(),
            size: [800, 600],
        }
    }

    #[cfg(all(test, windows, feature = "native-runtime"))]
    pub(in crate::native_agent) fn sized(mut self, size: [u32; 2]) -> Self {
        self.size = size;
        self
    }
}

/// One thing in the window.
#[cfg(any(windows, test))]
pub(super) struct Line {
    pub(super) number: u64,
    /// Role, name and place.
    pub(super) what: String,
    /// What can change while it stays the same thing.
    pub(super) state: String,
    /// It does something. A plain text is left out before it.
    pub(super) active: bool,
}

#[cfg(any(windows, test))]
fn cut(text: &str, most: usize) -> String {
    let mut short: String = text.chars().take(most).collect();
    if short.len() < text.len() {
        short.push('\u{2026}');
    }
    Value::from(short).to_string()
}

#[cfg(any(windows, test))]
pub(super) fn what(role: &str, name: &str, [x, y, w, h]: [i32; 4]) -> String {
    let name = match name {
        "" => "without a name".to_owned(),
        name => cut(name, NAME),
    };
    format!("{role} {name} [{x},{y},{w},{h}]")
}

#[cfg(any(windows, test))]
pub(super) fn value(text: &str) -> String {
    format!(", value {}", cut(text, VALUE))
}

/// All lines that fit, in their own order. What does something goes first.
#[cfg(any(windows, test))]
fn fitting(lines: &[Line], most: usize) -> Vec<bool> {
    let mut room = most - HEAD;
    let mut kept = vec![false; lines.len()];
    for active in [true, false] {
        for (at, line) in lines.iter().enumerate().filter(|(_, line)| line.active == active) {
            let size = line.what.chars().count() + line.state.chars().count() + 12;
            let Some(left) = room.checked_sub(size) else { break };
            (room, kept[at]) = (left, true);
        }
    }
    kept
}

#[cfg(any(windows, test))]
fn compose(
    app: &str,
    image: &Image,
    source: &str,
    notes: &str,
    whole: bool,
    lines: Vec<Line>,
    most: usize,
) -> WindowList {
    let kept = fitting(&lines, most);
    let mut text = format!(
        "Window of {}, {}x{} pixels. {source}",
        cut(app, NAME),
        image.width,
        image.height
    );
    text.push_str(notes);
    if !whole || kept.contains(&false) {
        text.push(' ');
        text.push_str(PARTIAL);
    }
    let mut rows = Vec::with_capacity(lines.len());
    for (line, _) in lines.into_iter().zip(kept).filter(|(_, kept)| *kept) {
        text.push_str(&format!("\n{} {}{}", line.number, line.what, line.state));
        rows.push((line.number, line.what));
    }
    WindowList {
        app: app.to_owned(),
        text,
        rows,
        size: [image.width, image.height],
    }
}

/// The rectangle in the pixels of the window's picture, without what is
/// outside of it.
#[cfg(any(windows, test))]
pub(super) fn place([x, y, w, h]: [i32; 4], image: &Image) -> Option<[i32; 4]> {
    let [left, top, width, height] = image.rect.map(i64::from);
    let side = |from: i32, size: i32, origin: i64, extent: i64, pixels: u32| {
        let at = |edge: i64| (edge - origin).clamp(0, extent) * i64::from(pixels) / extent.max(1);
        let start = at(i64::from(from));
        let end = at(i64::from(from) + i64::from(size));
        (end > start).then_some((start as i32, (end - start) as i32))
    };
    let (x, w) = side(x, w, left, width, image.width)?;
    let (y, h) = side(y, h, top, height, image.height)?;
    Some([x, y, w, h])
}

#[cfg(any(windows, test))]
impl List {
    pub(super) fn brief(&self, app: &str, image: &Image) -> WindowList {
        self.within(app, image, TEXT)
    }

    /// For a model that gets the picture as well.
    #[cfg(any(test, feature = "native-runtime"))]
    pub(super) fn beside(&self, app: &str, image: &Image) -> WindowList {
        self.within(app, image, BESIDE)
    }

    fn within(&self, app: &str, image: &Image, most: usize) -> WindowList {
        let mut notes = String::from(" A menu or list that opens as a window of its own can be missing.");
        if self.out_of_view() > 0 {
            notes.push_str(&format!(" {} more are scrolled out of view.", self.out_of_view()));
        }
        let source = "The app reports these controls.";
        compose(app, image, source, &notes, self.complete(), self.lines(image), most)
    }
}

/// Why there are no controls. With **Visible pixels only** nobody asked for
/// them, so the model is not told that the app has none.
#[cfg(any(windows, test))]
fn without(door: Door, text: &str) -> String {
    let reason = if door.closed() {
        "Vayun works from pictures only and did not ask the app for its controls."
    } else {
        "The app reports no usable controls."
    };
    format!("{reason} {text}")
}

#[cfg(any(windows, test))]
impl Index {
    pub(super) fn brief(&self, app: &str, image: &Image, door: Door) -> WindowList {
        let line = |(at, (text, rect)): (usize, &(String, [u32; 4]))| Line {
            number: at as u64 + 1,
            what: what("line", &elements::clean(text, false), rect.map(|side| side as i32)),
            state: String::new(),
            active: false,
        };
        let source = without(door, "This text was recognized in its picture.");
        compose(
            app,
            image,
            &source,
            "",
            true,
            self.0.iter().enumerate().map(line).collect(),
            TEXT,
        )
    }
}

/// A window in front that has neither. Its title and the keyboard are all
/// there is to work with.
#[cfg(any(windows, test))]
pub(super) fn nothing(app: &str, image: &Image, door: Door) -> WindowList {
    let source = without(door, "No text was recognized in its picture either.");
    compose(app, image, &source, "", true, Vec::new(), TEXT)
}

#[cfg(test)]
mod tests;
