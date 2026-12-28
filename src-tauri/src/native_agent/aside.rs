//! Two things belong to the person while a task runs: Esc stops it and the
//! bar takes their clicks. An approved step can borrow one of them. The app
//! answers before the step runs and takes it back on every way out.
use super::input_monitor;
use serde_json::{json, Value};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(1);
const TURN: Duration = Duration::from_millis(15);
const CANCELLED: &str = "Interrupted before the step. No input was sent.";
const HELD: &str = "Vayun could not let go of Esc, its stop key. No input was sent.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Keys,
    Pointer,
}

impl Kind {
    fn event(self) -> &'static str {
        match self {
            Self::Keys => "keys",
            Self::Pointer => "pointer",
        }
    }
}

#[derive(Default)]
struct State {
    asked: Option<(Kind, String)>,
    ready: bool,
}

/// The worker blocks during a step, so the app's answer cannot go through its
/// mailbox. An answer is good for the one request that is open, and never
/// for a later one.
#[derive(Clone, Default)]
pub(super) struct Signal(Arc<(Mutex<State>, Condvar)>);

impl Signal {
    /// True for a command that only answers a request. It is never queued.
    pub(super) fn take(&self, command: &Value) -> bool {
        let kind = match command["type"].as_str() {
            Some("keys_ready") => Kind::Keys,
            Some("pointer_ready") => Kind::Pointer,
            _ => return false,
        };
        let (state, wake) = &*self.0;
        let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
        if state
            .asked
            .as_ref()
            .is_some_and(|(asked, task)| *asked == kind && command["task"].as_str() == Some(task))
        {
            state.ready = true;
            wake.notify_all();
        }
        true
    }

    fn open(&self, request: Option<(Kind, String)>) {
        let mut state = self.0 .0.lock().unwrap_or_else(PoisonError::into_inner);
        *state = State {
            asked: request,
            ready: false,
        };
    }

    fn wait(&self, cancelled: &AtomicBool) -> bool {
        let until = Instant::now() + WAIT;
        let (state, wake) = &*self.0;
        let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if cancelled.load(Ordering::Acquire) || input_monitor::interrupted() {
                return false;
            }
            if state.ready {
                return true;
            }
            let left = until.saturating_duration_since(Instant::now()).min(TURN);
            if left.is_zero() {
                return false;
            }
            state = wake.wait_timeout(state, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

pub(super) struct Aside {
    signal: Signal,
    emit: Rc<dyn Fn(String)>,
}

impl Aside {
    pub(super) fn new(signal: Signal, emit: Rc<dyn Fn(String)>) -> Self {
        Self { signal, emit }
    }

    /// Only for one approved step. Without an answer no Esc is sent, because
    /// it would stop Vayun. A click may go on: Windows is asked what is under
    /// it, and our own bar there refuses it.
    pub(super) fn ask(&self, kind: Kind, task: &str, cancelled: &AtomicBool) -> Result<Held, &'static str> {
        self.signal.open(Some((kind, task.to_owned())));
        // From here on a drop gives it back, even if the wait below fails.
        let held = Held {
            signal: self.signal.clone(),
            emit: self.emit.clone(),
            task: task.to_owned(),
            kind,
        };
        held.tell(true);
        let ready = self.signal.wait(cancelled);
        if cancelled.load(Ordering::Acquire) || input_monitor::interrupted() {
            Err(CANCELLED)
        } else if ready || kind == Kind::Pointer {
            Ok(held)
        } else {
            Err(HELD)
        }
    }
}

pub(super) struct Held {
    signal: Signal,
    emit: Rc<dyn Fn(String)>,
    task: String,
    kind: Kind,
}

impl Held {
    fn tell(&self, active: bool) {
        (self.emit)(json!({"dir":"event","type":self.kind.event(),"task":self.task,"active":active}).to_string());
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.signal.open(None);
        self.tell(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    type Lines = Rc<RefCell<Vec<Value>>>;

    fn app(answer: impl Fn(&Signal, &Value) + 'static) -> (Aside, Lines) {
        let lines: Lines = Rc::default();
        let (signal, seen) = (Signal::default(), lines.clone());
        let ready = signal.clone();
        let emit = move |line: String| {
            let event: Value = serde_json::from_str(&line).unwrap();
            answer(&ready, &event);
            seen.borrow_mut().push(event);
        };
        (Aside::new(signal, Rc::new(emit)), lines)
    }

    fn reply(signal: &Signal, kind: &str, task: &str) {
        assert!(signal.take(&json!({"dir":"command","type":kind,"task":task})));
    }

    #[test]
    fn a_step_runs_only_between_the_answer_and_giving_it_back() {
        for (kind, event, ready) in [
            (Kind::Keys, "keys", "keys_ready"),
            (Kind::Pointer, "pointer", "pointer_ready"),
        ] {
            let (aside, lines) = app(move |signal, line| {
                if line["active"] == true {
                    reply(signal, ready, "t1");
                }
            });
            let held = aside.ask(kind, "t1", &AtomicBool::new(false)).ok().unwrap();
            assert_eq!(lines.borrow().len(), 1);
            drop(held);
            assert_eq!(
                *lines.borrow(),
                [
                    json!({"dir":"event","type":event,"task":"t1","active":true}),
                    json!({"dir":"event","type":event,"task":"t1","active":false}),
                ]
            );
        }
    }

    #[test]
    fn a_wrong_or_missing_answer_refuses_and_still_gives_it_back() {
        for (ready, task) in [("pointer_ready", "t1"), ("keys_ready", "old"), ("", "")] {
            let (aside, lines) = app(move |signal, line| {
                if line["active"] == true && !ready.is_empty() {
                    reply(signal, ready, task);
                }
            });
            let result = aside.ask(Kind::Keys, "t1", &AtomicBool::new(false));
            assert_eq!(result.err(), Some(HELD));
            assert_eq!(lines.borrow().last().unwrap()["active"], false);
        }
        // The desktop checks a click again, so it needs no answer.
        let (aside, lines) = app(|_, _| {});
        let held = aside.ask(Kind::Pointer, "t1", &AtomicBool::new(false)).ok().unwrap();
        assert_eq!(lines.borrow().len(), 1);
        drop(held);
        assert_eq!(lines.borrow().last().unwrap()["active"], false);
    }

    #[test]
    fn an_early_answer_never_serves_a_later_step() {
        let (aside, _) = app(|_, _| {});
        reply(&aside.signal, "keys_ready", "t1");
        assert!(aside.ask(Kind::Keys, "t1", &AtomicBool::new(false)).is_err());
        // Nor does one that comes after the step gave up.
        reply(&aside.signal, "keys_ready", "t1");
        assert!(aside.ask(Kind::Keys, "t1", &AtomicBool::new(false)).is_err());
        for other in ["answer", "stop", "keys"] {
            assert!(!aside.signal.take(&json!({"type":other,"task":"t1"})));
        }
    }

    #[test]
    fn a_stop_ends_the_wait_and_wins_over_a_late_answer() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let (aside, lines) = app(move |signal, line| {
            if line["active"] == true {
                stop.store(true, Ordering::Release);
                reply(signal, "pointer_ready", "t1");
            }
        });
        let start = Instant::now();
        assert_eq!(aside.ask(Kind::Pointer, "t1", &cancelled).err(), Some(CANCELLED));
        assert!(start.elapsed() < WAIT);
        assert_eq!(lines.borrow().len(), 2);
    }

    #[test]
    fn an_answer_from_another_thread_wakes_the_worker() {
        let (aside, _) = app(|signal, line| {
            if line["active"] == true {
                let signal = signal.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(40));
                    reply(&signal, "keys_ready", "t1");
                });
            }
        });
        assert!(aside.ask(Kind::Keys, "t1", &AtomicBool::new(false)).is_ok());
    }
}
