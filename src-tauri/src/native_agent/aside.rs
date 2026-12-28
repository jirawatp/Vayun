//! Two things belong to the person while a task runs: Esc stops it and the
//! bar takes their clicks. An approved step can borrow one of them. The app
//! answers before the step runs and takes it back on every way out. A run of
//! agreed clicks gets more: the whole overlay steps aside for its time.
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
#[cfg(any(test, all(windows, feature = "native-runtime")))]
const STAYED: &str = "a question is open, another program started the task, or Esc could not be held";
#[cfg(any(test, all(windows, feature = "native-runtime")))]
const SILENT: &str = "it did not answer in 1 s";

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

    fn line(self, task: &str, active: bool) -> String {
        json!({"dir":"event","type":self.event(),"task":task,"active":active}).to_string()
    }
}

#[derive(Default)]
struct State {
    /// The fields that the one right answer has.
    asked: Option<Value>,
    answer: Option<bool>,
}

/// The worker blocks during a step, so the app's answer cannot go through its
/// mailbox. An answer is good for the one request that is open, and never
/// for a later one.
#[derive(Clone, Default)]
pub(super) struct Signal(Arc<(Mutex<State>, Condvar)>);

impl Signal {
    /// True for a command that only answers a request. It is never queued.
    pub(super) fn take(&self, command: &Value) -> bool {
        if !matches!(
            command["type"].as_str(),
            Some("keys_ready" | "pointer_ready" | "hands_ready")
        ) {
            return false;
        }
        let (state, wake) = &*self.0;
        let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
        let same = |asked: &Value| {
            ["type", "task", "agreement"]
                .iter()
                .all(|key| asked[key] == command[key])
        };
        if state.asked.as_ref().is_some_and(same) {
            // Only an agreement can be refused, and only a plain yes counts.
            state.answer = Some(command["type"] != "hands_ready" || command["ok"] == true);
            wake.notify_all();
        }
        true
    }

    fn open(&self, asked: Option<Value>) {
        let mut state = self.0 .0.lock().unwrap_or_else(PoisonError::into_inner);
        *state = State { asked, answer: None };
    }

    fn wait(&self, cancelled: &AtomicBool) -> Option<bool> {
        let until = Instant::now() + WAIT;
        let (state, wake) = &*self.0;
        let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if cancelled.load(Ordering::Acquire) || input_monitor::interrupted() {
                return None;
            }
            if state.answer.is_some() {
                return state.answer;
            }
            let left = until.saturating_duration_since(Instant::now()).min(TURN);
            if left.is_zero() {
                return None;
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
        let expect = json!({"type":format!("{}_ready", kind.event()), "task":task});
        let held = self.borrow(expect, kind.line(task, true), kind.line(task, false));
        let ready = self.signal.wait(cancelled) == Some(true);
        if cancelled.load(Ordering::Acquire) || input_monitor::interrupted() {
            Err(CANCELLED)
        } else if ready || kind == Kind::Pointer {
            Ok(held)
        } else {
            Err(HELD)
        }
    }

    /// The overlay shrinks, lets every click through and holds Esc as the stop
    /// key, for one agreement of at most this many seconds. Without its yes
    /// nothing may be clicked.
    #[cfg(any(test, all(windows, feature = "native-runtime")))]
    pub(super) fn agree(&self, task: &str, seconds: u32, cancelled: &AtomicBool) -> Result<Held, &'static str> {
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|_| "it could not be asked")?;
        let id = format!("area-{:032x}", u128::from_le_bytes(random));
        let end = std::time::SystemTime::now() + Duration::from_secs(seconds.into());
        let until = end
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| "it could not be asked")?;
        let mut busy = json!({"dir":"event","type":"hands","task":task,"state":"busy","agreement":id});
        let free = json!({"dir":"event","type":"hands","task":task,"state":"free","agreement":id});
        busy["until_ms"] = json!(u64::try_from(until.as_millis()).unwrap_or(u64::MAX));
        let expect = json!({"type":"hands_ready", "task":task, "agreement":id});
        let held = self.borrow(expect, busy.to_string(), free.to_string());
        let answer = self.signal.wait(cancelled);
        if cancelled.load(Ordering::Acquire) || input_monitor::interrupted() {
            return Err("the task was interrupted");
        }
        match answer {
            Some(true) => Ok(held),
            Some(false) => Err(STAYED),
            None => Err(SILENT),
        }
    }

    /// From here on a drop gives it back, even if the wait for it fails.
    fn borrow(&self, expect: Value, line: String, back: String) -> Held {
        self.signal.open(Some(expect));
        (self.emit)(line);
        Held {
            signal: self.signal.clone(),
            emit: self.emit.clone(),
            back,
        }
    }
}

pub(super) struct Held {
    signal: Signal,
    emit: Rc<dyn Fn(String)>,
    back: String,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.signal.open(None);
        (self.emit)(std::mem::take(&mut self.back));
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
    fn a_run_of_clicks_needs_the_overlays_own_yes_to_this_agreement() {
        let yes = |signal: &Signal, line: &Value| {
            if line["state"] == "busy" {
                let mut answer = json!({"dir":"command","type":"hands_ready","task":"t1",
                    "agreement":line["agreement"],"ok":true});
                for (key, wrong) in [("agreement", json!("other")), ("task", json!("t2"))] {
                    let right = std::mem::replace(&mut answer[key], wrong);
                    assert!(signal.take(&answer));
                    assert_eq!(signal.0 .0.lock().unwrap().answer, None);
                    answer[key] = right;
                }
                assert!(signal.take(&answer));
            }
        };
        let (aside, lines) = app(yes);
        let held = aside.agree("t1", 30, &AtomicBool::new(false)).ok().unwrap();
        let busy = lines.borrow()[0].clone();
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() as u64;
        assert!((now + 28_000..=now + 30_000).contains(&busy["until_ms"].as_u64().unwrap()));
        assert_eq!(lines.borrow().len(), 1);
        drop(held);
        let free = json!({"dir":"event","type":"hands","task":"t1","state":"free","agreement":busy["agreement"]});
        assert_eq!(lines.borrow()[1..], [free]);
        // A second one never has the same name.
        drop(aside.agree("t1", 30, &AtomicBool::new(false)));
        assert_ne!(lines.borrow()[2]["agreement"], busy["agreement"]);

        // A no, or nothing at all, and the overlay is always told that it is over.
        for (ok, why) in [(json!(false), STAYED), (json!("true"), STAYED), (Value::Null, SILENT)] {
            let (aside, lines) = app(move |signal, line| {
                if line["state"] == "busy" && !ok.is_null() {
                    signal.take(&json!({"dir":"command","type":"hands_ready","task":"t1",
                        "agreement":line["agreement"],"ok":ok}));
                }
            });
            assert_eq!(aside.agree("t1", 30, &AtomicBool::new(false)).err(), Some(why));
            assert_eq!(lines.borrow().last().unwrap()["state"], "free");
        }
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
