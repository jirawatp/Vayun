//! For tests: which drivers a task started, what it asked them, how many bytes
//! went over their pipes, how many pictures were packed, and how often its worker woke only to look around.
//! Never a value: the names of methods and queries, and numbers.
use super::Access;
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    io::Read,
    sync::{Arc, Mutex},
};

#[derive(Clone, Default, Debug)]
pub(crate) struct Tally {
    /// The drivers and their requests, in the order of their start and sending.
    pub(crate) lines: Vec<&'static str>,
    drivers: Vec<u32>,
    pub(crate) sent: usize,
    pub(crate) got: usize,
    /// Pictures that a driver had to pack. The others were only compared.
    pub(crate) packed: usize,
    /// How often a wait ended without anything to do, by its place.
    pub(crate) idle: BTreeMap<&'static str, usize>,
}

impl Tally {
    pub(crate) fn count(&self, line: &str) -> usize {
        self.lines.iter().filter(|known| **known == line).count()
    }

    pub(crate) fn starts(&self) -> usize {
        self.drivers.len()
    }

    pub(super) fn last(&self) -> u32 {
        *self.drivers.last().unwrap()
    }

    /// Whether all of its drivers are gone, or go within a second.
    pub(crate) fn all_ended(&self) -> bool {
        self.drivers.iter().all(|pid| super::joined::ended(*pid))
    }
}

pub(crate) type Shared = Arc<Mutex<Tally>>;

thread_local! {
    static HERE: RefCell<Option<Shared>> = const { RefCell::new(None) };
}

/// Counts on this thread from here on, and on every worker it starts.
pub(crate) fn begin() -> Shared {
    let tally = Shared::default();
    join(Some(tally.clone()));
    tally
}

pub(crate) fn here() -> Option<Shared> {
    HERE.with_borrow(Clone::clone)
}

pub(crate) fn join(tally: Option<Shared>) {
    HERE.set(tally);
}

pub(crate) fn take(tally: &Shared) -> Tally {
    std::mem::take(&mut *tally.lock().unwrap())
}

fn note(write: impl FnOnce(&mut Tally)) {
    if let Some(tally) = here() {
        write(&mut tally.lock().unwrap());
    }
}

/// A wait of this place ended by itself, and it starts again.
pub(crate) fn idle(place: &'static str) {
    note(|tally| *tally.idle.entry(place).or_default() += 1);
}

pub(super) fn start(access: Access, pid: u32) {
    note(|tally| {
        tally.drivers.push(pid);
        tally.lines.push(match access {
            Access::Metadata => "start metadata",
            Access::Background => "start background",
            Access::Directed => "start directed",
            Access::ForegroundRead => "start one picture",
            Access::LocatorClick => "start one click",
            Access::Watch => "start watch",
            Access::Foreground => "start foreground",
        });
    });
}

pub(super) fn sent(method: &str, params: &Value, bytes: usize) {
    let line = match (method, params["query"]["kind"].as_str()) {
        ("hello", _) => "hello",
        ("begin", _) => "begin",
        ("inspect", Some("applications")) if params["query"]["soon"] == true => "names",
        ("inspect", Some("applications")) if params["query"].get("windowTitle").is_none() => "list",
        ("inspect", Some("applications")) => "title",
        ("inspect", Some("windowCatalogue")) => "windows",
        ("inspect", _) => "inspect",
        ("capture", _) => "capture",
        ("execute", _) => "execute",
        ("finish", _) => "finish",
        ("elements", _) => "elements",
        _ => "other",
    };
    note(|tally| {
        tally.lines.push(line);
        tally.packed += usize::from(line == "capture" && params["digest"] != "only");
        tally.sent += bytes;
    });
}

/// The answers of one driver, counted while its reader takes them.
pub(super) struct Counted<R>(R, Option<Shared>);

impl<R> Counted<R> {
    pub(super) fn new(from: R) -> Self {
        Self(from, here())
    }
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        let count = self.0.read(into)?;
        if let Some(tally) = &self.1 {
            tally.lock().unwrap().got += count;
        }
        Ok(count)
    }
}
