//! The step of a Background task that takes the front: its one window comes
//! forward, and the person gets the front back at the end. The rules for that
//! are those of `give_back` in bridge/openskydive_bridge/authorizer.py.
#[cfg(any(windows, test))]
use super::activate::{Screen, Window};
use super::{Desktop, Result};
use std::sync::{atomic::AtomicBool, Arc};

/// The task's window in front, and the one that the person used before it.
#[cfg_attr(test, derive(Clone, Debug, PartialEq, Eq))]
pub(in crate::native_agent) struct Front {
    #[cfg(any(windows, test))]
    agent: Window,
    #[cfg(any(windows, test))]
    person: Option<Window>,
}

impl Front {
    /// Whether there is a window of the person to bring back.
    pub(in crate::native_agent) fn returns(&self) -> bool {
        #[cfg(any(windows, test))]
        return self.person.is_some();
        #[cfg(not(any(windows, test)))]
        false
    }
}

/// What Windows says of the front. Vayun's own bar never counts there.
#[cfg(any(windows, test))]
trait Look: Screen {
    /// The window with the focus, or the one its dialog belongs to, and its process.
    fn focus(&self) -> Option<(usize, u32)>;
    fn own(&self, pid: u32) -> bool;
    /// Front-most first, without those of this process.
    fn windows(&self) -> Vec<Window>;
    /// It stays above others, so being on top says nothing about its use.
    fn floats(&self, hwnd: usize) -> bool;
    fn minimized(&self, hwnd: usize) -> bool;
}

/// The front-most window behind Vayun's bar that is not just pinned on top.
#[cfg(any(windows, test))]
fn behind_the_bar(look: &impl Look) -> Option<Window> {
    look.windows()
        .into_iter()
        .find(|window| !look.floats(window.hwnd) && !look.minimized(window.hwnd))
}

/// The window the person works in. None if it is no ordinary one, like the taskbar.
#[cfg(any(windows, test))]
fn used(look: &impl Look) -> Option<Window> {
    match look.focus() {
        Some((hwnd, pid)) if !look.own(pid) => look.windows().into_iter().find(|window| window.hwnd == hwnd),
        _ => behind_the_bar(look),
    }
}

/// Whether a window belongs to the task's app. A dialog of its own does. One
/// process shows every Store app, and one the desktop and all folders: of
/// those only the very same window counts.
#[cfg(any(windows, test))]
fn ours(agent: &Window, hwnd: usize, pid: u32) -> bool {
    let shared = ["applicationframehost", "explorer"].contains(&agent.program.to_lowercase().as_str());
    pid == agent.pid && (!shared || hwnd == agent.hwnd)
}

/// Whether the task's app is still the one in front.
#[cfg(any(windows, test))]
fn still(look: &impl Look, agent: &Window) -> bool {
    match look.focus() {
        Some((hwnd, pid)) if !look.own(pid) => ours(agent, hwnd, pid),
        _ => {
            behind_the_bar(look).is_some_and(|window| ours(agent, window.hwnd, window.pid))
                || (look.floats(agent.hwnd) && look.unchanged(agent) && !look.minimized(agent.hwnd))
        }
    }
}

/// One polite try. Never for a window that is gone, hangs or was minimized,
/// and never once the person has gone to another window. Says whether it asked:
/// Windows changes the front a moment later, or not at all.
#[cfg(any(windows, test))]
fn give_back(look: &impl Look, front: &Front) -> bool {
    let Some(person) = &front.person else { return false };
    if !still(look, &front.agent) || !look.unchanged(person) || look.hung(person.hwnd) || look.minimized(person.hwnd) {
        return false;
    }
    look.raise(person.hwnd, false);
    true
}

impl Desktop {
    /// Brings the window of this task's last background read forward, and no
    /// other one. `app` is the name that the question showed, which must be the
    /// one it was read by. Nothing is clicked or typed.
    pub(in crate::native_agent) fn step_forward(&mut self, app: &str, cancelled: &Arc<AtomicBool>) -> Result<Front> {
        // What the person still types would land in the window that comes forward.
        #[cfg(any(windows, test))]
        super::super::input_monitor::settle(cancelled)?;
        #[cfg(test)]
        if let Some(script) = &mut self.script {
            return script.forward();
        }
        self.come_forward(app, cancelled)
    }

    /// Whether the app that came forward is still in front.
    pub(in crate::native_agent) fn keeps_front(&self, front: &Front) -> bool {
        #[cfg(test)]
        if let Some(script) = &self.script {
            return !script.away;
        }
        in_front(front)
    }

    /// Whether what was just read in front belongs to the app that came forward.
    pub(in crate::native_agent) fn read_of(&self, front: &Front) -> bool {
        #[cfg(test)]
        if self.script.is_some() {
            return true;
        }
        #[cfg(windows)]
        {
            self.seen.as_ref().is_some_and(|seen| {
                let (hwnd, pid) = seen.window.identity();
                ours(&front.agent, hwnd, pid)
            })
        }
        #[cfg(not(windows))]
        {
            let _ = front;
            false
        }
    }

    /// Asks Windows once to show the person's own window again. False if there
    /// was a reason not to ask.
    pub(in crate::native_agent) fn give_back(&mut self, front: &Front) -> bool {
        #[cfg(test)]
        if let Some(script) = &mut self.script {
            script.calls.push("give back".into());
            return true;
        }
        back(front)
    }
}

#[cfg(windows)]
mod system {
    use super::super::{
        activate::{self, Live},
        check_cancel, reach,
    };
    use super::*;
    use windows_sys::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{
            GetAncestor, GetForegroundWindow, GetWindowLongPtrW, GetWindowThreadProcessId, IsIconic, GA_ROOTOWNER,
            GWL_EXSTYLE, WS_EX_TOPMOST,
        },
    };

    const UNREAD: &str = "Read the window in the background first. No input was sent.";
    const GONE: &str = "The window of this task is gone. No input was sent.";

    impl Look for Live {
        fn focus(&self) -> Option<(usize, u32)> {
            let mut pid = 0;
            // SAFETY: these read borrowed window identifiers. The process
            // identifier goes to a local of the right type.
            unsafe {
                let owner = GetAncestor(GetForegroundWindow(), GA_ROOTOWNER);
                (!owner.is_null() && GetWindowThreadProcessId(owner, &mut pid) != 0).then_some((owner as usize, pid))
            }
        }

        fn own(&self, pid: u32) -> bool {
            pid == std::process::id()
        }

        fn windows(&self) -> Vec<Window> {
            activate::windows()
        }

        fn floats(&self, hwnd: usize) -> bool {
            // SAFETY: a value-only query. A stale handle gives zero.
            let style = unsafe { GetWindowLongPtrW(hwnd as HWND, GWL_EXSTYLE) };
            style & WS_EX_TOPMOST as isize != 0
        }

        fn minimized(&self, hwnd: usize) -> bool {
            // SAFETY: a value-only query.
            unsafe { IsIconic(hwnd as HWND) != 0 }
        }
    }

    impl Desktop {
        pub(super) fn come_forward(&mut self, app: &str, cancelled: &Arc<AtomicBool>) -> Result<Front> {
            self.invalidate();
            check_cancel(cancelled)?;
            let pin = self.background_pin.as_deref_mut().filter(|pin| pin.origin().1 == app);
            let pin = pin.ok_or(UNREAD)?;
            let window = pin.identity();
            let agent = activate::windows()
                .into_iter()
                .find(|found| (found.hwnd, found.pid) == window && pin.same_app())
                .ok_or(GONE)?;
            let person = used(&Live).filter(|window| !ours(&agent, window.hwnd, window.pid));
            // Input there can change its title and size.
            pin.may_change();
            let came = reach::forward(&agent, cancelled);
            // Cut off a moment too late, it is in front all the same.
            if !still(&Live, &agent) {
                came?;
                return Err(GONE);
            }
            Ok(Front { agent, person })
        }
    }

    pub(super) fn in_front(front: &Front) -> bool {
        still(&Live, &front.agent)
    }

    pub(super) fn back(front: &Front) -> bool {
        give_back(&Live, front)
    }
}

#[cfg(windows)]
use system::{back, in_front};

#[cfg(not(windows))]
impl Desktop {
    fn come_forward(&mut self, _: &str, _: &Arc<AtomicBool>) -> Result<Front> {
        Err("Bringing a window forward requires Windows.")
    }
}

#[cfg(not(windows))]
fn in_front(_: &Front) -> bool {
    false
}

#[cfg(not(windows))]
fn back(_: &Front) -> bool {
    false
}

#[cfg(test)]
impl super::Script {
    fn forward(&mut self) -> Result<Front> {
        self.calls.push("take over".into());
        self.away = false;
        self.forward.pop_front().unwrap_or(Ok(()))?;
        let window = |hwnd: usize, program: &str| Window {
            hwnd,
            pid: hwnd as u32,
            title: program.into(),
            program: program.into(),
        };
        Ok(Front {
            agent: window(1, "notes"),
            person: Some(window(2, "mail")),
        })
    }
}

#[cfg(test)]
mod tests;
