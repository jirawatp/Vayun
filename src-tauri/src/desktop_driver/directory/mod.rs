// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Read/NativeRead.cs, Sources/Objects/NativeStore.cs, Sources/Windowing/NativeWindowDiscovery.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! Which programs have windows, by exact title or by name, and the tokens
//! every later request must use for one of them. Reads only: no window is
//! shown, activated or messaged, and no program is started.
pub(crate) mod binding;
pub(crate) mod context;
pub(crate) mod events;
pub(crate) mod identity;
mod names;
pub(crate) mod system;
pub(crate) mod whole;
#[cfg(windows)]
pub(crate) mod win32;

use super::{
    request::Request,
    wire::{self, Failure, Result},
};
use binding::Binding;
use events::{Registry, Watch};
use identity::{State, Window};
use names::{Budget, Labels, PICKER, QUERY, START};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::Arc};
use system::{Hwnd, System};

const APPLICATIONS: usize = 4096;
const WINDOWS: usize = 512;
const ROWS: usize = 256;
/// One less than a caption buffer holds: a longer title that was cut can then
/// never compare equal.
const TITLE: usize = 4094;

/// Why a reply may not be the whole truth. The client refuses a reply that
/// carries any of these, except in the picker. Fixed text: no title or name.
#[derive(Default)]
struct Notes(Vec<&'static str>);

impl Notes {
    fn add(&mut self, note: &'static str) {
        if !self.0.contains(&note) {
            self.0.push(note);
        }
    }
}

struct Record {
    window: Window,
    /// The id the shell groups this window under, if it has one.
    application_id: Option<String>,
    /// Token of the program: process, start time and application id.
    application: String,
    instance: String,
    root: String,
    surface: String,
}

/// Every window this session has named. Tokens stay the same for as long as
/// the window lives and are never given to another one.
pub(crate) struct Windows {
    session: String,
    system: Arc<dyn System>,
    registry: Arc<Registry>,
    records: HashMap<Hwnd, Record>,
    labels: Labels,
}

impl Windows {
    pub(crate) fn new(session: String, system: Arc<dyn System>, registry: Arc<Registry>) -> Self {
        Self {
            session,
            labels: Labels::new(system.clone()),
            system,
            registry,
            records: HashMap::new(),
        }
    }

    /// The window behind the three tokens, checked just now. The answer is
    /// good for one step: call `Window::validate` again directly before the
    /// next one. Whether the window is visible or minimised is not checked.
    pub(crate) fn resolve(&self, binding: &Binding) -> Result<Window> {
        let record = self
            .records
            .values()
            .find(|record| record.surface == binding.surface)
            .filter(|record| {
                binding.session == self.session && record.instance == binding.instance && record.root == binding.root
            })
            .ok_or(Failure::stale("this window is not known to the session"))?;
        record.window.validate()?;
        Ok(record.window.clone())
    }

    /// The Windows calls behind every window of this session.
    pub(crate) fn system(&self) -> &Arc<dyn System> {
        &self.system
    }

    /// The session every binding in a request must name.
    pub(crate) fn session(&self) -> &str {
        &self.session
    }

    /// A window that no request has named, for input to whatever is in front.
    /// It gets no tokens. Fails unless it can be told apart from later ones.
    pub(crate) fn identify(&self, window: Hwnd) -> Result<Window> {
        Window::identify(window, &self.registry, &self.system)
    }

    /// Notices when any window ends, also a child. See `Registry::watch`.
    pub(crate) fn watch(&self, window: Hwnd) -> Watch {
        self.registry.watch(window)
    }

    #[cfg(windows)]
    pub(crate) fn registry(&self) -> &Arc<Registry> {
        &self.registry
    }

    fn listed(&self, window: Hwnd) -> bool {
        // A window the compositor says nothing about stays in the list.
        // Dropping it could hide that a title or a name is not unique.
        self.system.exists(window)
            && self.system.visible(window)
            && !self.system.shadow(window)
            && self.system.cloaked(window) != Some(true)
    }

    fn collect(&self, notes: &mut Notes) -> (Vec<Hwnd>, bool) {
        let (mut windows, complete) = self.system.windows();
        if !complete {
            notes.add("Windows did not list every top-level window.");
        }
        windows.retain(|window| self.listed(*window));
        // The list can miss windows of the shell itself.
        let front = self.system.foreground().and_then(|window| self.system.root(window));
        if let Some(front) = front.filter(|front| !windows.contains(front) && self.listed(*front)) {
            windows.insert(0, front);
        }
        (windows, complete)
    }

    fn application_id(&self, window: Hwnd) -> Option<String> {
        self.system
            .application_id(window)
            .filter(|id| !id.trim().is_empty() && id.encode_utf16().count() <= 128 && !id.chars().any(char::is_control))
    }

    fn application(&self, window: &Window, id: Option<&str>) -> Result<String> {
        let same = |record: &&Record| {
            record.window.pid() == window.pid()
                && record.window.created() == window.created()
                && record.application_id.as_deref() == id
        };
        match self.records.values().find(same) {
            Some(record) => Ok(record.application.clone()),
            None => wire::token("application"),
        }
    }

    /// Identifies a window or confirms it is still the known one.
    fn retain(&mut self, hwnd: Hwnd) -> Result<()> {
        let known = self.records.get(&hwnd).map(|record| record.window.clone());
        if let Some(window) = known {
            match window.state() {
                State::Same => return self.refresh(hwnd, &window),
                State::Ended => drop(self.records.remove(&hwnd)),
                // Not knowing is no reason to hand out new tokens.
                State::Unknown => return window.validate(),
            }
        }
        let window = Window::identify(hwnd, &self.registry, &self.system)?;
        let application_id = self.application_id(hwnd);
        let record = Record {
            application: self.application(&window, application_id.as_deref())?,
            application_id,
            window,
            instance: wire::token("instance")?,
            root: wire::token("window")?,
            surface: wire::token("surface")?,
        };
        self.records.insert(hwnd, record);
        Ok(())
    }

    /// Some programs set their application id only after the window is shown.
    /// The window keeps its tokens, but it now belongs to another application.
    fn refresh(&mut self, hwnd: Hwnd, window: &Window) -> Result<()> {
        let Some(id) = self.application_id(hwnd) else {
            return Ok(());
        };
        if self
            .records
            .get(&hwnd)
            .is_some_and(|r| r.application_id.as_ref() == Some(&id))
        {
            return Ok(());
        }
        window.validate()?;
        let application = self.application(window, Some(&id))?;
        if let Some(record) = self.records.get_mut(&hwnd) {
            record.application = application;
            record.application_id = Some(id);
        }
        Ok(())
    }

    /// Every window that can be identified, in order. One that cannot makes
    /// the reply incomplete: it could be the second match for a name.
    fn scan(&mut self, notes: &mut Notes, budget: Budget, request: &Request) -> Result<Vec<Hwnd>> {
        request.check()?;
        let (windows, _) = self.collect(notes);
        self.records.retain(|_, record| record.window.state() != State::Ended);
        let mut found = Vec::with_capacity(windows.len());
        for hwnd in windows {
            request.check()?;
            match self.retain(hwnd) {
                Ok(()) => found.push(hwnd),
                Err(failure) if failure.stops() => return Err(failure),
                Err(_) if !self.system.exists(hwnd) => {}
                Err(_) => notes.add("A visible window could not be identified."),
            }
        }
        let mut ids = Vec::new();
        for id in self.found(&found).filter_map(|record| record.application_id.as_ref()) {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        self.labels.resolve(&ids, budget, request)?;
        Ok(found)
    }

    fn found<'a>(&'a self, windows: &'a [Hwnd]) -> impl Iterator<Item = &'a Record> {
        windows.iter().filter_map(|hwnd| self.records.get(hwnd))
    }

    /// What the shell calls the application, or its id, or its executable.
    fn display_name<'a>(&'a self, record: &'a Record) -> &'a str {
        record
            .application_id
            .as_deref()
            .map_or(record.window.process_name(), |id| self.labels.get(id).unwrap_or(id))
    }

    /// Windows grouped by program, in order of their first window.
    fn groups<'a>(&'a self, windows: &'a [Hwnd], notes: &mut Notes) -> Vec<Vec<&'a Record>> {
        let mut groups: Vec<Vec<&Record>> = Vec::new();
        for record in self.found(windows) {
            let known = groups
                .iter()
                .position(|group| group[0].application == record.application);
            match known {
                Some(n) if groups[n].len() == WINDOWS => notes.add("The windows of one application were cut."),
                Some(n) => groups[n].push(record),
                None if groups.len() == APPLICATIONS => notes.add("The list of applications was cut."),
                None => groups.push(vec![record]),
            }
        }
        groups
    }

    /// Another program shows the same name as this one. The person allowed a
    /// name, so nobody can say which of the two was meant.
    fn shares_name(&self, record: &Record, windows: &[Hwnd]) -> bool {
        let process = |record: &Record| record.window.process_name().encode_utf16().collect::<Vec<_>>();
        self.found(windows).any(|other| {
            let same_program = match (&record.application_id, &other.application_id) {
                (Some(one), Some(two)) => one == two,
                _ => self.system.same_text(&process(record), &process(other)),
            };
            !same_program && self.display_name(record) == self.display_name(other)
        })
    }

    /// Windows with exactly this title. More than one means the title does
    /// not name a window, which the reply says with `complete: false`.
    pub(crate) fn titled(&mut self, title: &str, request: &Request) -> Result<Value> {
        let wanted: Vec<u16> = title.encode_utf16().collect();
        if title.trim().is_empty() || wanted.len() > TITLE {
            return Err(Failure::invalid("the window title is blank or too long"));
        }
        request.check()?;
        let mut notes = Notes::default();
        let (windows, mut complete) = self.collect(&mut notes);
        let mut matched = Vec::new();
        for hwnd in windows {
            request.check()?;
            let Some(caption) = self.system.caption(hwnd) else {
                complete &= !self.listed(hwnd);
                continue;
            };
            if caption != wanted {
                continue;
            }
            match self.confirm(hwnd, &wanted, request) {
                Ok(()) => matched.push(hwnd),
                Err(failure) if failure.stops() => return Err(failure),
                Err(_) => complete = false,
            }
            if matched.len() == 2 {
                complete = false;
                break;
            }
        }
        if !complete && matched.len() < 2 {
            notes.add("The title could not be checked for every visible window.");
        }
        let applications: Vec<_> = self
            .groups(&matched, &mut notes)
            .into_iter()
            .map(|group| {
                let name = self.display_name(group[0]);
                let process = group[0].window.process_name();
                let windows: Vec<_> = group
                    .iter()
                    .map(|record| json!({"selector": record.instance, "window": record.root}))
                    .collect();
                let mut row = json!({"id": group[0].application, "displayName": name, "isRunning": true,
                    "windows": windows});
                if name != process {
                    row["aliases"] = json!([process]);
                }
                row
            })
            .collect();
        Ok(
            json!({"kind": "applications", "session": self.session, "platform": "windows", "stopReasons": notes.0,
            "scope": "runningWindows", "applications": applications,
            "windowTitle": {"title": title, "complete": complete}}),
        )
    }

    fn confirm(&mut self, hwnd: Hwnd, title: &[u16], request: &Request) -> Result<()> {
        self.retain(hwnd)?;
        // The label comes first: a slow shell must not age the checks below.
        let id: Vec<_> = self
            .records
            .get(&hwnd)
            .and_then(|record| record.application_id.clone())
            .into_iter()
            .collect();
        self.labels.resolve(&id, QUERY, request)?;
        if self.system.caption(hwnd).as_deref() != Some(title) {
            return Err(Failure::stale("the title changed during the lookup"));
        }
        match self.records.get(&hwnd) {
            Some(record) => record.window.validate(),
            None => Err(Failure::stale("the window ended during the lookup")),
        }
    }

    /// Visible windows of every program with this name: the shell's label,
    /// the application id or the executable, whatever the case.
    pub(crate) fn catalogue(&mut self, name: &str, request: &Request) -> Result<Value> {
        let wanted: Vec<u16> = name.encode_utf16().collect();
        if name.trim().is_empty() || wanted.len() > TITLE {
            return Err(Failure::invalid("the application name is blank or too long"));
        }
        let mut notes = Notes::default();
        let found = self.scan(&mut notes, QUERY, request)?;
        // Read after the labels, which may have taken a while.
        let front = self
            .system
            .foreground()
            .filter(|front| found.contains(front))
            .and_then(|front| self.records.get(&front))
            .map(|record| record.application.clone());
        let mut rows = Vec::new();
        let mut ended = Vec::new();
        for record in self.found(&found) {
            let named = |text: &str| self.system.same_text(&text.encode_utf16().collect::<Vec<_>>(), &wanted);
            if !named(self.display_name(record))
                && !record.application_id.as_deref().is_some_and(named)
                && !named(record.window.process_name())
            {
                continue;
            }
            request.check()?;
            let hwnd = record.window.hwnd();
            if !self.system.visible(hwnd) {
                continue;
            }
            if self.shares_name(record, &found) {
                notes.add("Two programs show the same name.");
            }
            if rows.len() == ROWS {
                notes.add("The list of matching windows was cut.");
                break;
            }
            let title = match read_title(&*self.system, &record.window, &mut notes) {
                Ok(title) => title,
                Err(_) if record.window.state() == State::Ended => {
                    ended.push(hwnd);
                    notes.add("A matching window ended during the lookup.");
                    continue;
                }
                Err(failure) => return Err(failure),
            };
            rows.push(json!({"selector": record.application,
                // About the program, not this window.
                "appIsForeground": front.as_ref().map(|front| *front == record.application),
                "window": {"window": record.root, "instance": record.instance, "surface": record.surface,
                    "node": null, "parent": null, "title": title, "kind": "window",
                    "nativeWindow": true, "accessibility": false}}));
        }
        for hwnd in ended {
            self.records.remove(&hwnd);
        }
        Ok(
            json!({"kind": "windowCatalogue", "session": self.session, "platform": "windows",
            "stopReasons": notes.0, "appName": name, "windows": rows}),
        )
    }

    /// Names only, for the Private mode picker. No title, path or window
    /// token. The picker refuses a reply that has a `scope`.
    pub(crate) fn running(&mut self, request: &Request) -> Result<Value> {
        self.programs(PICKER, request)
    }

    /// The same for a task that is about to start, which cannot wait long. A
    /// name that is missing is an application id, which is no name anybody
    /// says, so the task asks as if the program did not run.
    #[cfg_attr(not(test), expect(dead_code, reason = "no request asks for it yet"))]
    pub(crate) fn running_at_start(&mut self, request: &Request) -> Result<Value> {
        self.programs(START, request)
    }

    fn programs(&mut self, budget: Budget, request: &Request) -> Result<Value> {
        let mut notes = Notes::default();
        let found = self.scan(&mut notes, budget, request)?;
        let applications: Vec<_> = self
            .groups(&found, &mut notes)
            .into_iter()
            .map(|group| json!({"id": group[0].application, "displayName": self.display_name(group[0]), "isRunning": true}))
            .collect();
        Ok(
            json!({"kind": "applications", "session": self.session, "platform": "windows",
            "stopReasons": notes.0, "applications": applications}),
        )
    }
}

/// The caption between two checks that it still belongs to the same window.
fn read_title(system: &dyn System, window: &Window, notes: &mut Notes) -> Result<String> {
    window.validate()?;
    let title = system.caption(window.hwnd());
    window.validate()?;
    let title = title.unwrap_or_else(|| {
        notes.add("The title of a matching window could not be read.");
        Vec::new()
    });
    if title.len() > TITLE {
        notes.add("The title of a matching window may be cut.");
    }
    // Lossy on purpose: a broken title then matches no window and is refused.
    Ok(String::from_utf16_lossy(&title))
}

#[cfg(test)]
mod tests;
