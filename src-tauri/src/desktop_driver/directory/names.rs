// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Windowing/NativeWindowApplication.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! The names the shell shows for application ids. The lookup can block for
//! long on a cold start, so it runs on its own thread and a query waits only
//! for a short time. A late answer serves the next query. Names are kept for
//! this process only.
use super::system::System;
use crate::desktop_driver::{request::Request, wire::Result};
use std::{
    collections::HashMap,
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Arc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// `start`: after this no further lookup begins. `finish`: after this the
/// query goes on without the answer that is still missing.
#[derive(Clone, Copy)]
pub(super) struct Budget {
    start: Duration,
    finish: Duration,
}

pub(super) const QUERY: Budget = Budget {
    start: Duration::from_millis(180),
    finish: Duration::from_secs(1),
};
/// A task that is about to start waits for this list. A name that comes later
/// serves its next query.
pub(super) const START: Budget = Budget {
    start: Duration::from_millis(180),
    finish: Duration::from_millis(180),
};
/// The picker saves the names it shows, so a missing one costs more there.
pub(super) const PICKER: Budget = Budget {
    start: Duration::from_secs(2),
    finish: Duration::from_millis(2500),
};
/// How often a wait looks at the cancel flag.
const STEP: Duration = Duration::from_millis(15);
const LIMIT: usize = 4096;
/// After this time without a question the thread ends. The next question
/// starts another one.
const IDLE: Duration = Duration::from_secs(10);

struct Worker {
    ask: Sender<String>,
    answers: Receiver<(String, Option<String>)>,
    /// What it did not answer yet.
    asked: Option<String>,
    thread: JoinHandle<()>,
}

pub(super) struct Labels {
    system: Arc<dyn System>,
    known: HashMap<String, Option<String>>,
    worker: Option<Worker>,
    idle: Duration,
    broken: bool,
}

/// Keeps the lookup inside the shell's list of applications: with a path
/// separator the id could name any item.
fn usable_id(id: &str) -> bool {
    !id.trim().is_empty()
        && id.encode_utf16().count() <= 128
        && !id.chars().any(|c| matches!(c, '\\' | '/' | ':') || c.is_control())
}

/// The picker refuses the whole list for one name it cannot show.
fn usable_label(label: &str) -> bool {
    !label.trim().is_empty()
        && label.encode_utf16().count() <= 256
        && !label
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

impl Labels {
    /// The first answer of the shell takes the longest. So it is asked for one
    /// now, before anybody waits.
    pub(super) fn new(system: Arc<dyn System>) -> Self {
        let first = system.first_label();
        let mut labels = Self {
            system,
            known: HashMap::new(),
            worker: None,
            idle: IDLE,
            broken: false,
        };
        if let Some(id) = first {
            labels.ask(id);
        }
        labels
    }

    pub(super) fn get(&self, id: &str) -> Option<&str> {
        self.known.get(id)?.as_deref()
    }

    /// Best effort. Only a stopped request is an error. A missing name leaves
    /// the application id, which nobody can tell from a program that is not
    /// there: see `running_at_start`.
    pub(super) fn resolve(&mut self, ids: &[String], budget: Budget, request: &Request) -> Result<()> {
        let begun = Instant::now();
        // An answer that came since the last query. Nobody waits for it here.
        self.settled(begun, request)?;
        let mut asked = false;
        for id in ids.iter().filter(|id| usable_id(id)) {
            if self.known.contains_key(id) {
                continue;
            }
            if self.known.len() >= LIMIT || !self.settled(begun + budget.finish, request)? {
                return Ok(());
            }
            // That lookup may have been for this very name. If it was for
            // another one, its time does not count against the first of ours.
            if self.known.contains_key(id) {
                continue;
            }
            if (asked && begun.elapsed() >= budget.start) || !self.ask(id) {
                return Ok(());
            }
            asked = true;
        }
        if asked {
            self.settled(begun + budget.finish, request)?;
        }
        Ok(())
    }

    /// `false` if nobody is there to be asked.
    fn ask(&mut self, id: &str) -> bool {
        if let Some(worker) = &mut self.worker {
            if worker.ask.send(id.to_owned()).is_ok() {
                worker.asked = Some(id.to_owned());
                return true;
            }
        }
        // One that ended because nobody asked is replaced. After one that
        // broke no other is started.
        self.part();
        if self.broken {
            return false;
        }
        let (ask, questions) = mpsc::channel::<String>();
        let (reply, answers) = mpsc::channel();
        // Before it starts, so that it hears this one in any case.
        let sent = ask.send(id.to_owned());
        let (system, idle) = (self.system.clone(), self.idle);
        let thread = std::thread::Builder::new().name("driver-names".into()).spawn(move || {
            while let Ok(id) = questions.recv_timeout(idle) {
                let label = system.label(&id);
                if reply.send((id, label)).is_err() {
                    break;
                }
            }
        });
        let (Ok(()), Ok(thread)) = (sent, thread) else {
            return false;
        };
        self.worker = Some(Worker {
            ask,
            answers,
            asked: Some(id.to_owned()),
            thread,
        });
        true
    }

    /// Lets go of a thread that has ended, or is about to, and returns what
    /// it was asked and did not answer.
    fn part(&mut self) -> Option<String> {
        let Worker { ask, asked, thread, .. } = self.worker.take()?;
        drop(ask);
        self.broken |= thread.join().is_err();
        asked
    }

    /// `true` when no lookup is running.
    fn settled(&mut self, end: Instant, request: &Request) -> Result<bool> {
        while let Some(worker) = self.worker.as_mut().filter(|worker| worker.asked.is_some()) {
            request.check()?;
            let left = end.saturating_duration_since(Instant::now());
            match worker.answers.recv_timeout(left.min(STEP)) {
                Ok((id, label)) => {
                    worker.asked = None;
                    self.known.insert(id, label.filter(|label| usable_label(label)));
                }
                // It broke, or its pause was over just as it was asked.
                Err(RecvTimeoutError::Disconnected) => {
                    if !self.part().is_some_and(|id| self.ask(&id)) {
                        return Ok(false);
                    }
                }
                Err(RecvTimeoutError::Timeout) if left.is_zero() => return Ok(false),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::{super::system::fake::Fake, *};
    use crate::desktop_driver::{request::fake::Manual, wire::Code};

    fn labels(names: &[(&str, &str)]) -> (Fake, Labels) {
        let fake = Fake::new();
        for (id, name) in names {
            fake.desk().labels.insert((*id).to_owned(), (*name).to_owned());
        }
        let labels = Labels::new(Arc::new(fake.clone()));
        (fake, labels)
    }

    fn ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    #[test]
    fn each_id_is_asked_once_and_a_missing_name_is_remembered_too() {
        let (fake, mut labels) = labels(&[("App.Notes", "Notes"), ("App.Mail", "Mail")]);
        let (request, _) = Manual::new().request(Duration::from_secs(5));
        let all = ids(&["App.Notes", "App.None", "App.Notes", "App.Mail"]);
        for _ in 0..2 {
            labels.resolve(&all, PICKER, &request).unwrap();
        }
        assert_eq!(labels.get("App.Notes"), Some("Notes"));
        assert_eq!(labels.get("App.Mail"), Some("Mail"));
        assert_eq!(labels.get("App.None"), None);
        assert_eq!(fake.desk().label_calls, ["App.Notes", "App.None", "App.Mail"]);
    }

    #[test]
    fn an_id_never_leaves_the_applications_folder() {
        let (fake, mut labels) = labels(&[]);
        let (request, _) = Manual::new().request(Duration::from_secs(5));
        let long = "a".repeat(129);
        let bad = ids(&[
            "",
            " ",
            r"..\x",
            "a/b",
            "::{645ff040-5081-101b-9f08-00aa002f954e}",
            "a\nb",
            &long,
        ]);
        labels.resolve(&bad, PICKER, &request).unwrap();
        assert!(fake.desk().label_calls.is_empty());
    }

    #[test]
    fn a_name_the_picker_would_refuse_counts_as_none() {
        let long = "n".repeat(257);
        let (_, mut labels) = labels(&[("a", " "), ("b", "x\ny"), ("c", &long), ("d", "x\u{2028}")]);
        let (request, _) = Manual::new().request(Duration::from_secs(5));
        let all = ids(&["a", "b", "c", "d"]);
        labels.resolve(&all, PICKER, &request).unwrap();
        assert!(all.iter().all(|id| labels.get(id).is_none()));
        assert_eq!(labels.known.len(), 4);
    }

    #[test]
    fn a_slow_shell_costs_one_budget_and_its_answer_serves_the_next_query() {
        let (fake, mut labels) = labels(&[("App.Notes", "Notes"), ("App.Mail", "Mail")]);
        let (open, gate) = mpsc::channel();
        *fake.slow.lock().unwrap() = Some(gate);
        let (request, cancel) = Manual::new().request(Duration::from_secs(5));
        let short = Budget {
            start: Duration::from_millis(5),
            finish: Duration::from_millis(40),
        };
        let all = ids(&["App.Notes", "App.Mail"]);
        labels.resolve(&all, short, &request).unwrap();
        labels.resolve(&all, short, &request).unwrap();
        assert_eq!(labels.get("App.Notes"), None);
        assert_eq!(fake.desk().label_calls, ["App.Notes"], "one lookup at a time");
        open.send(()).unwrap();
        open.send(()).unwrap();
        labels.resolve(&all, PICKER, &request).unwrap();
        assert_eq!(labels.get("App.Notes"), Some("Notes"));
        assert_eq!(labels.get("App.Mail"), Some("Mail"));
        // A stop is noticed while the shell still blocks.
        cancel.set();
        labels.known.clear();
        let stopped = labels.resolve(&ids(&["App.Notes"]), PICKER, &request);
        assert_eq!(stopped.unwrap_err().code, Code::Cancelled);
        drop(open);
    }

    #[test]
    fn a_name_that_is_known_waits_for_no_other() {
        let (fake, mut labels) = labels(&[("App.Notes", "Notes")]);
        let (request, _) = Manual::new().request(Duration::from_secs(5));
        labels.resolve(&ids(&["App.Notes"]), PICKER, &request).unwrap();
        let (open, gate) = mpsc::channel();
        *fake.slow.lock().unwrap() = Some(gate);
        let short = Budget {
            start: Duration::ZERO,
            finish: Duration::ZERO,
        };
        labels.resolve(&ids(&["App.Mail"]), short, &request).unwrap();
        assert!(labels.worker.as_ref().unwrap().asked.is_some());
        // Longer than any test may take: it hangs if it waits.
        let long = Budget {
            start: Duration::from_secs(900),
            finish: Duration::from_secs(900),
        };
        for known in [&["App.Notes"][..], &[]] {
            labels.resolve(&ids(known), long, &request).unwrap();
        }
        assert!(labels.worker.as_ref().unwrap().asked.is_some());
        drop(open);
    }

    #[test]
    fn the_shell_is_asked_once_before_the_first_query() {
        let (fake, _) = labels(&[("App.Notes", "Notes")]);
        fake.desk().first_label = Some("None.At.All");
        let (open, gate) = mpsc::channel();
        *fake.slow.lock().unwrap() = Some(gate);
        let mut labels = Labels::new(Arc::new(fake.clone()));
        // Its time is not the time of the first name that somebody needs.
        for _ in 0..2 {
            open.send(()).unwrap();
        }
        let late = Budget {
            start: Duration::ZERO,
            ..PICKER
        };
        let (request, _) = Manual::new().request(Duration::from_secs(5));
        let all = ids(&["App.Notes", "App.Mail"]);
        labels.resolve(&all, late, &request).unwrap();
        assert_eq!(labels.get("App.Notes"), Some("Notes"));
        assert_eq!(fake.desk().label_calls, ["None.At.All", "App.Notes"]);
    }

    /// Its pause can be over just as it is asked, before or after the question is on its way.
    #[test]
    fn a_question_to_a_thread_that_just_ends_goes_to_the_next_one() {
        for heard in [false, true] {
            let (fake, mut labels) = labels(&[("App.Notes", "Notes"), ("App.Mail", "Mail")]);
            let (ask, questions) = mpsc::channel::<String>();
            let (reply, answers) = mpsc::channel();
            let (gone, ending) = mpsc::channel();
            let thread = std::thread::spawn(move || {
                if heard {
                    gone.send(()).unwrap();
                    questions.recv().unwrap();
                }
                drop(questions);
                let _ = gone.send(());
                std::thread::sleep(Duration::from_millis(50));
                drop(reply);
            });
            labels.worker = Some(Worker {
                ask,
                answers,
                asked: None,
                thread,
            });
            ending.recv().unwrap();
            let (request, _) = Manual::new().request(Duration::from_secs(5));
            let all = ids(&["App.Notes", "App.Mail"]);
            labels.resolve(&all, PICKER, &request).unwrap();
            assert_eq!(labels.get("App.Notes"), Some("Notes"), "{heard}");
            assert_eq!(labels.get("App.Mail"), Some("Mail"), "{heard}");
            assert_eq!(fake.desk().label_calls, ["App.Notes", "App.Mail"]);
        }
    }

    #[test]
    fn the_thread_ends_when_nobody_asks_and_comes_back_unless_it_broke() {
        let (fake, mut labels) = labels(&[("App.Notes", "Notes"), ("App.Mail", "Mail")]);
        labels.idle = Duration::ZERO;
        let (request, _) = Manual::new().request(Duration::from_secs(5));
        for id in ["App.Notes", "App.Mail"] {
            labels.resolve(&ids(&[id]), PICKER, &request).unwrap();
            assert!(labels.get(id).is_some());
            while !labels.worker.as_ref().unwrap().thread.is_finished() {
                std::thread::yield_now();
            }
        }
        fake.desk().first_label = None;
        fake.desk().label_breaks = true;
        labels.idle = IDLE;
        for _ in 0..3 {
            labels.resolve(&ids(&["App.None"]), PICKER, &request).unwrap();
            assert!(labels.broken && labels.worker.is_none());
        }
    }
}
