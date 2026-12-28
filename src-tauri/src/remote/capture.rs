//! Revocation only. This socket cannot authorize a capture or stop another task.
use super::{Arc, AtomicBool, Ordering, Reply, Value};

pub(super) const HELLO: &str = r#"{"type":"hello","cancel_capture":true}"#;

pub(super) struct Lease {
    task: String,
    step: String,
    revoked: Arc<AtomicBool>,
}

#[derive(Default)]
pub(super) struct Slot {
    current: Option<Arc<Lease>>,
    closed: bool,
}

impl Slot {
    fn revoke(&mut self) {
        if let Some(lease) = self.current.take() {
            lease.revoked.store(true, Ordering::Release);
        }
    }

    pub(super) fn close(&mut self) {
        self.closed = true;
        self.revoke();
    }

    pub(super) fn cancel(&mut self, message: &Value) {
        if message.as_object().is_some_and(|o| o.len() == 3)
            && self.current.as_ref().is_some_and(|lease| {
                message["task"].as_str() == Some(lease.task.as_str())
                    && message["id"].as_str() == Some(lease.step.as_str())
            })
        {
            self.revoke();
        }
    }

    pub(super) fn step(&mut self, task: &str, step: &str, cancellable: bool) -> Option<Arc<Lease>> {
        self.revoke();
        // A legacy client has no way to revoke a burst. Keep its ordinary single read.
        if !cancellable {
            return None;
        }
        let lease = Arc::new(Lease {
            task: task.into(),
            step: step.into(),
            revoked: Arc::new(AtomicBool::new(self.closed)),
        });
        if !self.closed {
            self.current = Some(lease.clone());
        }
        Some(lease)
    }
}

impl Reply {
    /// Pin the exact request, even when the socket closes before the queued
    /// approval runs or another request reuses the same pair of identifiers.
    pub(crate) fn capture_lease(&self, task: &str, step: &str) -> Option<Arc<AtomicBool>> {
        let lease = self.2.as_ref()?;
        (lease.task == task && lease.step == step).then(|| lease.revoked.clone())
    }
}

#[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
mod tests {
    use super::super::RemoteHub;
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpStream;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    const FIXTURE: &str = include_str!("../../../protocol/mcp-frame.jsonl");
    const WAIT: Duration = Duration::from_secs(5);

    fn login(hub: &RemoteHub, hello: &str) -> TcpStream {
        let mut socket = TcpStream::connect(("127.0.0.1", hub.port())).unwrap();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        writeln!(socket, r#"{{"token":"test"}}"#).unwrap();
        let mut line = String::new();
        BufReader::new(&socket).read_line(&mut line).unwrap();
        assert_eq!(line.trim(), hello);
        socket
    }

    #[test]
    fn only_the_owning_connection_can_revoke_its_exact_read() {
        let (tx, rx) = mpsc::channel();
        let hub = RemoteHub::start_with_capture("test".into(), true, move |_, reply| tx.send(reply).unwrap()).unwrap();
        let mut lines = FIXTURE.lines();
        assert_eq!(lines.next(), Some(HELLO));
        let step = lines.next().unwrap();
        let cancel = lines.next().unwrap();
        let mut a = login(&hub, HELLO);
        let mut b = login(&hub, HELLO);
        let request = |socket: &mut TcpStream| {
            writeln!(socket, "{step}").unwrap();
            rx.recv_timeout(WAIT).unwrap()
        };
        let first = request(&mut a);
        let lease = first.capture_lease("t6", "s1").unwrap();
        assert!(first.capture_lease("other", "s1").is_none());
        assert!(first.capture_lease("t6", "other").is_none());
        let second = request(&mut b).capture_lease("t6", "s1").unwrap();
        writeln!(a, "{}", cancel.replace("t6", "t7")).unwrap();
        writeln!(a, "{}", cancel.replace("s1", "s2")).unwrap();
        // A status-independent marker on each ordered socket confirms processing.
        let barrier = |socket: &mut TcpStream| {
            writeln!(socket, r#"{{"type":"set_mode","mode":"dry"}}"#).unwrap();
            let marker = rx.recv_timeout(WAIT).unwrap();
            assert!(marker.capture_lease("t6", "s1").is_none());
        };
        barrier(&mut a);
        writeln!(b, "{cancel}").unwrap();
        barrier(&mut b);
        assert!(second.load(Ordering::Acquire));
        assert!(!lease.load(Ordering::Acquire));

        let replacement = request(&mut a).capture_lease("t6", "s1").unwrap();
        assert!(first.capture_lease("t6", "s1").unwrap().load(Ordering::Acquire));
        assert!(!replacement.load(Ordering::Acquire));
        drop(a);
        let until = Instant::now() + WAIT;
        while !replacement.load(Ordering::Acquire) {
            assert!(Instant::now() < until, "EOF did not revoke the outstanding capture");
            std::thread::sleep(Duration::from_millis(5));
        }
        let closing = request(&mut b).capture_lease("t6", "s1").unwrap();
        drop(hub);
        assert!(closing.load(Ordering::Acquire));
    }

    #[test]
    fn both_sides_have_to_opt_in_for_a_cancellable_capture() {
        let step = FIXTURE.lines().nth(1).unwrap();
        for enabled in [false, true] {
            let (tx, rx) = mpsc::channel();
            let hub =
                RemoteHub::start_with_capture("test".into(), enabled, move |_, reply| tx.send(reply).unwrap()).unwrap();
            let mut socket = login(&hub, if enabled { HELLO } else { super::super::HELLO });
            writeln!(socket, "{step}").unwrap();
            let first = rx.recv_timeout(WAIT).unwrap().capture_lease("t6", "s1");
            assert_eq!(first.is_some(), enabled);
            let mut legacy: Value = serde_json::from_str(step).unwrap();
            legacy.as_object_mut().unwrap().remove("cancel_capture");
            writeln!(socket, "{legacy}").unwrap();
            assert!(rx.recv_timeout(WAIT).unwrap().capture_lease("t6", "s1").is_none());
            if let Some(old) = first {
                assert!(old.load(Ordering::Acquire));
            }
        }
    }
}
