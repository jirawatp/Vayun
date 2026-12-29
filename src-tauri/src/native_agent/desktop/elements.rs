// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Control/Click/NativeClickAction.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! The controls of one window, as the driver listed them. This decides what a
//! person, a client and a model get to read of the list, what a number in it
//! means, and how an input reaches that control. It asks nobody.
//!
//! Which control is pressed through Windows and which gets a real click
//! follows NativeClickAction.cs of the computer-use driver, except that a
//! control without a name always gets the click: nobody could say in a
//! question what pressing it does.
use super::{
    brief::{self, Line},
    protocol::Image,
    Result,
};
use crate::{
    mcp_native::{scrub::Scrubber, CONTROLS, COVERED},
    native_agent::commitment::label::{risky_element, risky_visual},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeSet, HashSet},
    fmt::Write,
    sync::LazyLock,
};

const UNKNOWN: &str = "That read has no control with this number. Read the window again. No input was sent.";
const NOT_ONE: &str = "This number is the window or a part of its frame. Choose a control in it. No input was sent.";
const DISABLED: &str = "This control is disabled. No input was sent.";
const HIDDEN: &str = "This control is not in view. Scroll to it and read again. No input was sent.";
const OVERLAP: &str = "Another control shares this place, so a click could reach the wrong one. Read an image and use coordinates. No input was sent.";
const NO_KEYS: &str = "This control does not take the keyboard. No input was sent.";
const SECRET: &str = "Typing into a password field is not possible. The person has to do that. No input was sent.";
const NOT_HERE: &str = "This input cannot be given to one control. No input was sent.";

/// Elements in one list. The driver marks a list that ends here.
pub(super) const ROWS: u64 = 1000;
pub(super) const DEPTH: u64 = 64;
/// Characters of one value.
pub(super) const VALUE: u64 = 1000;
/// Characters of a whole rendered list.
const TEXT: usize = 100_000;
const NAME: usize = 300;
/// Characters of a name in a question.
const TITLE: usize = 120;
/// Windows whose controls are remembered, as many as the driver numbers.
const WINDOWS: usize = 4;
/// Remembered controls of one window. The oldest numbers go first.
const REMEMBERED: usize = 10_000;
const REASONS: [&str; 5] = ["elements", "depth", "text", "time", "unreadable"];

/// The roles the driver knows, with the words the text form uses for them.
const ROLES: [(&str, &str); 39] = [
    ("button", "button"),
    ("calendar", "calendar"),
    ("checkbox", "checkbox"),
    ("combo_box", "combo box"),
    ("text_field", "text field"),
    ("link", "link"),
    ("image", "image"),
    ("list_item", "list item"),
    ("list", "list"),
    ("menu", "menu"),
    ("menu_bar", "menu bar"),
    ("menu_item", "menu item"),
    ("progress_indicator", "progress bar"),
    ("radio_button", "radio button"),
    ("scrollbar", "scroll bar"),
    ("slider", "slider"),
    ("spinner", "spinner"),
    ("status_bar", "status bar"),
    ("tab_group", "tab group"),
    ("tab", "tab"),
    ("static_text", "text"),
    ("toolbar", "toolbar"),
    ("tool_tip", "tool tip"),
    ("tree", "tree"),
    ("tree_item", "tree item"),
    ("group", "group"),
    ("handle", "handle"),
    ("grid", "grid"),
    ("row", "row"),
    ("document", "document"),
    ("menu_button", "menu button"),
    ("window", "window"),
    ("header_item", "column header"),
    ("table", "table"),
    ("title_bar", "title bar"),
    ("separator", "separator"),
    ("semantic_zoom", "zoom view"),
    ("app_bar", "app bar"),
    ("unknown", "control"),
];

/// What the app asks Windows to do with a control. The driver knows more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Act {
    Invoke,
    Toggle,
    Select,
    Expand,
    Focus,
}

impl Act {
    const ALL: [Self; 5] = [Self::Invoke, Self::Toggle, Self::Select, Self::Expand, Self::Focus];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Invoke => "invoke",
            Self::Toggle => "toggle",
            Self::Select => "select",
            Self::Expand => "expand",
            Self::Focus => "focus",
        }
    }

    /// For a question: "Allow ... of this control".
    pub(super) fn noun(self) -> &'static str {
        match self {
            Self::Invoke => "one press",
            Self::Toggle => "one switch",
            Self::Select => "one selection",
            Self::Expand => "one opening",
            Self::Focus => "the keyboard focus",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Checked {
    Off,
    On,
    Mixed,
}

struct Row {
    number: u32,
    depth: usize,
    /// Place of the row above it in the list.
    parent: Option<usize>,
    role: &'static str,
    /// As the app gave it. Only for the warning, never for a text.
    name: String,
    /// The name without secrets and without signs that mean something here.
    shown: String,
    value: Option<String>,
    enabled: bool,
    focused: bool,
    password: bool,
    offscreen: bool,
    checked: Option<Checked>,
    selected: bool,
    expanded: Option<bool>,
    /// Left, top, width and height on the desktop.
    rect: Option<[i32; 4]>,
    acts: Vec<Act>,
    /// It does something, also what this app never asks for.
    active: bool,
}

/// One read of one window. A number means a control only together with it.
pub(super) struct List {
    snapshot: String,
    rows: Vec<Row>,
    focused: Option<u32>,
    /// Controls that are scrolled out of view.
    hidden: u64,
    stops: Vec<&'static str>,
    /// Numbers whose control asked for a warning now or in an earlier list.
    warned: BTreeSet<u32>,
}

/// What the driver compares directly before an input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Mark {
    pub(super) snapshot: String,
    pub(super) element: u32,
    pub(super) rect: [i32; 4],
}

/// How an input reaches its control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Way {
    /// Windows hands it to the app. The pointer does not move.
    Act(Act),
    /// A real click, or the wheel, at this pixel of the window's picture.
    Point([i32; 2]),
    /// The keyboard. It writes into the control only after `Act::Focus` when
    /// `focus` is set.
    Keys { focus: bool },
}

pub(super) struct Aim {
    pub(super) mark: Mark,
    pub(super) way: Way,
    /// The control's middle in the picture.
    pub(super) at: [i32; 2],
    row: usize,
}

/// Nobody sees these, but a model could read them, and they can cut a word in
/// two for a rule that looks for it.
fn unseen(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}'
        | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

/// Whether these words on a control ask for a warning. The role and the name
/// are known apart here. In the text form that the rule was made for, brackets,
/// ", Value:" and a new line mean something else, and a name could hide a word
/// behind them.
fn commits(role: &str, name: &str) -> bool {
    let role = match role {
        "list item" => "row",
        "text field" | "toggle button" | "menu item" | "radio button" | "menu button" => role,
        // The rule would take the second word for the start of the name.
        role if role.contains(' ') => "control",
        role => role,
    };
    let end = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    let words = |name: &str| risky_element(&format!("{role} {name}"));
    let plain = |text: &str| words(&text.replace(['(', ')', '[', ']', ','], " ").replace(end, " "));
    let seen: String = name.chars().filter(|c| !unseen(*c)).collect();
    words(name) || plain(&seen) || (seen.contains(end) && seen.split(end).any(plain))
}

/// The controls of the last few windows whose words asked for a warning. A
/// number stays with its control, so new words on it take no warning away.
#[derive(Default)]
pub(super) struct Warned(Vec<(Value, BTreeSet<u32>)>);

impl Warned {
    pub(super) fn keep(&mut self, binding: &Value, list: &mut List) {
        // A new driver counts from the start again.
        let window = json!([binding["session"], binding["rootWindow"]]);
        let known = self.0.iter().position(|(known, _)| *known == window);
        let mut numbers = known.map_or_else(BTreeSet::new, |at| self.0.remove(at).1);
        numbers.extend(&list.warned);
        while numbers.len() > REMEMBERED {
            numbers.pop_first();
        }
        list.warned.clone_from(&numbers);
        if self.0.len() == WINDOWS {
            self.0.remove(0);
        }
        self.0.push((window, numbers));
    }
}

/// One line without anything that means something in the text form, and
/// without a secret.
pub(super) fn clean(text: &str, cut: bool) -> String {
    static SCRUBBER: LazyLock<Scrubber> = LazyLock::new(Scrubber::new);
    let mut line = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            c if unseen(c) => {}
            // It separates two controls.
            '|' => line.push('\u{a6}'),
            '\u{85}' | '\u{2028}' | '\u{2029}' => line.push(' '),
            c if c.is_control() => line.push(' '),
            c => line.push(c),
        }
    }
    // The start of a key looks like no key at all.
    if cut {
        line.truncate(line.rfind(char::is_whitespace).unwrap_or(0));
    }
    let mut line = SCRUBBER.text(line.trim()).replace("onScreen=false", "onScreen: false");
    if cut {
        line.push('\u{2026}');
    }
    line
}

fn rectangle(value: &Value) -> Option<[i32; 4]> {
    let sides: [i32; 4] = serde_json::from_value(value.clone()).ok()?;
    let [x, y, w, h] = sides;
    (w > 0 && h > 0 && x.checked_add(w).is_some() && y.checked_add(h).is_some()).then_some(sides)
}

fn inside([x, y, w, h]: [i32; 4], [px, py]: [i32; 2]) -> bool {
    (x..x + w).contains(&px) && (y..y + h).contains(&py)
}

impl Row {
    fn read(value: &Value, places: &[u32]) -> Option<Self> {
        let role = value["role"].as_str()?;
        let role = ROLES
            .iter()
            .find(|(known, _)| *known == role)
            .map(|(_, words)| *words)?;
        let name = value["name"].as_str().filter(|name| name.chars().count() <= NAME)?;
        let text = match &value["value"] {
            Value::Null => None,
            text => Some(text.as_str().filter(|text| text.chars().count() as u64 <= VALUE)?),
        };
        let known = |key: &str| match &value[key] {
            Value::Null => Some(None),
            Value::Bool(flag) => Some(Some(*flag)),
            _ => None,
        };
        let password = known("password")?;
        let checked = match &value["checked"] {
            Value::String(mixed) if mixed == "mixed" => Some(Checked::Mixed),
            _ => known("checked")?.map(|on| if on { Checked::On } else { Checked::Off }),
        };
        let parent = match &value["parent"] {
            Value::Null => None,
            above => Some(
                places
                    .iter()
                    .position(|number| Some(u64::from(*number)) == above.as_u64())?,
            ),
        };
        // The driver never reads such a field. If it says otherwise, nothing
        // in its answer can be trusted.
        if password != Some(false) && text.is_some() {
            return None;
        }
        let acts = value["actions"].as_array().filter(|acts| acts.len() <= 16)?;
        let offered = |act: &Act| acts.iter().any(|name| name == act.name());
        let cut = value["truncated"].as_bool()?;
        let (long, full) = (cut && name.chars().count() == NAME, cut && text.is_some());
        Some(Self {
            number: u32::try_from(value["number"].as_u64()?).ok()?,
            depth: usize::try_from(value["depth"].as_u64()?).ok()?,
            parent,
            role,
            name: name.to_owned(),
            shown: clean(name, long),
            value: text.map(|text| clean(text, full)).filter(|text| !text.is_empty()),
            enabled: known("enabled")? != Some(false),
            focused: known("focused")? == Some(true),
            password: password == Some(true),
            offscreen: known("offscreen")? == Some(true),
            checked,
            selected: known("selected")? == Some(true),
            expanded: known("expanded")?,
            rect: rectangle(&value["rect"]),
            acts: Act::ALL.into_iter().filter(offered).collect(),
            active: acts.iter().any(|name| name != "scroll_into_view" && name != "focus"),
        })
    }

    /// A button that stays down when it is pressed.
    fn words(&self) -> &'static str {
        match self.role {
            "button" if self.checked.is_some() => "toggle button",
            role => role,
        }
    }

    /// A part of the window itself. A press there could close it.
    fn frame(&self) -> bool {
        matches!(self.role, "window" | "title bar")
    }

    fn mark(&self) -> &'static str {
        let on = match self.role {
            "radio button" if self.selected => Some(Checked::On),
            "radio button" => Some(self.checked.unwrap_or(Checked::Off)),
            _ => self.checked,
        };
        match on {
            None => "",
            Some(Checked::Off) => "[ ] ",
            Some(Checked::On) => "[x] ",
            Some(Checked::Mixed) => "[-] ",
        }
    }

    /// What a client copies as the label of a step.
    fn label(&self, place: Option<[i32; 2]>) -> String {
        let mut line = format!("{}{}", self.mark(), self.words());
        let mut states = Vec::new();
        if self.selected && self.role != "radio button" {
            states.push("selected");
        }
        match self.expanded {
            Some(true) => states.push("expanded"),
            Some(false) => states.push("collapsed"),
            None => {}
        }
        if !self.enabled {
            states.push("disabled");
        }
        if !states.is_empty() {
            let _ = write!(line, " ({})", states.join(", "));
        }
        match place {
            _ if !self.shown.is_empty() => {
                let _ = write!(line, " {}", self.shown);
            }
            // There is nothing else to tell two of them apart.
            Some([x, y]) if !self.frame() => {
                let _ = write!(line, " (no name, at {x},{y})");
            }
            _ => {}
        }
        if self.password {
            line.push_str(", Protected: true");
        }
        line
    }

    /// Whether its own words ask for a warning.
    fn warns(&self) -> bool {
        // A press on a text that does something is a press on a button.
        let role = if self.active && self.role == "text" { "control" } else { self.words() };
        commits(role, &self.name)
    }

    /// What a click on this control means. See the note at the top.
    fn press(&self) -> Option<Act> {
        let offers = |act| self.acts.contains(&act);
        if self.name.trim().is_empty() {
            return None;
        }
        let act = match self.role {
            "checkbox" => Act::Toggle,
            "radio button" | "tab" | "list item" | "tree item" | "row" => Act::Select,
            "combo box" => Act::Expand,
            "menu item" if offers(Act::Expand) => Act::Expand,
            // These could mean the one or the other.
            "button" | "link" | "menu item" if self.expanded.is_some() => return None,
            "button" | "link" | "menu item" | "menu button" if !offers(Act::Toggle) && !offers(Act::Select) => {
                Act::Invoke
            }
            _ => return None,
        };
        offers(act).then_some(act)
    }
}

impl List {
    /// `None`: this is not an answer this driver gives.
    pub(super) fn read(reply: &Value, target: &Value) -> Option<Self> {
        let snapshot = reply["snapshot"]
            .as_str()
            .filter(|token| token.starts_with("elements:"))?;
        if reply["target"] != *target || snapshot.len() > 64 {
            return None;
        }
        let elements = reply["elements"].as_array().filter(|rows| rows.len() as u64 <= ROWS)?;
        let mut rows: Vec<Row> = Vec::with_capacity(elements.len());
        let mut numbers = Vec::with_capacity(elements.len());
        let mut known = HashSet::new();
        for element in elements {
            let row = Row::read(element, &numbers)?;
            let below = row.parent.map_or(0, |parent| rows[parent].depth + 1);
            // The first one is the window, and everything else is in it.
            if row.parent.is_none() != rows.is_empty() || row.depth != below || !known.insert(row.number) {
                return None;
            }
            numbers.push(row.number);
            rows.push(row);
        }
        let stops = reply["stopReasons"].as_array()?.iter();
        let stops = stops.map(|stop| REASONS.into_iter().find(|reason| stop == reason));
        Some(Self {
            snapshot: snapshot.to_owned(),
            focused: reply["focused"]
                .as_u64()
                .and_then(|number| u32::try_from(number).ok())
                .filter(|number| known.contains(number)),
            hidden: reply["offscreen"].as_u64()?,
            stops: stops.collect::<Option<_>>()?,
            warned: rows.iter().filter(|row| row.warns()).map(|row| row.number).collect(),
            rows,
        })
    }

    /// Row and all rows it is in, from the inside out.
    fn above(&self, at: usize) -> impl Iterator<Item = &Row> {
        std::iter::successors(self.rows.get(at), |row| {
            row.parent.and_then(|parent| self.rows.get(parent))
        })
    }

    /// It says something about what is in the window. Every window has a frame
    /// with three buttons, and an app that draws everything itself has no more.
    pub(super) fn usable(&self) -> bool {
        (0..self.rows.len()).any(|at| {
            let row = &self.rows[at];
            let bare = matches!(
                row.role,
                "group" | "document" | "control" | "scroll bar" | "separator" | "handle"
            );
            !bare
                && !self.above(at).any(|row| row.role == "title bar")
                && at > 0
                && !(row.shown.is_empty() && row.value.is_none())
        })
    }

    /// Nothing that is in view was left out.
    pub(super) fn complete(&self) -> bool {
        self.stops.is_empty() && !self.unread_page()
    }

    /// The text in the picture says more than this list, to somebody who does
    /// not see the picture. `whole`: any gap counts.
    pub(super) fn falls_short(&self, whole: bool) -> bool {
        self.unread_page() || (whole && !self.complete())
    }

    /// Chrome, Edge and apps made with them give an empty page without a name
    /// until they have prepared theirs for the first reader that asks.
    fn unread_page(&self) -> bool {
        self.rows.iter().enumerate().any(|(at, row)| {
            let bare = row.role == "document" && row.shown.is_empty() && row.value.is_none();
            bare && !self.rows.iter().any(|below| below.parent == Some(at))
        })
    }

    pub(super) fn out_of_view(&self) -> u64 {
        self.hidden
    }

    /// The list for a model of the app itself: what does something or says
    /// something, and where it is in the picture.
    pub(super) fn lines(&self, image: &Image) -> Vec<Line> {
        let line = |row: &Row| {
            let place = brief::place(row.rect.filter(|_| !row.offscreen)?, image)?;
            let says = !row.shown.is_empty() || row.value.is_some();
            if row.frame() || !(row.active || says) {
                return None;
            }
            let mut state = String::new();
            for (on, word) in [
                (row.mark() == "[ ] ", "off"),
                (row.mark() == "[x] ", "on"),
                (row.mark() == "[-] ", "partly on"),
                (row.selected && row.role != "radio button", "selected"),
                (row.expanded == Some(true), "expanded"),
                (row.expanded == Some(false), "collapsed"),
                (!row.enabled, "disabled"),
                (row.focused, "focused"),
                (row.password, "password"),
            ] {
                if on {
                    let _ = write!(state, ", {word}");
                }
            }
            if let Some(value) = &row.value {
                state.push_str(&brief::value(value));
            }
            Some(Line {
                number: row.number.into(),
                what: brief::what(row.words(), &row.shown, place),
                state,
                active: row.active || row.focused,
            })
        };
        self.rows.iter().filter_map(line).collect()
    }

    /// The text form of docs/mcp.md. What did not fit is marked as left out.
    pub(super) fn render(&self, app: &str, window: u64, image: &Image, covered: bool) -> String {
        let mut body = String::new();
        let mut whole = self.complete();
        for (at, row) in self.rows.iter().enumerate() {
            let line = self.line(at, image);
            let value = row.value.as_ref().map(|value| Value::from(value.as_str()).to_string());
            let size = line.len() + value.as_ref().map_or(0, String::len);
            if body.len() + size > TEXT {
                whole = false;
                break;
            }
            let tabs = "\t".repeat(row.depth);
            let _ = write!(body, "\n{tabs}{line}");
            // On a line of its own, so that the label stays the same while
            // somebody types. In quotes, so that it never reads as a control.
            if let Some(value) = value {
                let _ = write!(body, "\n{tabs}\tValue: {value}");
            }
        }
        let mut text = format!("Window {window}, App: {}\n{CONTROLS}", json!(app));
        if covered {
            text.push_str(COVERED);
        }
        if self.hidden > 0 {
            let _ = write!(text, " {} more are scrolled out of view.", self.hidden);
        }
        text.push_str(" A menu or list that opens as a window of its own can be missing.");
        if let Some(number) = self.focused {
            let _ = write!(text, "\nKeyboard focus: control {number}.");
        }
        text.push_str(if whole {
            "\nTree: full"
        } else {
            "\nTree: partial, some controls were left out"
        });
        text + &body
    }

    fn line(&self, at: usize, image: &Image) -> String {
        let row = &self.rows[at];
        let place = self.middle(row, image).ok();
        format!("{} {}", row.number, row.label(place))
    }

    /// The pixel in the picture that a click at the middle of the row goes to.
    fn middle(&self, row: &Row, image: &Image) -> Result<[i32; 2]> {
        let [x, y, w, h] = row.rect.filter(|_| !row.offscreen).ok_or(HIDDEN)?;
        let [left, top, width, height] = image.rect;
        let pixel = |at: i32, origin: i32, size: u32, extent: i32| {
            let offset = i64::from(at) - i64::from(origin);
            (0..i64::from(extent))
                .contains(&offset)
                .then(|| (offset * i64::from(size) / i64::from(extent)) as i32)
                .ok_or(HIDDEN)
        };
        let at = [
            pixel(x + w / 2, left, image.width, width)?,
            pixel(y + h / 2, top, image.height, height)?,
        ];
        // In a picture made smaller, a pixel can be beside a tiny control.
        let physical = image.physical(at, true).map_err(|_| HIDDEN)?;
        inside([x, y, w, h], physical).then_some(at).ok_or(HIDDEN)
    }

    fn find(&self, data: &Value) -> Result<usize> {
        let number = data["element"].as_u64().ok_or(UNKNOWN)?;
        let at = self
            .rows
            .iter()
            .position(|row| u64::from(row.number) == number)
            .ok_or(UNKNOWN)?;
        match self.rows[at].frame() {
            false => Ok(at),
            true => Err(NOT_ONE),
        }
    }

    /// Whether a real click at the middle of this row could reach another one.
    fn shared(&self, at: usize, middle: [i32; 2]) -> bool {
        let row = &self.rows[at];
        let own: HashSet<u32> = self.above(at).map(|row| row.number).collect();
        self.rows.iter().any(|other| {
            let twin = other.role == row.role && other.name == row.name && other.rect == row.rect;
            let over = other.active && other.rect.is_some_and(|rect| inside(rect, middle));
            other.number != row.number && (twin || (over && !own.contains(&other.number)))
        })
    }

    /// What `data` would do to its control. An error sends nothing.
    pub(super) fn aim(&self, data: &Value, image: &Image) -> Result<Aim> {
        let at = self.find(data)?;
        let row = &self.rows[at];
        let kind = data["kind"].as_str().unwrap_or_default();
        if !row.enabled {
            return Err(DISABLED);
        }
        let place = row.rect.ok_or(HIDDEN)?;
        let middle = self.middle(row, image)?;
        let way = match kind {
            "click" if row.press().is_some() => row.press().map(Way::Act).ok_or(NOT_HERE)?,
            "click" | "double_click" | "right_click" | "scroll" => {
                let physical = image.physical(middle, true).map_err(|_| HIDDEN)?;
                if self.shared(at, physical) {
                    return Err(OVERLAP);
                }
                Way::Point(middle)
            }
            "type" if row.password => return Err(SECRET),
            "type" | "key" if row.focused => Way::Keys { focus: false },
            "type" | "key" if row.acts.contains(&Act::Focus) => Way::Keys { focus: true },
            "type" | "key" => return Err(NO_KEYS),
            _ => return Err(NOT_HERE),
        };
        Ok(Aim {
            mark: Mark {
                snapshot: self.snapshot.clone(),
                element: row.number,
                rect: place,
            },
            way,
            at: middle,
            row: at,
        })
    }

    /// The control and what happens to it, for a question.
    /// `covered`: the window is behind others and its focus stays as it is.
    pub(super) fn describe(&self, aim: &Aim, covered: bool) -> String {
        let row = &self.rows[aim.row];
        let [x, y] = aim.at;
        let mut name: String = row.shown.chars().take(TITLE).collect();
        if name.len() < row.shown.len() {
            name.push('\u{2026}');
        }
        let name = match name.as_str() {
            "" => "without a name".to_owned(),
            name => Value::from(name).to_string(),
        };
        let state = match row.mark() {
            "[ ] " => ", now off",
            "[x] " => ", now on",
            "[-] " => ", now partly on",
            _ => "",
        };
        let how = match aim.way {
            Way::Act(_) => ". Windows hands this to the app and the pointer does not move",
            Way::Point(_) => "",
            Way::Keys { .. } if covered => "",
            Way::Keys { focus: true } => ". It gets the keyboard focus first",
            Way::Keys { focus: false } => ". It has the keyboard focus",
        };
        format!(
            "{} {name}{state}, control {}, at ({x}, {y}){how}",
            row.words(),
            row.number
        )
    }

    /// Whether the control's own words ask for a warning. Unnamed controls are
    /// judged by what is in them, and a text by the button it is on. Never by
    /// the cleaned name, which could lack the very word.
    pub(super) fn sensitive(&self, aim: &Aim) -> bool {
        self.risky(aim.row)
    }

    fn risky(&self, at: usize) -> bool {
        let row = &self.rows[at];
        let words = |row: &Row| self.warned.contains(&row.number);
        let press = |row: &Row| words(row) || commits("control", &row.name) || risky_visual(&row.name);
        if words(row) || (!row.active && press(row)) {
            return true;
        }
        if row.name.trim().is_empty() {
            let within = |place: &usize| {
                std::iter::successors(self.rows[*place].parent, |up| self.rows[*up].parent).any(|up| up == at)
            };
            if (at + 1..self.rows.len())
                .filter(within)
                .any(|place| press(&self.rows[place]))
            {
                return true;
            }
        }
        // The nearest control around it is what gets the click.
        !row.active && self.above(at).skip(1).find(|row| row.active).is_some_and(words)
    }

    /// For a click by coordinates: whether a control is known at this pixel of
    /// the picture, and whether one of them asks for a warning.
    pub(super) fn at_pixel(&self, image: &Image, pixel: [i32; 2]) -> (bool, bool) {
        let Ok(point) = image.physical(pixel, true) else {
            return (false, false);
        };
        let mut known = false;
        let mut risky = false;
        for (at, row) in self.rows.iter().enumerate() {
            let around = match row.role {
                "window" | "document" | "list" | "table" | "tree" | "grid" => true,
                // Pages make buttons out of these.
                "group" => ![Act::Invoke, Act::Toggle, Act::Select]
                    .iter()
                    .any(|act| row.acts.contains(act)),
                _ => false,
            };
            if !around && !row.offscreen && row.rect.is_some_and(|rect| inside(rect, point)) {
                known = true;
                risky |= self.risky(at);
            }
        }
        (known, risky)
    }
}

/// A number may name any control the driver counts. Whether the last read had
/// it is decided there.
pub(super) fn shape(data: &Value) -> bool {
    data["app"].is_string()
        && data["element"]
            .as_u64()
            .is_some_and(|number| i32::try_from(number).is_ok())
        && ["x", "y"].iter().all(|key| data.get(*key).is_none())
}

#[cfg(test)]
pub(super) mod tests;
