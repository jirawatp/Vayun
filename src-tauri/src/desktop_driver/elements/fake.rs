//! A window made of values. A test can change it between any two calls.
use super::tree::{cut, Action, Answer, Checked, Expansion, Facts, Fault, Host, Offers, Text, Tree};
use crate::desktop_driver::directory::system::Hwnd;
use std::sync::{Arc, Mutex, MutexGuard};

pub(super) struct Item {
    pub(super) facts: Facts,
    pub(super) text: Option<String>,
    pub(super) parent: Option<usize>,
    pub(super) gone: bool,
}

type Hook = Box<dyn FnMut(&Fake, &'static str, usize) -> Option<Fault> + Send>;

pub(super) struct Pane {
    /// Place 0 is the window.
    pub(super) items: Vec<Item>,
    pub(super) front: Option<Hwnd>,
    pub(super) protected: Option<bool>,
    pub(super) usable: bool,
    /// Process ids with more rights, or with unknown ones.
    pub(super) higher: Vec<(u32, Option<bool>)>,
    /// Every text that was read and everything that was done, in order.
    pub(super) log: Vec<String>,
    pub(super) calls: usize,
    /// Runs in the middle of every call. It can change or refuse it.
    hook: Option<Hook>,
}

#[derive(Clone)]
pub(super) struct Fake(Arc<Mutex<Pane>>);

/// A place, and the facts as they were when the node was asked for.
#[derive(Clone)]
pub(super) struct Node(usize, Facts);

impl Fake {
    pub(super) fn new(window: Hwnd, pid: u32) -> Self {
        let fake = Self(Arc::new(Mutex::new(Pane {
            items: Vec::new(),
            front: Some(Hwnd(90)),
            protected: Some(false),
            usable: true,
            higher: Vec::new(),
            log: Vec::new(),
            calls: 0,
            hook: None,
        })));
        fake.add(None, "window", "Draft", |item| {
            item.facts.window = Some(window);
            item.facts.pid = pid;
        });
        fake
    }

    pub(super) fn pane(&self) -> MutexGuard<'_, Pane> {
        self.0.lock().unwrap()
    }

    /// Everybody who can still reach this window, threads included.
    pub(super) fn holders(&self) -> usize {
        Arc::strong_count(&self.0)
    }

    /// An enabled element at the end of `parent`.
    pub(super) fn add(
        &self,
        parent: Option<usize>,
        role: &'static str,
        name: &str,
        change: impl FnOnce(&mut Item),
    ) -> usize {
        let mut pane = self.pane();
        let place = pane.items.len();
        let mut item = Item {
            facts: Facts {
                id: vec![42, place as i32],
                pid: pane.items.first().map_or(0, |window| window.facts.pid),
                role,
                name: name.to_owned(),
                framework: "Win32".into(),
                enabled: Some(true),
                password: Some(false),
                offscreen: Some(false),
                rect: Some([10, 20, 30, 40]),
                ..Facts::default()
            },
            text: None,
            parent,
            gone: false,
        };
        change(&mut item);
        pane.items.push(item);
        place
    }

    pub(super) fn button(&self, name: &str) -> usize {
        self.add(Some(0), "button", name, |item| item.facts.offers.invoke = true)
    }

    pub(super) fn field(&self, name: &str, text: &str) -> usize {
        self.add(Some(0), "text_field", name, |item| {
            item.facts.read_only = Some(false);
            item.facts.offers = Offers {
                value: true,
                ..Offers::default()
            };
            item.text = Some(text.to_owned());
        })
    }

    pub(super) fn change(&self, place: usize, change: impl FnOnce(&mut Item)) {
        change(&mut self.pane().items[place]);
    }

    pub(super) fn hook(&self, hook: impl FnMut(&Self, &'static str, usize) -> Option<Fault> + Send + 'static) {
        self.pane().hook = Some(Box::new(hook));
    }

    pub(super) fn log(&self) -> Vec<String> {
        self.pane().log.clone()
    }

    /// One call into the program. The hook runs without the lock.
    fn call(&self, name: &'static str, place: usize) -> Answer<()> {
        self.pane().calls += 1;
        let hook = self.pane().hook.take();
        if let Some(mut hook) = hook {
            let fault = hook(self, name, place);
            self.pane().hook = Some(hook);
            fault.map_or(Ok(()), Err)?;
        }
        match self.pane().items[place].gone {
            true => Err(Fault::Gone),
            false => Ok(()),
        }
    }

    fn node(&self, place: usize) -> Node {
        Node(place, self.pane().items[place].facts.clone())
    }

    fn child(&self, parent: usize, after: Option<usize>) -> Option<Node> {
        let from = after.map_or(0, |after| after + 1);
        let found = {
            let pane = self.pane();
            (from..pane.items.len()).find(|at| pane.items[*at].parent == Some(parent) && !pane.items[*at].gone)
        };
        found.map(|place| self.node(place))
    }
}

impl Tree for Fake {
    type Node = Node;

    fn root(&mut self, _window: Hwnd) -> Answer<Node> {
        self.call("root", 0)?;
        Ok(self.node(0))
    }

    fn first_child(&mut self, node: &Node) -> Answer<Option<Node>> {
        self.call("child", node.0)?;
        Ok(self.child(node.0, None))
    }

    fn next_sibling(&mut self, node: &Node) -> Answer<Option<Node>> {
        self.call("sibling", node.0)?;
        let parent = self.pane().items[node.0].parent;
        Ok(parent.and_then(|parent| self.child(parent, Some(node.0))))
    }

    fn parent(&mut self, node: &Node) -> Answer<Option<Node>> {
        self.call("parent", node.0)?;
        let parent = self.pane().items[node.0].parent;
        Ok(parent.map(|parent| self.node(parent)))
    }

    fn refresh(&mut self, node: &Node) -> Answer<Node> {
        self.call("refresh", node.0)?;
        Ok(self.node(node.0))
    }

    fn facts(&self, node: &Node) -> Facts {
        node.1.clone()
    }

    fn same(&mut self, one: &Node, other: &Node) -> Answer<bool> {
        self.call("same", one.0)?;
        Ok(one.0 == other.0)
    }

    fn text(&mut self, node: &Node, limit: usize) -> Answer<Option<Text>> {
        self.call("text", node.0)?;
        let mut pane = self.pane();
        pane.log.push(format!("text {}", node.0));
        Ok(pane.items[node.0].text.as_ref().map(|text| cut(text, limit)))
    }

    fn act(&mut self, node: &Node, action: Action, value: Option<&str>) -> Answer<()> {
        self.call("act", node.0)?;
        let mut pane = self.pane();
        pane.log.push(format!("{} {}", action.name(), node.0));
        let item = &mut pane.items[node.0];
        match action {
            Action::Toggle => {
                item.facts.checked = Some(match item.facts.checked {
                    Some(Checked::On) => Checked::Off,
                    _ => Checked::On,
                });
            }
            Action::Select => item.facts.selected = Some(true),
            Action::Expand => item.facts.expansion = Some(Expansion::Expanded),
            Action::Collapse => item.facts.expansion = Some(Expansion::Collapsed),
            Action::ScrollIntoView => item.facts.offscreen = Some(false),
            Action::Focus => item.facts.focused = Some(true),
            Action::SetValue => item.text = value.map(str::to_owned),
            Action::Invoke => {}
        }
        Ok(())
    }
}

impl Host for Fake {
    fn protected(&self, _window: Hwnd) -> Option<bool> {
        self.pane().protected
    }

    fn usable(&self, _window: Hwnd) -> bool {
        self.pane().usable
    }

    fn permitted(&self, pid: u32) -> Option<bool> {
        let pane = self.pane();
        let found = pane.higher.iter().find(|(higher, _)| *higher == pid);
        found.map_or(Some(true), |(_, permitted)| *permitted)
    }

    fn foreground(&self) -> Option<Hwnd> {
        self.pane().front
    }

    fn rect(&self, _window: Hwnd) -> Option<[i32; 4]> {
        Some([0, 0, 800, 600])
    }
}
