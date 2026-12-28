//! The native tray is the only place that can open local pause listening.
//! A normal page/remote command can always turn it off.
use super::{Agent, Ordering, Running, Worker};
use std::time::{Duration, Instant};

const ON: &str = r#"{"dir":"command","type":"set_live_voice","on":true}"#;
const OFF: &str = r#"{"dir":"command","type":"set_live_voice","on":false,"why":"switch"}"#;
const UNAVAILABLE: &str =
    "Wait for a confirmation on a local foreground task. Local pause words are unavailable for other tasks.";
const CHANGED: &str = "The task changed. The microphone was not opened.";
const FAILED: &str = "Could not reach the local voice worker.";

#[derive(PartialEq, Eq)]
struct Owner {
    worker: u64,
    turn: u64,
    task: String,
}

fn local(running: &Running) -> bool {
    let Worker::UiLocal(config) = &running.worker else {
        return false;
    };
    running.is_up()
        && !running.listens
        && !running.worker.local_dry()
        && crate::native_agent::follow_up_model(&super::profile(config)).is_some()
}

impl Agent {
    /// Same lock order as dispatch. Hold neither lock during the prompt.
    fn with_local<T>(&self, f: impl FnOnce(Owner, &mut Running) -> T) -> Option<T> {
        let admission = self.admission.try_lock().ok()?;
        let mut running = self.running.try_lock().ok()?;
        let active = running.as_mut().filter(|r| local(r))?;
        if !admission.local_overlay
            || admission.local_dry
            || admission.drive
            || admission.stop_sent
            || self.stale.load(Ordering::SeqCst)
            || (self.duplex.requested_or_active() && !self.pause_words.load(Ordering::SeqCst))
            || !self.tracker.try_lock().ok()?.is_busy()
        {
            return None;
        }
        let owner = Owner {
            worker: self.generation.load(Ordering::SeqCst),
            turn: admission.local_turn,
            task: admission.task.clone()?,
        };
        Some(f(owner, active))
    }

    pub(crate) fn toggle_local_pause(&self, confirm: impl FnOnce() -> bool) -> Result<(), &'static str> {
        let owner = self
            .with_local(|owner, active| -> Result<Option<Owner>, &'static str> {
                if self.duplex.stop() {
                    self.pause_words.store(false, Ordering::SeqCst);
                    // Device off is immediate and never asks for a second confirmation.
                    active.backend.send(OFF).map_err(|_| FAILED)?;
                    Ok(None)
                } else {
                    Ok(Some(owner))
                }
            })
            .ok_or(UNAVAILABLE)??;
        let Some(owner) = owner else { return Ok(()) };
        let start = Instant::now();
        if !confirm() {
            return Ok(());
        }
        self.with_local(|now, active| {
            if owner != now || start.elapsed() >= Duration::from_secs(20) || self.duplex.requested_or_active() {
                return Err(CHANGED);
            }
            // No worker discovery or restart. Send the fixed command to this
            // exact native owner only. Never mark it as a cloud voice worker.
            self.pause_words.store(true, Ordering::SeqCst);
            self.duplex.request();
            active.backend.send(ON).map_err(|_| {
                self.duplex.stop();
                self.pause_words.store(false, Ordering::SeqCst);
                FAILED
            })
        })
        .ok_or(CHANGED)?
    }

    /// send_command may have set Duplex's pending flag before admission.
    /// A page request is never the native tray's proof of physical input.
    pub(super) fn reject_page_voice(&self) -> bool {
        let mut running = self.running.lock().unwrap();
        let Some(active) = running.as_mut().filter(|r| matches!(r.worker, Worker::UiLocal(_))) else {
            return false;
        };
        self.duplex.stop();
        self.pause_words.store(false, Ordering::SeqCst);
        active.backend.send(OFF).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{Admission, AgentBackend, Invocation};
    use std::sync::{mpsc, Arc};

    struct Lines(mpsc::Sender<String>);
    impl AgentBackend for Lines {
        fn send(&mut self, line: &str) -> std::io::Result<()> {
            self.0
                .send(line.to_owned())
                .map_err(|_| std::io::ErrorKind::BrokenPipe.into())
        }
    }

    fn synthetic() -> (Agent, mpsc::Receiver<String>) {
        let agent = Agent::new(|| panic!("must not spawn"), Arc::new(|_| panic!("no device events")));
        let (sender, receiver) = mpsc::channel();
        *agent.running.lock().unwrap() = Some(Running {
            backend: Box::new(Lines(sender)),
            worker: Worker::UiLocal(Invocation {
                program: Default::default(),
                cwd: Default::default(),
                args: vec!["--native-agent".into(), "--local-visual".into()],
                env: vec![
                    ("VAYUN_PROVIDER".into(), "ollama".into()),
                    ("VAYUN_MODEL".into(), "example".into()),
                ],
            }),
            alive: Arc::new(true.into()),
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
        (agent, receiver)
    }

    #[test]
    fn one_permission_is_for_one_turn_and_never_restarts_a_worker() {
        let (agent, rx) = synthetic();
        agent.toggle_local_pause(|| false).unwrap();
        assert!(rx.try_recv().is_err());
        assert!(agent
            .toggle_local_pause(|| {
                agent.admission.lock().unwrap().local_turn += 1;
                true
            })
            .is_err());
        assert!(rx.try_recv().is_err());
        assert!(!agent.duplex.requested_or_active());
        agent.toggle_local_pause(|| true).unwrap();
        assert_eq!(rx.try_recv().unwrap(), ON);
        assert!(agent.duplex.requested_or_active());
        agent.toggle_local_pause(|| panic!("off requires no consent")).unwrap();
        assert_eq!(rx.try_recv().unwrap(), OFF);
        assert!(!agent.duplex.requested_or_active());
    }

    #[test]
    fn web_or_remote_open_cannot_use_the_local_tray_route() {
        let (agent, rx) = synthetic();
        agent.duplex.request();
        agent.send(ON);
        assert_eq!(rx.try_recv().unwrap(), OFF);
        assert!(!agent.duplex.requested_or_active());
        agent.duplex.request();
        agent.send_remote(ON);
        assert_eq!(rx.try_recv().unwrap(), OFF);
        assert!(!agent.duplex.requested_or_active());
        agent.admission.lock().unwrap().local_overlay = false;
        assert!(agent.toggle_local_pause(|| panic!("wrong origin")).is_err());
        assert!(rx.try_recv().is_err());
    }
}
