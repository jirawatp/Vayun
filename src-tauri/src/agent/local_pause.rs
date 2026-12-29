//! The native tray is the only place that can open local pause listening.
//! A normal page/remote command can always turn it off. It takes the voice
//! slot, so it and Cloud voice never have the microphone together.
use super::{Agent, Ordering, Running, Worker};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const UNAVAILABLE: &str =
    "Local pause words work for a running foreground task of a local model, while Cloud voice is off.";
const CHANGED: &str = "The task changed. The microphone was not opened.";
const FAILED: &str = "Could not start the local voice worker.";

#[derive(PartialEq, Eq)]
struct Owner {
    worker: u64,
    turn: u64,
    task: String,
}

/// The folder of the speech files, for a worker that may be listened for.
fn local(running: &Running) -> Option<PathBuf> {
    let Worker::UiLocal(config) = &running.worker else {
        return None;
    };
    (running.is_up()
        && !running.worker.local_dry()
        && crate::native_agent::follow_up_model(&crate::native_agent::without_tools(config)).is_some())
    .then(|| config.cwd.clone())
}

impl Agent {
    /// Same lock order as dispatch. Hold neither lock during the prompt.
    fn with_local<T>(&self, f: impl FnOnce(Owner, PathBuf) -> T) -> Option<T> {
        let admission = self.admission.try_lock().ok()?;
        let running = self.running.try_lock().ok()?;
        let folder = local(running.as_ref()?)?;
        if !admission.local_overlay
            || admission.local_dry
            || admission.drive
            || admission.stop_sent
            || self.stale.load(Ordering::SeqCst)
            || self.duplex.requested_or_active()
            || !self.tracker.try_lock().ok()?.is_busy()
        {
            return None;
        }
        let owner = Owner {
            worker: self.generation.load(Ordering::SeqCst),
            turn: admission.local_turn,
            task: admission.task.clone()?,
        };
        Some(f(owner, folder))
    }

    pub(crate) fn toggle_local_pause(&self, confirm: impl FnOnce() -> bool) -> Result<(), &'static str> {
        // Device off is immediate and never asks for a second confirmation.
        if self.end_words() {
            return Ok(());
        }
        let owner = self.with_local(|owner, _| owner).ok_or(UNAVAILABLE)?;
        let start = Instant::now();
        if !confirm() {
            return Ok(());
        }
        let begun = self.with_local(|now, folder| {
            if owner != now || start.elapsed() >= Duration::from_secs(20) {
                return None;
            }
            self.duplex.request();
            // Taken before the locks go: a task that starts now waits here,
            // and the words are for this one only.
            Some((self.voice_slot(), folder))
        });
        let (slot, folder) = begun.flatten().ok_or(CHANGED)?;
        self.begin_words(slot, folder, owner.task).map_err(|_| FAILED)
    }
}

#[cfg(test)]
mod tests {
    use super::super::voice_slot::Opened;
    use super::*;
    use crate::agent::{Admission, AgentBackend, Invocation};
    use serde_json::Value;
    use std::sync::{mpsc, Arc, Mutex};

    const PAGE_ON: &str = r#"{"dir":"command","type":"set_live_voice","on":true}"#;

    struct Lines(mpsc::Sender<String>);
    impl AgentBackend for Lines {
        fn send(&mut self, line: &str) -> std::io::Result<()> {
            self.0
                .send(line.to_owned())
                .map_err(|_| std::io::ErrorKind::BrokenPipe.into())
        }
    }

    struct Bench {
        agent: Agent,
        /// What the task's worker is told.
        task: mpsc::Receiver<String>,
        /// What the listener is told, each with the task it listens for.
        words: mpsc::Receiver<String>,
        events: mpsc::Receiver<Value>,
    }

    fn synthetic() -> Bench {
        let (tx, events) = mpsc::channel();
        let sink = move |line: String| drop(tx.send(serde_json::from_str(&line).unwrap()));
        let mut agent = Agent::new(Arc::new(sink));
        let (sender, words) = mpsc::channel();
        let sender = Mutex::new(sender);
        agent.voice.open = Box::new(|_, _, _, _| panic!("the tray opens no connection"));
        agent.voice.words = Box::new(move |folder, task, _, _| {
            assert_eq!(folder, PathBuf::from("speech"));
            let sender = sender.lock().unwrap().clone();
            sender.send(task).unwrap();
            Ok(Opened {
                backend: Box::new(Lines(sender)),
                controls_tasks: true,
                feed: None,
            })
        });
        let (sender, task) = mpsc::channel();
        *agent.running.lock().unwrap() = Some(Running {
            backend: Box::new(Lines(sender)),
            worker: Worker::UiLocal(Invocation {
                program: Default::default(),
                cwd: "speech".into(),
                // As the bar starts it, with the local tools.
                args: ["--native-agent", "--local-visual", crate::native_agent::hosted::TOOLS]
                    .map(String::from)
                    .into(),
                env: vec![
                    ("VAYUN_PROVIDER".into(), "ollama".into()),
                    ("VAYUN_MODEL".into(), "example".into()),
                ],
            }),
            alive: Arc::new(true.into()),
            #[cfg(not(windows))]
            listens: false,
        });
        *agent.admission.lock().unwrap() = Admission {
            local_overlay: true,
            task: Some("test".into()),
            local_turn: 1,
            ..Default::default()
        };
        agent
            .tracker
            .lock()
            .unwrap()
            .sent(r#"{"dir":"command","type":"start","task":"test"}"#);
        Bench {
            agent,
            task,
            words,
            events,
        }
    }

    impl Bench {
        fn listens(&self) {
            self.agent.toggle_local_pause(|| true).unwrap();
            assert_eq!(self.words.try_recv().unwrap(), "test");
            assert_eq!(self.words.try_recv().unwrap(), PAGE_ON);
            assert!(self.agent.duplex.requested_or_active());
        }

        /// The page was told once, and the microphone may not open any more.
        fn is_off(&self, reason: &str) {
            let off = self.events.try_recv().unwrap();
            assert_eq!((&off["type"], &off["on"]), (&"live_voice".into(), &false.into()));
            assert!(off["reason"].as_str().unwrap().contains(reason), "{off}");
            assert!(self.events.try_recv().is_err() && self.words.try_recv().is_err());
            assert!(!self.agent.duplex.requested_or_active());
            assert!(
                self.agent.is_busy() && self.task.try_recv().is_err(),
                "the task goes on"
            );
        }
    }

    #[test]
    fn one_permission_is_for_one_turn_and_never_restarts_a_worker() {
        let bench = synthetic();
        let agent = &bench.agent;
        agent.toggle_local_pause(|| false).unwrap();
        assert!(bench.words.try_recv().is_err());
        assert!(agent
            .toggle_local_pause(|| {
                agent.admission.lock().unwrap().local_turn += 1;
                true
            })
            .is_err());
        assert!(bench.words.try_recv().is_err());
        assert!(!agent.duplex.requested_or_active());
        bench.listens();
        assert!(!agent.voiced(), "pause words say no request");
        agent.toggle_local_pause(|| panic!("off requires no consent")).unwrap();
        bench.is_off("Local pause");
        // Also once the task it was for is over.
        bench.listens();
        agent
            .tracker
            .lock()
            .unwrap()
            .received(r#"{"type":"done","task":"test"}"#);
        agent.toggle_local_pause(|| panic!("off requires no consent")).unwrap();
        assert_eq!(bench.events.try_recv().unwrap()["on"], false);
        assert_eq!(agent.toggle_local_pause(|| panic!("no task")), Err(UNAVAILABLE));
    }

    #[test]
    fn web_or_remote_open_cannot_use_the_local_tray_route() {
        let bench = synthetic();
        let agent = &bench.agent;
        agent.duplex.request();
        agent.send(PAGE_ON);
        bench.is_off("current task");
        agent.duplex.request();
        agent.send_remote(PAGE_ON);
        bench.is_off("current task");
        // Nor does it leave the microphone with the one that listens now.
        for remote in [false, true] {
            bench.listens();
            if remote {
                agent.send_remote(PAGE_ON);
            } else {
                agent.send(PAGE_ON);
            }
            bench.is_off("current task");
        }
        agent.admission.lock().unwrap().local_overlay = false;
        assert!(agent.toggle_local_pause(|| panic!("wrong origin")).is_err());
        assert!(bench.words.try_recv().is_err());
    }

    #[test]
    fn it_never_shares_the_microphone_with_cloud_voice() {
        let bench = synthetic();
        // A click on the switch that has not arrived yet, and one that comes
        // while the person reads the question.
        bench.agent.duplex.request();
        assert_eq!(
            bench.agent.toggle_local_pause(|| panic!("nothing to ask")),
            Err(UNAVAILABLE)
        );
        bench.agent.duplex.stop();
        let late = bench.agent.toggle_local_pause(|| {
            bench.agent.duplex.request();
            true
        });
        assert_eq!(late, Err(CHANGED));
        assert!(bench.words.try_recv().is_err() && bench.events.try_recv().is_err());
    }

    #[test]
    fn a_change_of_the_voice_settings_ends_it_and_says_so() {
        let bench = synthetic();
        bench.listens();
        bench.agent.cancel_realtime_voice();
        bench.is_off("Local pause");
        // One that cannot be told of Private mode does not go on either.
        let Bench { agent, words, .. } = &bench;
        bench.listens();
        agent
            .tell_if_running(r#"{"dir":"command","type":"private_mode","on":true}"#)
            .unwrap();
        assert!(words.try_recv().unwrap().contains("private_mode"));
        assert!(bench.task.try_recv().unwrap().contains("private_mode"));
    }

    // The default opener with no speech files, as in a checkout.
    #[test]
    fn without_the_speech_files_the_microphone_stays_closed() {
        let mut bench = synthetic();
        bench.agent.voice.words = super::super::voice_slot::Slot::default().words;
        bench.agent.toggle_local_pause(|| true).unwrap();
        let off = bench.events.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(off["on"], false);
        assert!(!bench.agent.duplex.requested_or_active() && bench.agent.is_busy());
    }
}
