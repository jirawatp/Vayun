//! What a window is made of, as far as this area looks at it. UI Automation
//! stands behind `Tree`; the tests have a tree made of values.
use crate::desktop_driver::directory::system::Hwnd;

/// Why a call into another program gave nothing that can be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fault {
    /// The element is gone for good.
    Gone,
    /// No answer in time. It may still come to act on the call.
    Slow,
    /// The program said that it cannot do this. Nothing happened.
    Refused,
    Failed,
}

pub(super) type Answer<T> = std::result::Result<T, Fault>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Invoke,
    Toggle,
    Select,
    Expand,
    Collapse,
    ScrollIntoView,
    Focus,
    SetValue,
}

impl Action {
    pub(super) const ALL: [(Self, &'static str); 8] = [
        (Self::Invoke, "invoke"),
        (Self::Toggle, "toggle"),
        (Self::Select, "select"),
        (Self::Expand, "expand"),
        (Self::Collapse, "collapse"),
        (Self::ScrollIntoView, "scroll_into_view"),
        (Self::Focus, "focus"),
        (Self::SetValue, "set_value"),
    ];

    pub(super) fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|(_, known)| *known == name)
            .map(|(action, _)| *action)
    }

    pub(super) fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(action, _)| *action == self)
            .map_or("", |(_, name)| name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Checked {
    Off,
    On,
    Mixed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Expansion {
    Collapsed,
    Expanded,
    /// Some of its children are shown.
    Partly,
    /// It has nothing to expand.
    Leaf,
}

/// What the program offers for an element.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Offers {
    pub(super) invoke: bool,
    pub(super) toggle: bool,
    pub(super) select: bool,
    pub(super) expand: bool,
    pub(super) scroll: bool,
    pub(super) value: bool,
    /// Text in a range that can be read piece by piece.
    pub(super) text: bool,
}

/// One element at one moment, without the text in it. `None` means that the
/// program did not say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Facts {
    /// Tells this element from every other one that exists now. Empty: the
    /// program gave none, so nothing can be proved about it.
    pub(super) id: Vec<i32>,
    pub(super) pid: u32,
    /// Its own window, if it has one.
    pub(super) window: Option<Hwnd>,
    pub(super) role: &'static str,
    pub(super) name: String,
    /// The name its programmer gave it.
    pub(super) key: String,
    pub(super) framework: String,
    pub(super) enabled: Option<bool>,
    pub(super) focused: Option<bool>,
    pub(super) focusable: Option<bool>,
    /// Only `Some(false)` allows to read or to set its text.
    pub(super) password: Option<bool>,
    pub(super) offscreen: Option<bool>,
    /// Left, top, width and height in physical pixels of the desktop.
    pub(super) rect: Option<[i32; 4]>,
    pub(super) checked: Option<Checked>,
    pub(super) selected: Option<bool>,
    pub(super) expansion: Option<Expansion>,
    pub(super) read_only: Option<bool>,
    pub(super) offers: Offers,
}

impl Facts {
    /// What can be done with it now.
    pub(super) fn actions(&self) -> Vec<Action> {
        // Windows' stand-in for a classic menu presses real keys and brings
        // the window to the front.
        let classic = matches!(self.role, "menu" | "menu_bar" | "menu_item")
            && !matches!(
                self.framework.as_str(),
                "WPF" | "XAML" | "WinForm" | "Chrome" | "Gecko" | "Qt"
            );
        if self.id.is_empty() || classic {
            return Vec::new();
        }
        let enabled = self.enabled == Some(true);
        let offers = self.offers;
        let more = !matches!(self.expansion, Some(Expansion::Expanded | Expansion::Leaf) | None);
        let less = matches!(self.expansion, Some(Expansion::Expanded | Expansion::Partly));
        let writable = offers.value && self.password == Some(false) && self.read_only == Some(false);
        [
            (Action::Invoke, enabled && offers.invoke),
            (Action::Toggle, enabled && offers.toggle),
            (Action::Select, enabled && offers.select),
            (Action::Expand, enabled && offers.expand && more),
            (Action::Collapse, enabled && offers.expand && less),
            (Action::ScrollIntoView, offers.scroll),
            (Action::Focus, enabled && self.focusable == Some(true)),
            (Action::SetValue, enabled && writable),
        ]
        .into_iter()
        .filter_map(|(action, offered)| offered.then_some(action))
        .collect()
    }
}

/// Text cut to a limit.
#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Text {
    pub(super) content: String,
    pub(super) cut: bool,
}

/// At most `limit` characters, without the zeros some programs append.
pub(super) fn cut(text: &str, limit: usize) -> Text {
    let mut characters = text.chars().filter(|character| *character != '\0');
    let content = characters.by_ref().take(limit).collect();
    Text {
        content,
        cut: characters.next().is_some(),
    }
}

/// One line, for a name.
#[cfg(windows)]
pub(super) fn line(text: &str) -> String {
    let words = text.split(|character: char| character.is_whitespace() || character.is_control());
    words.filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ")
}

/// Every call may reach another program and wait for it. The nodes stay on
/// the thread that made them.
pub(super) trait Tree {
    type Node: Clone;

    fn root(&mut self, window: Hwnd) -> Answer<Self::Node>;
    fn first_child(&mut self, node: &Self::Node) -> Answer<Option<Self::Node>>;
    fn next_sibling(&mut self, node: &Self::Node) -> Answer<Option<Self::Node>>;
    fn parent(&mut self, node: &Self::Node) -> Answer<Option<Self::Node>>;
    /// The same element with its facts of now.
    fn refresh(&mut self, node: &Self::Node) -> Answer<Self::Node>;
    /// As of the call that returned the node. Reaches nobody.
    fn facts(&self, node: &Self::Node) -> Facts;
    fn same(&mut self, one: &Self::Node, other: &Self::Node) -> Answer<bool>;
    /// The text in a field, at most `limit` characters. `None` if it turns
    /// out to be protected or to have none.
    fn text(&mut self, node: &Self::Node, limit: usize) -> Answer<Option<Text>>;
    fn act(&mut self, node: &Self::Node, action: Action, value: Option<&str>) -> Answer<()>;
}

/// What has to be true around a window, besides its tree.
pub(super) trait Host: Send + Sync {
    /// It does not want to be seen in pictures. Only a yes refuses, see
    /// `capture::Surface`.
    fn protected(&self, window: Hwnd) -> Option<bool>;
    /// Visible, not minimised, and no dialog blocks it.
    fn usable(&self, window: Hwnd) -> bool;
    /// The process has no more rights than this one.
    fn permitted(&self, pid: u32) -> Option<bool>;
    fn foreground(&self) -> Option<Hwnd>;
    fn rect(&self, window: Hwnd) -> Option<[i32; 4]>;
}

/// UI Automation's control types, in the words that the pictures' reader uses.
#[cfg(windows)]
pub(super) fn role(control: i32) -> &'static str {
    match control {
        50_000 => "button",
        50_001 => "calendar",
        50_002 => "checkbox",
        50_003 => "combo_box",
        50_004 => "text_field",
        50_005 => "link",
        50_006 => "image",
        50_007 => "list_item",
        50_008 => "list",
        50_009 => "menu",
        50_010 => "menu_bar",
        50_011 => "menu_item",
        50_012 => "progress_indicator",
        50_013 => "radio_button",
        50_014 => "scrollbar",
        50_015 => "slider",
        50_016 => "spinner",
        50_017 => "status_bar",
        50_018 => "tab_group",
        50_019 => "tab",
        50_020 => "static_text",
        50_021 => "toolbar",
        50_022 => "tool_tip",
        50_023 => "tree",
        50_024 => "tree_item",
        50_026 | 50_033 | 50_034 => "group",
        50_027 => "handle",
        50_028 => "grid",
        50_029 => "row",
        50_030 => "document",
        50_031 => "menu_button",
        50_032 => "window",
        50_035 => "header_item",
        50_036 => "table",
        50_037 => "title_bar",
        50_038 => "separator",
        50_039 => "semantic_zoom",
        50_040 => "app_bar",
        _ => "unknown",
    }
}
