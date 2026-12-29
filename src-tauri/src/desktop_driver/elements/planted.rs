//! Only in tests. Wine has no UI Automation, so a test window can ask for a
//! tree made of values. Everything before and after the tree stays real, and
//! the window is told what was done to it. All other windows go to UI
//! Automation.
use super::{
    fake::Fake,
    reader::{Acted, Inside, Limits, Reader, Wanted},
    tree::{Action, Checked, Expansion, Fault, Offers},
    uia,
    worker::Gate,
};
use crate::desktop_driver::{
    directory::{identity::Window, system::Hwnd},
    request::Request,
    testbed::{DONE, ELEMENTS},
    wire::{Dispatch, Result},
};
use serde_json::Value;
use std::sync::Arc;
use windows_sys::Win32::{
    Foundation::RECT,
    UI::WindowsAndMessaging::{GetForegroundWindow, GetPropW, GetWindowRect, PostMessageW},
};

/// One element: role, name and place in the window.
type Plant = (&'static str, &'static str, [i32; 4]);

/// The window's own element comes first and is not in this list, so the first
/// one here has the number 1.
const PLANTS: [Plant; 11] = [
    ("button", "Open file", [20, 20, 80, 30]),
    ("button", "", [120, 20, 30, 30]),
    ("checkbox", "Wrap text", [20, 70, 120, 24]),
    ("text_field", "Search", [20, 110, 150, 24]),
    ("text_field", "Password", [20, 150, 150, 24]),
    ("button", "Send", [20, 190, 80, 30]),
    ("tab", "Second", [200, 20, 80, 30]),
    ("combo_box", "Size", [200, 70, 100, 24]),
    ("static_text", "Ready", [20, 240, 80, 20]),
    ("button", "ส่ง", [200, 110, 80, 30]),
    ("slider", "Volume", [200, 150, 100, 20]),
];
const STATUS: usize = 9;

struct Plot {
    window: Hwnd,
    seed: usize,
    fake: Fake,
    reader: Reader<Fake>,
}

struct Planted {
    real: Result<Box<dyn Inside>>,
    plots: Vec<Plot>,
}

pub(super) fn open() -> Result<Box<dyn Inside>> {
    Ok(Box::new(Planted {
        real: uia::open(),
        plots: Vec::new(),
    }))
}

/// Fills a tree. Another seed is the same window after something changed: 2
/// moves the first button, 3 renames it, 4 repeats it, 5 disables it, 6
/// empties the window, 7 is an app that never answers an action, and 8 a
/// browser that has not prepared its page yet.
fn plant(fake: &Fake, seed: usize) {
    fake.hook(move |_, call, _| (seed == 7 && call == "act").then_some(Fault::Slow));
    if seed == 6 {
        fake.pane().items.iter_mut().skip(1).for_each(|item| item.gone = true);
        return;
    }
    fake.pane().items.truncate(1);
    for (role, name, _) in PLANTS {
        fake.add(Some(0), role, name, |item| {
            let facts = &mut item.facts;
            match role {
                "button" => facts.offers.invoke = true,
                "checkbox" => {
                    facts.offers.toggle = true;
                    facts.checked = Some(Checked::Off);
                }
                "tab" => {
                    facts.offers.select = true;
                    facts.selected = Some(false);
                }
                "combo_box" => {
                    facts.offers.expand = true;
                    facts.expansion = Some(Expansion::Collapsed);
                }
                "text_field" => {
                    facts.read_only = Some(false);
                    facts.focusable = Some(true);
                    facts.focused = Some(false);
                    facts.password = Some(name == "Password");
                    facts.offers = Offers {
                        value: true,
                        ..Offers::default()
                    };
                    item.text = Some(
                        if name == "Password" {
                            "hunter-seventeen"
                        } else {
                            "draft"
                        }
                        .into(),
                    );
                }
                _ => {}
            }
        });
    }
    match seed {
        3 => fake.change(1, |item| item.facts.name = "Delete file".into()),
        4 => drop(fake.button("Open file")),
        5 => fake.change(1, |item| item.facts.enabled = Some(false)),
        8 => drop(fake.add(Some(0), "document", "", |_| {})),
        _ => {}
    }
}

impl Planted {
    /// The planted tree of this window as it is now, or the real reader.
    fn plot(&mut self, window: &Window) -> Option<&mut Plot> {
        let hwnd = window.hwnd();
        // SAFETY: a static name. The value is a number, nothing is behind it.
        let seed = unsafe { GetPropW(hwnd.raw(), ELEMENTS) }.addr();
        if seed == 0 {
            return None;
        }
        let at = match self.plots.iter().position(|plot| plot.window == hwnd) {
            Some(at) => at,
            None => {
                let fake = Fake::new(hwnd, window.pid());
                self.plots.push(Plot {
                    window: hwnd,
                    seed: 0,
                    reader: Reader::new(fake.clone(), Arc::new(fake.clone())),
                    fake,
                });
                self.plots.len() - 1
            }
        };
        let plot = &mut self.plots[at];
        if plot.seed != seed {
            plot.seed = seed;
            plant(&plot.fake, seed);
        }
        let mut bounds = RECT::default();
        // SAFETY: one exclusive buffer and a window handle, which may be gone.
        let front = unsafe {
            GetWindowRect(hwnd.raw(), &mut bounds);
            GetForegroundWindow()
        };
        let mut pane = plot.fake.pane();
        pane.front = Some(Hwnd(front.addr() as isize));
        for (place, item) in pane.items.iter_mut().enumerate() {
            // The repeated button lies where the first one is.
            let spot = match place {
                0 => [0, 0, bounds.right - bounds.left, bounds.bottom - bounds.top],
                1 if seed == 2 => [20, 21, 80, 30],
                _ => PLANTS.get(place - 1).unwrap_or(&PLANTS[0]).2,
            };
            item.facts.rect = Some([bounds.left + spot[0], bounds.top + spot[1], spot[2], spot[3]]);
        }
        drop(pane);
        Some(plot)
    }

    fn real(&mut self) -> Result<&mut dyn Inside> {
        match &mut self.real {
            Ok(real) => Ok(&mut **real),
            Err(failure) => Err(*failure),
        }
    }
}

impl Inside for Planted {
    fn read(&mut self, window: &Window, limits: &Limits, request: &Request) -> Result<Value> {
        match self.plot(window) {
            Some(plot) => plot.reader.read(window, limits, request),
            None => self.real()?.read(window, limits, request),
        }
    }

    fn check(&mut self, window: &Window, wanted: &Wanted, request: &Request) -> Result<()> {
        match self.plot(window) {
            Some(plot) => plot.reader.check(window, wanted, request),
            None => self.real()?.check(window, wanted, request),
        }
    }

    fn act(&mut self, window: &Window, wanted: &Wanted, request: &Request, gate: &Gate) -> Result<Acted> {
        let Some(plot) = self.plot(window) else {
            return self.real()?.act(window, wanted, request, gate);
        };
        let acted = plot.reader.act(window, wanted, request, gate)?;
        if acted.dispatch == Dispatch::Dispatched {
            let place = wanted.element as usize;
            if (wanted.action, place) == (Some(Action::Invoke), 1) {
                plot.fake.change(STATUS, |item| item.facts.name = "Opened".into());
            }
            let kind = Action::ALL
                .iter()
                .position(|(action, _)| Some(*action) == wanted.action);
            // SAFETY: plain numbers for the window of the test.
            unsafe { PostMessageW(window.hwnd().raw(), DONE, place, kind.unwrap_or(99) as isize) };
        }
        Ok(acted)
    }
}
