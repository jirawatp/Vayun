//! Development-only timings. No command, endpoint, credential or task data.
use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

static CLOCK: OnceLock<Instant> = OnceLock::new();
const LIMIT: usize = 256;

pub(super) fn enable() {
    if std::env::var_os("VAYUN_MCP_PROFILE").as_deref() == Some("1".as_ref()) {
        CLOCK.get_or_init(Instant::now);
    }
}

fn tick() -> u64 {
    CLOCK.get().map_or(0, |t| t.elapsed().as_nanos() as u64 + 1)
}

pub(super) struct Samples {
    size: AtomicUsize,
    ns: [AtomicU64; LIMIT],
}

impl Samples {
    const fn new() -> Self {
        Self {
            size: AtomicUsize::new(0),
            ns: [const { AtomicU64::new(0) }; LIMIT],
        }
    }

    fn record(&self, value: u64) {
        let index = self.size.fetch_add(1, Ordering::Relaxed);
        if let Some(slot) = self.ns.get(index) {
            slot.store(value, Ordering::Release);
        }
    }

    fn data(&self) -> (usize, Vec<u64>) {
        let count = self.size.load(Ordering::Acquire);
        (
            count,
            self.ns.iter().take(count).map(|v| v.load(Ordering::Acquire)).collect(),
        )
    }

    pub(super) fn span(&'static self) -> Span {
        Span(self, tick())
    }
}

pub(super) struct Span(&'static Samples, u64);

impl Drop for Span {
    fn drop(&mut self) {
        if self.1 != 0 {
            self.0.record(tick() - self.1);
        }
    }
}

// There is at most one outstanding open and one pending task per connection.
pub(super) struct Start(AtomicU64);
pub(super) static OPEN: Start = Start(AtomicU64::new(0));
pub(super) static RUN: Start = Start(AtomicU64::new(0));

impl Start {
    pub(super) fn mark(&self) {
        self.0.store(tick(), Ordering::Release);
    }

    pub(super) fn finish(&self, dest: &Samples) {
        let start = self.0.swap(0, Ordering::AcqRel);
        if start != 0 {
            dest.record(tick().saturating_sub(start));
        }
    }
}

macro_rules! phases {
    ($($name:ident),+ $(,)?) => {
        $(pub(super) static $name: Samples = Samples::new();)+

        pub(super) fn report() -> io::Result<()> {
            if CLOCK.get().is_none() {
                return Ok(());
            }
            // One bounded record after EOF. Leave stdout exclusively for MCP.
            let mut output = serde_json::to_vec(&[$((stringify!($name), $name.data())),+])?;
            output.push(b'\n');
            io::stderr().lock().write_all(&output)
        }
    };
}

phases!(
    INIT,
    WAKE,
    ENDPOINT_OPEN,
    ENDPOINT_READ,
    ENDPOINT_JSON,
    SOCKET,
    TCP,
    LOGIN,
    HELLO,
    HELLO_JSON,
    OPEN_TOTAL,
    CLIENT_JSON,
    APP_JSON,
    PROGRESS,
    SEND_TASK,
    WAIT_ACCEPT,
    STATUS,
    READY,
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_are_bounded_and_count_omissions() {
        let samples = Samples::new();
        for i in 0..LIMIT + 7 {
            samples.record(i as u64);
        }
        let (count, values) = samples.data();
        assert_eq!(count, LIMIT + 7);
        assert_eq!(values, (0..LIMIT as u64).collect::<Vec<_>>());
    }
}
