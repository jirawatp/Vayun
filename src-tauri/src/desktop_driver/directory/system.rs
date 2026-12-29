// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Windowing/NativeWindowDiscovery.cs, Sources/Windowing/NativeProcessLifetime.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! The Windows calls the directory needs, behind one trait. All of them only
//! read. Nothing here shows, raises, activates or messages a window.

/// A borrowed window handle. It can name another window a moment later, so
/// nothing may act on one without `Window::validate`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Hwnd(pub(crate) isize);

/// `WAIT_OBJECT_0` and `WAIT_TIMEOUT` for a process handle.
pub(super) const ENDED: u32 = 0;
pub(super) const RUNNING: u32 = 258;
/// `GetExitCodeProcess` for a process that has not ended.
pub(super) const STILL_ACTIVE: u32 = 259;

/// An open process handle. Closed on drop.
pub(crate) trait Process {
    /// Creation time in raw FILETIME ticks.
    fn created(&self) -> Option<u64>;
    /// The status of a wait that does not block.
    fn status(&self) -> u32;
    fn exit_code(&self) -> Option<u32>;
}

pub(crate) trait System: Send + Sync {
    /// Top-level windows from front to back, and whether the list is complete.
    fn windows(&self) -> (Vec<Hwnd>, bool);
    fn foreground(&self) -> Option<Hwnd>;
    fn root(&self, window: Hwnd) -> Option<Hwnd>;
    fn exists(&self, window: Hwnd) -> bool;
    fn visible(&self, window: Hwnd) -> bool;
    /// The drop shadow Windows draws around a popup.
    fn shadow(&self, window: Hwnd) -> bool;
    /// `None` when the compositor does not answer.
    fn cloaked(&self, window: Hwnd) -> Option<bool>;
    /// Up to 4095 UTF-16 units. `None` when the caption cannot be read.
    fn caption(&self, window: Hwnd) -> Option<Vec<u16>>;
    /// Process and thread id. Zero when unknown.
    fn owner(&self, window: Hwnd) -> (u32, u32);
    /// `watch` also asks for the right to wait on the process, which some
    /// processes refuse.
    fn open(&self, pid: u32, watch: bool) -> Option<Box<dyn Process>>;
    /// The executable's file name without its extension: the client's own rule.
    fn process_name(&self, pid: u32) -> Option<String>;
    /// The application id the shell uses for this window.
    fn application_id(&self, window: Hwnd) -> Option<String>;
    /// The name the shell shows for an application id. May block for long.
    fn label(&self, application_id: &str) -> Option<String>;
    /// An id that no program has, to ask the shell for before any other.
    fn first_label(&self) -> Option<&'static str> {
        None
    }
    /// Windows' own case folding, unit by unit.
    fn same_text(&self, left: &[u16], right: &[u16]) -> bool;
    /// The window of the app, if this is the frame of a store app.
    fn app_inside(&self, frame: Hwnd) -> Option<Hwnd>;
    /// `child` is somewhere in `window`.
    fn inside(&self, window: Hwnd, child: Hwnd) -> bool;
}

/// A desktop made of values, for tests on every system. Other parts can use it too.
#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use crate::desktop_driver::directory::events::Registry;
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex, MutexGuard},
    };

    #[derive(Clone)]
    pub(crate) struct FakeProcess {
        pub(crate) name: Option<String>,
        pub(crate) created: Option<u64>,
        pub(crate) status: u32,
        pub(crate) exit_code: Option<u32>,
        /// Refuses the right to wait.
        pub(crate) protected: bool,
    }

    #[derive(Clone)]
    pub(crate) struct FakeWindow {
        pub(crate) pid: u32,
        pub(crate) thread: u32,
        pub(crate) title: Option<Vec<u16>>,
        pub(crate) visible: bool,
        pub(crate) shadow: bool,
        pub(crate) cloaked: Option<bool>,
        pub(crate) root: Hwnd,
        pub(crate) parent: Option<Hwnd>,
        pub(crate) application_id: Option<String>,
    }

    #[derive(Default)]
    pub(crate) struct Desk {
        pub(crate) order: Vec<Hwnd>,
        pub(crate) incomplete: bool,
        pub(crate) front: Option<Hwnd>,
        pub(crate) windows: HashMap<Hwnd, FakeWindow>,
        pub(crate) processes: HashMap<u32, FakeProcess>,
        pub(crate) labels: HashMap<String, String>,
        /// The app in the frame of a store app.
        pub(crate) apps: HashMap<Hwnd, Hwnd>,
        /// Runs once, just after the caption of this window was read this often.
        #[allow(clippy::type_complexity)]
        pub(crate) after_caption: Option<(Hwnd, u32, Box<dyn FnOnce(&mut Desk) + Send>)>,
        pub(crate) label_calls: Vec<String>,
        pub(crate) first_label: Option<&'static str>,
        /// The next look for a label panics.
        pub(crate) label_breaks: bool,
        pub(crate) open_handles: i32,
        pub(crate) opened: u32,
    }

    /// A desktop that exists only in this value.
    #[derive(Clone)]
    pub(crate) struct Fake {
        pub(crate) desk: Arc<Mutex<Desk>>,
        pub(crate) registry: Arc<Registry>,
        /// Holds back every label until something arrives, if set.
        pub(crate) slow: Arc<Mutex<Option<std::sync::mpsc::Receiver<()>>>>,
    }

    struct Handle(FakeProcess, Arc<Mutex<Desk>>);

    impl Process for Handle {
        fn created(&self) -> Option<u64> {
            self.0.created
        }
        fn status(&self) -> u32 {
            self.0.status
        }
        fn exit_code(&self) -> Option<u32> {
            self.0.exit_code
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            self.1.lock().unwrap().open_handles -= 1;
        }
    }

    impl Fake {
        pub(crate) fn new() -> Self {
            let registry = Arc::new(Registry::default());
            registry.set_active(true);
            Self {
                desk: Arc::default(),
                registry,
                slow: Arc::default(),
            }
        }

        pub(crate) fn desk(&self) -> MutexGuard<'_, Desk> {
            self.desk.lock().unwrap()
        }

        pub(crate) fn process(&self, pid: u32, name: &str) {
            let process = FakeProcess {
                name: Some(name.to_owned()),
                created: Some(u64::from(pid) * 1000),
                status: RUNNING,
                exit_code: Some(STILL_ACTIVE),
                protected: false,
            };
            self.desk().processes.insert(pid, process);
        }

        /// A visible top-level window behind the existing ones.
        pub(crate) fn window(&self, id: isize, pid: u32, title: &str) -> Hwnd {
            let hwnd = Hwnd(id);
            let window = FakeWindow {
                pid,
                thread: pid + 1,
                title: Some(title.encode_utf16().collect()),
                visible: true,
                shadow: false,
                cloaked: Some(false),
                root: hwnd,
                parent: None,
                application_id: None,
            };
            let mut desk = self.desk();
            desk.windows.insert(hwnd, window);
            desk.order.push(hwnd);
            hwnd
        }

        /// A window of this program inside another one.
        pub(crate) fn inside(&self, id: isize, parent: isize, pid: u32) {
            let root = self.read(Hwnd(parent), |w| w.root).unwrap();
            self.window(id, pid, "");
            self.desk().order.retain(|other| other.0 != id);
            self.change(Hwnd(id), |w| (w.root, w.parent) = (root, Some(Hwnd(parent))));
        }

        pub(crate) fn change(&self, hwnd: Hwnd, change: impl FnOnce(&mut FakeWindow)) {
            change(self.desk().windows.get_mut(&hwnd).unwrap());
        }

        /// The window goes away and the observer hears about it.
        pub(crate) fn destroy(&self, hwnd: Hwnd) {
            {
                let mut desk = self.desk();
                desk.windows.remove(&hwnd);
                desk.order.retain(|other| *other != hwnd);
            }
            self.registry.destroyed(hwnd);
        }

        fn read<T>(&self, hwnd: Hwnd, read: impl FnOnce(&FakeWindow) -> T) -> Option<T> {
            self.desk().windows.get(&hwnd).map(read)
        }
    }

    impl System for Fake {
        fn windows(&self) -> (Vec<Hwnd>, bool) {
            let desk = self.desk();
            (desk.order.clone(), !desk.incomplete)
        }
        fn foreground(&self) -> Option<Hwnd> {
            self.desk().front
        }
        fn root(&self, window: Hwnd) -> Option<Hwnd> {
            self.read(window, |w| w.root)
        }
        fn exists(&self, window: Hwnd) -> bool {
            self.desk().windows.contains_key(&window)
        }
        fn visible(&self, window: Hwnd) -> bool {
            self.read(window, |w| w.visible).unwrap_or(false)
        }
        fn shadow(&self, window: Hwnd) -> bool {
            self.read(window, |w| w.shadow).unwrap_or(false)
        }
        fn cloaked(&self, window: Hwnd) -> Option<bool> {
            self.read(window, |w| w.cloaked).flatten()
        }
        fn caption(&self, window: Hwnd) -> Option<Vec<u16>> {
            let caption = self.read(window, |w| w.title.clone()).flatten();
            let mut desk = self.desk();
            if let Some((hwnd, left, run)) = desk.after_caption.take() {
                match (hwnd == window, left) {
                    (true, 1) => run(&mut desk),
                    (true, left) => desk.after_caption = Some((hwnd, left - 1, run)),
                    (false, left) => desk.after_caption = Some((hwnd, left, run)),
                }
            }
            caption
        }
        fn owner(&self, window: Hwnd) -> (u32, u32) {
            self.read(window, |w| (w.pid, w.thread)).unwrap_or((0, 0))
        }
        fn open(&self, pid: u32, watch: bool) -> Option<Box<dyn Process>> {
            let mut desk = self.desk();
            let process = desk.processes.get(&pid).filter(|p| !(watch && p.protected)).cloned()?;
            desk.open_handles += 1;
            desk.opened += 1;
            drop(desk);
            Some(Box::new(Handle(process, self.desk.clone())))
        }
        fn process_name(&self, pid: u32) -> Option<String> {
            self.desk().processes.get(&pid)?.name.clone()
        }
        fn application_id(&self, window: Hwnd) -> Option<String> {
            self.read(window, |w| w.application_id.clone()).flatten()
        }
        fn label(&self, application_id: &str) -> Option<String> {
            self.desk().label_calls.push(application_id.to_owned());
            let breaks = self.desk().label_breaks;
            assert!(!breaks, "on purpose");
            if let Some(gate) = &*self.slow.lock().unwrap() {
                let _ = gate.recv();
            }
            self.desk().labels.get(application_id).cloned()
        }
        fn first_label(&self) -> Option<&'static str> {
            self.desk().first_label
        }
        fn same_text(&self, left: &[u16], right: &[u16]) -> bool {
            let fold = |text: &[u16]| String::from_utf16_lossy(text).to_uppercase();
            fold(left) == fold(right)
        }
        fn app_inside(&self, frame: Hwnd) -> Option<Hwnd> {
            let desk = self.desk();
            desk.apps
                .get(&frame)
                .copied()
                .filter(|app| desk.windows.contains_key(app))
        }
        fn inside(&self, window: Hwnd, child: Hwnd) -> bool {
            let parent = self.read(child, |w| w.parent).flatten();
            parent.is_some_and(|parent| parent == window || System::inside(self, window, parent))
        }
    }
}
