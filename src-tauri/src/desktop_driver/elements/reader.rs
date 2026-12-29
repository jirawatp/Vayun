//! Lists the elements of one window, remembers them, and proves later that an
//! element is still the one that was listed. It has no clock, thread or
//! Windows call of its own.
use super::{
    tree::{cut, line, Action, Checked, Expansion, Facts, Fault, Host, Text, Tree},
    worker::Gate,
};
use crate::desktop_driver::{
    directory::identity::Window,
    request::Request,
    wire::{self, Code, Dispatch, Failure, Result},
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

/// The reply has to leave in time, with whatever was found.
const RESERVE: Duration = Duration::from_millis(400);
const READ: Duration = Duration::from_secs(4);
/// Elements looked at for one reply, listed or not.
const VISITS: usize = 6000;
const NAME: usize = 300;
/// Characters of all values together.
const TEXT: usize = 200_000;
/// Steps from an element up to its window.
const ANCESTORS: usize = 256;
/// Elements next to one, looked at for a second one like it.
const BESIDE: usize = 500;
/// Windows whose last list is kept.
const WINDOWS: usize = 4;
const NUMBERS: usize = 20_000;

/// What one read may cost.
#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    pub(super) elements: usize,
    pub(super) depth: u32,
    /// Characters of one value.
    pub(super) text: usize,
    /// Also list what is scrolled out of view.
    pub(super) offscreen: bool,
}

/// One approved action. No `Debug`: the value is typed text.
pub(super) struct Wanted {
    pub(super) snapshot: String,
    pub(super) element: u32,
    /// `None` only asks for the proof, for an input that takes another way.
    pub(super) action: Option<Action>,
    /// Only with `Action::SetValue`.
    pub(super) value: Option<String>,
    /// Where the person saw it. If given, it must not have moved since.
    pub(super) rect: Option<[i32; 4]>,
    /// Only without an action: the keyboard must still write into it.
    pub(super) focused: bool,
}

/// What an action did, as far as anybody can tell.
pub(super) struct Acted {
    pub(super) dispatch: Dispatch,
    pub(super) error: Option<Failure>,
    /// The element afterwards, if it still exists.
    pub(super) element: Value,
    /// The element shows what was asked for.
    pub(super) confirmed: bool,
    /// Another window came to the front meanwhile. `null`: unknown.
    pub(super) front_changed: Option<bool>,
}

/// What the thread that may hang can be asked for.
pub(super) trait Inside {
    fn read(&mut self, window: &Window, limits: &Limits, request: &Request) -> Result<Value>;
    /// Whether `act` would be possible now. Changes nothing.
    fn check(&mut self, window: &Window, wanted: &Wanted, request: &Request) -> Result<()>;
    fn act(&mut self, window: &Window, wanted: &Wanted, request: &Request, gate: &Gate) -> Result<Acted>;
}

struct Entry<N> {
    number: u32,
    node: N,
    facts: Facts,
    text: Option<Text>,
}

struct Known<N> {
    window: Window,
    /// The same element keeps its number in every later list.
    numbers: HashMap<Vec<i32>, u32>,
    next: u32,
    /// Token and elements of the last list. Only this one can be used.
    snapshot: Option<(String, Vec<Entry<N>>)>,
}

impl<N> Known<N> {
    fn number(&mut self, id: &[i32]) -> u32 {
        let next = &mut self.next;
        let mut fresh = || {
            let number = *next;
            *next += 1;
            number
        };
        if id.is_empty() {
            return fresh();
        }
        if let Some(number) = self.numbers.get(id) {
            return *number;
        }
        // A forgotten element gets a new number. None is used twice.
        if self.numbers.len() == NUMBERS {
            self.numbers.clear();
        }
        let number = fresh();
        self.numbers.insert(id.to_vec(), number);
        number
    }
}

pub(super) struct Reader<T: Tree> {
    // Dropped first: the nodes belong to the tree.
    known: Vec<Known<T::Node>>,
    tree: T,
    host: Arc<dyn Host>,
}

struct Found<N> {
    node: N,
    facts: Facts,
    /// Place of the next listed element above it.
    parent: Option<usize>,
    /// Nothing below it was listed, and nothing was left out.
    leaf: bool,
    text: Option<Text>,
}

struct Next<N> {
    node: N,
    /// Steps from the window, also over elements that are not listed.
    depth: u32,
    parent: Option<usize>,
}

/// Why a list is not the whole window. The client can tell the model.
#[derive(Default)]
struct Stops(Vec<&'static str>);

impl Stops {
    fn add(&mut self, reason: &'static str) {
        if !self.0.contains(&reason) {
            self.0.push(reason);
        }
    }
}

const CHANGED: Failure = Failure::stale("the element is not the one that was listed; read the window again");
const SILENT: Failure = Failure::new(
    Code::ObservationUnavailable,
    "the window did not answer; read it again later",
);

/// For a question. Nothing was changed by it.
fn unread(fault: Fault) -> Failure {
    match fault {
        Fault::Gone => CHANGED,
        Fault::Slow | Fault::Refused | Fault::Failed => SILENT,
    }
}

const fn unavailable(detail: &'static str) -> Failure {
    Failure::new(Code::InputUnavailable, detail)
}

impl<T: Tree> Reader<T> {
    pub(super) fn new(tree: T, host: Arc<dyn Host>) -> Self {
        Self {
            known: Vec::new(),
            tree,
            host,
        }
    }

    /// The record of this window. The one that was not used for longest goes.
    fn known(&mut self, window: &Window) -> usize {
        self.known.retain(|known| known.window.validate().is_ok());
        let found = self.known.iter().position(|known| known.window.hwnd() == window.hwnd());
        let known = match found {
            Some(at) => self.known.remove(at),
            None => Known {
                window: window.clone(),
                numbers: HashMap::new(),
                next: 0,
                snapshot: None,
            },
        };
        if self.known.len() == WINDOWS {
            self.known.remove(0);
        }
        self.known.push(known);
        self.known.len() - 1
    }

    fn root(&mut self, window: &Window) -> Result<T::Node> {
        window.validate()?;
        let root = self.tree.root(window.hwnd()).map_err(unread)?;
        let facts = self.tree.facts(&root);
        match facts.window == Some(window.hwnd()) && facts.pid == window.pid() {
            true => Ok(root),
            false => Err(SILENT),
        }
    }

    /// Everything between the window and its last element, top down and in
    /// the program's own order, which is the order of reading and of Tab.
    fn walk(&mut self, root: T::Node, limits: &Limits, time: &Request, request: &Request) -> Result<Walked<T::Node>> {
        let mut walked = Walked {
            found: Vec::<Found<T::Node>>::new(),
            stops: Stops::default(),
            hidden: 0,
        };
        let mut seen = HashSet::new();
        let mut next = vec![Next {
            node: root,
            depth: 0,
            parent: None,
        }];
        let mut visits = 0;
        while let Some(Next { node, depth, parent }) = next.pop() {
            request.check()?;
            let full = walked.found.len() == limits.elements || visits == VISITS;
            if full || time.remaining().is_zero() {
                walked.stops.add(if full { "elements" } else { "time" });
                for parent in next.iter().map(|next| next.parent).chain([parent]) {
                    walked.more_below(parent);
                }
                break;
            }
            visits += 1;
            let facts = self.tree.facts(&node);
            // A program that repeats itself could go on for ever.
            if !facts.id.is_empty() && !seen.insert(facts.id.clone()) {
                walked.stops.add("unreadable");
                walked.more_below(parent);
                continue;
            }
            if depth > 0 {
                match self.tree.next_sibling(&node) {
                    Ok(Some(node)) => next.push(Next { node, depth, parent }),
                    Ok(None) => {}
                    Err(_) => {
                        walked.stops.add("unreadable");
                        walked.more_below(parent);
                    }
                }
            }
            if depth > 0 && !limits.offscreen && facts.offscreen == Some(true) {
                walked.hidden += 1;
                walked.more_below(parent);
                continue;
            }
            // What is below a protected field can repeat what was typed there.
            // Many frames do not say whether they are protected; a field must.
            let open = match facts.password {
                Some(protected) => !protected,
                None => facts.role != "text_field",
            };
            let (child, seen_below) = match open.then(|| self.tree.first_child(&node)) {
                Some(Ok(child)) => {
                    let within = child.is_none() || depth < limits.depth;
                    (child, within)
                }
                None => (None, false),
                Some(Err(_)) => {
                    walked.stops.add("unreadable");
                    (None, false)
                }
            };
            let listed = depth == 0 || !walked.idle(&facts, parent, child.is_none());
            let parent = if listed {
                walked.more_below(parent);
                walked.found.push(Found {
                    node,
                    facts,
                    parent,
                    leaf: true,
                    text: None,
                });
                Some(walked.found.len() - 1)
            } else {
                parent
            };
            if !seen_below {
                walked.more_below(parent);
            }
            match child {
                Some(_) if depth == limits.depth => walked.stops.add("depth"),
                Some(node) => next.push(Next {
                    node,
                    depth: depth + 1,
                    parent,
                }),
                None => {}
            }
        }
        Ok(walked)
    }

    /// Values come last, so that a slow field costs its value, not the list.
    fn values(
        &mut self,
        walked: &mut Walked<T::Node>,
        limits: &Limits,
        time: &Request,
        request: &Request,
    ) -> Result<()> {
        let mut left = TEXT;
        for found in walked
            .found
            .iter_mut()
            .filter(|found| has_text(&found.facts, found.leaf))
        {
            request.check()?;
            if limits.text == 0 {
                break;
            }
            if left == 0 || time.remaining().is_zero() {
                walked.stops.add(if left == 0 { "text" } else { "time" });
                break;
            }
            match self.tree.text(&found.node, limits.text.min(left)) {
                Ok(text) => {
                    left -= text.as_ref().map_or(0, |text| text.content.chars().count().min(left));
                    found.text = text;
                }
                Err(_) => walked.stops.add("unreadable"),
            }
        }
        Ok(())
    }

    /// The live element that `wanted` means, if nothing speaks against it.
    fn prove(&mut self, window: &Window, wanted: &Wanted, request: &Request) -> Result<(T::Node, Facts)> {
        let known = self.known.iter().find(|known| known.window.hwnd() == window.hwnd());
        let entry = known
            .filter(|known| known.window.validate().is_ok())
            .and_then(|known| known.snapshot.as_ref())
            .filter(|(token, _)| *token == wanted.snapshot)
            .ok_or(Failure::new(
                Code::SnapshotExpired,
                "there is a newer list of this window, or none; read it again",
            ))?
            .1
            .iter()
            .find(|entry| entry.number == wanted.element)
            .ok_or(Failure::stale("the list has no element with this number"))?;
        let (listed, text, old) = (entry.node.clone(), entry.text.clone(), entry.facts.clone());
        if old.id.is_empty() {
            return Err(Failure::unsupported("this element cannot be told from others"));
        }
        let root = self.root(window)?;
        // Moved to another window, or taken out of this one?
        let mut above = Some(listed.clone());
        let mut holder = None;
        let mut inside = false;
        for _ in 0..ANCESTORS {
            request.check()?;
            let Some(node) = above else { break };
            if self.tree.same(&node, &root).map_err(unread)? {
                inside = true;
                break;
            }
            above = self.tree.parent(&node).map_err(unread)?;
            holder = holder.or_else(|| above.clone());
        }
        if !inside {
            return Err(CHANGED);
        }
        // Lists fill an element with other content while it scrolls. Its
        // identity stays, so what the person approved is compared as well.
        request.check()?;
        let live = self.tree.refresh(&listed).map_err(unread)?;
        let now = self.tree.facts(&live);
        let state = match wanted.action {
            Some(Action::Toggle) => old.checked == now.checked,
            Some(Action::Select) => old.selected == now.selected,
            Some(Action::Expand | Action::Collapse) => old.expansion == now.expansion,
            Some(_) => true,
            None => (old.checked, old.password) == (now.checked, now.password),
        };
        let person = |facts: &Facts| (facts.role, facts.name.clone(), facts.key.clone(), facts.pid);
        let moved = wanted.rect.is_some() && wanted.rect != now.rect;
        if old.id != now.id || person(&old) != person(&now) || !state || moved {
            return Err(CHANGED);
        }
        // Something that looks the same and lies in the same place came in.
        // Nobody can say any more which one the person meant.
        if let Some(holder) = holder.filter(|_| wanted.rect.is_some()) {
            let mut next = self.tree.first_child(&holder).map_err(unread)?;
            let mut left = BESIDE;
            while let Some(node) = next {
                request.check()?;
                let other = self.tree.facts(&node);
                if left == 0 || (other.id != now.id && other.rect == now.rect && person(&other) == person(&now)) {
                    return Err(CHANGED);
                }
                left -= 1;
                next = self.tree.next_sibling(&node).map_err(unread)?;
            }
        }
        match wanted.action {
            Some(action) if !now.actions().contains(&action) => {
                return Err(unavailable("the element does not offer this action now"));
            }
            None if now.enabled == Some(false) || now.offscreen == Some(true) => {
                return Err(unavailable("the element is disabled or not in view"));
            }
            None if wanted.focused && now.focused != Some(true) => {
                return Err(unavailable("the element no longer has the keyboard focus"));
            }
            _ => {}
        }
        if wanted.action == Some(Action::SetValue) {
            // Replacing text nobody has seen could destroy it.
            let Some(text) = text.filter(|text| !text.cut) else {
                return Err(unavailable("the text to replace was not completely read"));
            };
            let limit = text.content.chars().count() + 1;
            request.check()?;
            if self.tree.text(&live, limit).map_err(unread)?.as_ref() != Some(&text) {
                return Err(CHANGED);
            }
        }
        self.allowed(window, wanted, &now)?;
        Ok((live, now))
    }

    /// Asked last, directly before the action.
    fn allowed(&self, window: &Window, wanted: &Wanted, facts: &Facts) -> Result<()> {
        let hwnd = window.hwnd();
        if self.host.protected(hwnd) != Some(false) {
            return Err(unavailable("the window does not allow its content to be read"));
        }
        for pid in [window.pid(), facts.pid] {
            match self.host.permitted(pid) {
                Some(true) => {}
                Some(false) => return Err(unavailable("the window runs with higher rights than this app")),
                None => return Err(unavailable("Windows did not say which rights the window has")),
            }
        }
        if !self.host.usable(hwnd) {
            return Err(unavailable("the window is hidden, minimised or disabled"));
        }
        // Windows gives the focus only together with the front.
        if wanted.action == Some(Action::Focus) && self.host.foreground() != Some(hwnd) {
            return Err(unavailable("only the window in front can move its focus"));
        }
        window.validate()
    }
}

struct Walked<N> {
    found: Vec<Found<N>>,
    stops: Stops,
    hidden: usize,
}

impl<N> Walked<N> {
    /// Its own text would also say what is below it, and that is in the list
    /// already or was left out on purpose.
    fn more_below(&mut self, place: Option<usize>) {
        if let Some(found) = place.and_then(|place| self.found.get_mut(place)) {
            found.leaf = false;
        }
    }

    /// It says nothing that the list does not say already.
    fn idle(&self, facts: &Facts, parent: Option<usize>, leaf: bool) -> bool {
        if facts.password == Some(true) || facts.focused == Some(true) {
            return false;
        }
        let actions = facts.actions();
        if actions.iter().any(|action| *action != Action::ScrollIntoView) {
            return false;
        }
        let label = parent
            .and_then(|parent| self.found.get(parent))
            .map(|parent| &parent.facts.name);
        match facts.role {
            "group" | "unknown" => facts.name.is_empty() && !facts.offers.value,
            "static_text" => leaf && (facts.name.is_empty() || label == Some(&facts.name)),
            _ => false,
        }
    }
}

fn has_text(facts: &Facts, leaf: bool) -> bool {
    let known = matches!(
        facts.role,
        "text_field" | "combo_box" | "spinner" | "slider" | "progress_indicator" | "row" | "unknown"
    );
    let offered = facts.offers.value || (facts.offers.text && matches!(facts.role, "text_field" | "document"));
    // The text of a whole web page is already there, element by element.
    facts.password == Some(false) && offered && (known || (facts.role == "document" && leaf))
}

fn row(facts: &Facts, text: Option<&Text>) -> Value {
    // Text that was not completely shown cannot be replaced either.
    let whole = text.is_some_and(|text| !text.cut);
    let actions = facts
        .actions()
        .into_iter()
        .filter(|action| whole || *action != Action::SetValue);
    let name = cut(&facts.name, NAME);
    let checked = facts.checked.map(|checked| match checked {
        Checked::Off => json!(false),
        Checked::On => json!(true),
        Checked::Mixed => json!("mixed"),
    });
    let expanded = facts.expansion.and_then(|expansion| match expansion {
        Expansion::Expanded => Some(true),
        Expansion::Collapsed | Expansion::Partly => Some(false),
        Expansion::Leaf => None,
    });
    json!({
        "role": facts.role,
        "name": name.content,
        "value": text.map(|text| &text.content),
        "truncated": name.cut || text.is_some_and(|text| text.cut),
        "enabled": facts.enabled,
        "focused": facts.focused,
        "password": facts.password,
        "offscreen": facts.offscreen,
        "rect": facts.rect,
        "checked": checked,
        "selected": facts.selected,
        "expanded": expanded,
        "actions": actions.map(Action::name).collect::<Vec<_>>(),
    })
}

impl<T: Tree> Inside for Reader<T> {
    fn read(&mut self, window: &Window, limits: &Limits, request: &Request) -> Result<Value> {
        // Its text is as private as its picture.
        if self.host.protected(window.hwnd()) != Some(false) {
            return Err(Failure::new(
                Code::ObservationUnavailable,
                "the window does not allow its content to be read",
            ));
        }
        let place = self.known(window);
        // Whatever comes now, the old list is out of date.
        self.known[place].snapshot = None;
        let time = request.within(request.remaining().saturating_sub(RESERVE).min(READ));
        let root = self.root(window)?;
        let mut walked = self.walk(root, limits, &time, request)?;
        self.values(&mut walked, limits, &time, request)?;
        window.validate()?;
        let Walked { found, stops, hidden } = walked;
        // What the person can see gets the first numbers.
        let known = &mut self.known[place];
        let mut numbers = vec![0; found.len()];
        for seen in [true, false] {
            for (found, number) in found.iter().zip(&mut numbers) {
                if seen == (found.facts.offscreen != Some(true)) {
                    *number = known.number(&found.facts.id);
                }
            }
        }
        let mut depths = Vec::<u32>::with_capacity(found.len());
        let mut rows = Vec::with_capacity(found.len());
        let mut focused = None;
        for (at, found) in found.iter().enumerate() {
            let above = found
                .parent
                .and_then(|parent| depths.get(parent))
                .map(|depth| depth + 1);
            depths.push(above.unwrap_or(0));
            if found.facts.focused == Some(true) {
                focused = Some(numbers[at]);
            }
            let mut row = row(&found.facts, found.text.as_ref());
            row["number"] = numbers[at].into();
            row["depth"] = depths[at].into();
            row["parent"] = found.parent.map(|parent| numbers[parent]).into();
            rows.push(row);
        }
        let token = wire::token("elements")?;
        let entries = found.into_iter().zip(&numbers).map(|(found, number)| Entry {
            number: *number,
            node: found.node,
            facts: found.facts,
            text: found.text,
        });
        known.snapshot = Some((token.clone(), entries.collect()));
        Ok(json!({
            "snapshot": token,
            "window": {
                "rect": self.host.rect(window.hwnd()),
                "inFront": self.host.foreground().map(|front| front == window.hwnd()),
            },
            "elements": rows,
            "focused": focused,
            "offscreen": hidden,
            "stopReasons": stops.0,
        }))
    }

    fn check(&mut self, window: &Window, wanted: &Wanted, request: &Request) -> Result<()> {
        self.prove(window, wanted, request).map(drop)
    }

    fn act(&mut self, window: &Window, wanted: &Wanted, request: &Request, gate: &Gate) -> Result<Acted> {
        let Some(action) = wanted.action else {
            return Err(Failure::invalid("there is no action to run"));
        };
        let (node, before) = self.prove(window, wanted, request)?;
        let front = self.host.foreground();
        gate.enter(request)?;
        let answer = self.tree.act(&node, action, wanted.value.as_deref());
        gate.leave();
        if answer.is_ok() {
            request.accepted();
        }
        let after = self.host.foreground();
        let front_changed = front.zip(after).map(|(before, after)| before != after);
        let (dispatch, error) = match answer {
            Ok(()) => (Dispatch::Dispatched, None),
            Err(Fault::Refused) => {
                let refused = "the program refused the action";
                (Dispatch::NotDispatched, Some(unavailable(refused)))
            }
            // Also when the element is gone: a dialog that did what it was
            // asked for closes and takes its button along.
            Err(_) => {
                let unknown = "the program gave no answer; the action may still have happened";
                (Dispatch::Unknown, Some(Failure::new(Code::ExecutionUnknown, unknown)))
            }
        };
        let mut acted = Acted {
            dispatch,
            error,
            element: Value::Null,
            confirmed: false,
            front_changed,
        };
        // Only a look. If it fails, the action still counts as it is.
        if request.check().is_err() {
            return Ok(acted);
        }
        let Ok(live) = self.tree.refresh(&node) else {
            return Ok(acted);
        };
        let now = self.tree.facts(&live);
        if now.id != before.id {
            return Ok(acted);
        }
        let mut text = None;
        if let Some(value) = wanted.value.as_ref().filter(|_| now.password == Some(false)) {
            let limit = value.chars().count() + 1;
            text = self.tree.text(&live, limit).ok().flatten();
        }
        acted.confirmed = dispatch == Dispatch::Dispatched
            && match action {
                Action::Invoke => false,
                Action::Toggle => now.checked.is_some() && now.checked != before.checked,
                Action::Select => now.selected == Some(true),
                Action::Expand => now.expansion == Some(Expansion::Expanded),
                Action::Collapse => now.expansion == Some(Expansion::Collapsed),
                Action::ScrollIntoView => now.offscreen == Some(false),
                Action::Focus => now.focused == Some(true),
                Action::SetValue => {
                    let lines = |text: &str| text.replace("\r\n", "\n").replace('\r', "\n");
                    let shown = text.as_ref().filter(|text| !text.cut).map(|text| lines(&text.content));
                    shown.is_some() && shown == wanted.value.as_deref().map(lines)
                }
            };
        acted.element = row(&now, text.as_ref());
        acted.element["number"] = wanted.element.into();
        Ok(acted)
    }
}

/// A name on one line and of a sane length, as it is compared and shown.
pub(super) fn name(text: &str) -> String {
    line(&cut(text, 4 * NAME).content)
}
