//! Work that blocks, on a thread of its own, so that a stop or the deadline ends the wait for it at once.
//!
//! WinHTTP does a lookup, a connect and a TLS handshake within one call, and closing the handle under a synchronous call
//! is documented as a race. So a call that nobody waits for any more goes on until it returns. Its thread asks the one
//! that waits before each further step, and with nobody there it takes none.
use super::*;
use std::sync::{Mutex, PoisonError};

/// The person's hands ring no bell, so they are looked for this often.
pub(super) const LOOK: Duration = Duration::from_millis(40);

/// What ends a wait.
pub(super) struct Wait<'a> {
    pub deadline: Instant,
    /// Asked only on the waiting thread: the watch over the person's hands belongs to it.
    pub cancelled: &'a dyn Fn() -> bool,
    pub bell: &'a Bell,
}

/// A step to be allowed (None), the result, or why there is none.
type Word<T> = Result<Option<T>, TransportFault>;

/// The last word that was not heard yet.
struct Desk<T>(Mutex<Option<Word<T>>>, Bell);

impl<T> Desk<T> {
    /// It rings before the word can be taken, so whoever has the word has had its ring too.
    fn put(&self, word: Word<T>) {
        let mut place = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *place = Some(word);
        self.1.ring();
    }

    fn take(&self) -> Option<Word<T>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// The work's side. Each call waits for the answer, and an error means that nobody wants it to go on.
pub(super) struct Asker<T> {
    desk: Arc<Desk<T>>,
    answers: mpsc::Receiver<()>,
}

impl<T> Asker<T> {
    pub fn may_go_on(&self) -> Result<(), TransportFault> {
        self.say(Ok(None))
    }

    /// Hands the result over. What the work still does after it is its own.
    pub fn done(&self, result: T) -> Result<(), TransportFault> {
        self.say(Ok(Some(result)))
    }

    fn say(&self, word: Word<T>) -> Result<(), TransportFault> {
        self.desk.put(word);
        self.answers.recv().map_err(|_| TransportFault::Closed)
    }
}

impl Wait<'_> {
    pub fn check(&self) -> Result<(), TransportFault> {
        if (self.cancelled)() {
            return Err(TransportFault::Closed);
        }
        if Instant::now() >= self.deadline {
            return Err(TransportFault::Timeout);
        }
        Ok(())
    }

    fn sleep(&self) {
        let left = self.deadline.saturating_duration_since(Instant::now());
        self.bell.wait(left.min(LOOK));
    }

    /// Work left behind keeps its slot until it ends, so there are never more than a few of them.
    fn slot(&self) -> Result<Slot, TransportFault> {
        loop {
            self.check()?;
            if let Ok(slot) = Slot::take() {
                return Ok(slot);
            }
            self.sleep();
        }
    }

    /// The result of `work`, or why nobody waits for it any more. Then one that still comes is dropped unused.
    pub fn on<T: Send + 'static>(
        &self,
        work: impl FnOnce(Slot, &Asker<T>) -> Result<(), TransportFault> + Send + 'static,
    ) -> Result<T, TransportFault> {
        let slot = self.slot()?;
        let desk = Arc::new(Desk(Mutex::new(None), self.bell.clone()));
        let (answer, answers) = mpsc::channel();
        let theirs = desk.clone();
        std::thread::Builder::new()
            .name("vayun-realtime-recv".into())
            .spawn(move || {
                // Dropped last, so it rings when it is known that no word will come.
                let _end = RingAtEnd(theirs.1.clone());
                let asker = Asker { desk: theirs, answers };
                if let Err(fault) = work(slot, &asker) {
                    asker.desk.put(Err(fault));
                }
            })
            .map_err(|_| TransportFault::Failed)?;
        loop {
            // Looked at first, so that a last word is still taken.
            let ended = Arc::strong_count(&desk) == 1;
            let Some(word) = desk.take() else {
                if ended {
                    return Err(TransportFault::Failed);
                }
                self.check()?;
                self.sleep();
                continue;
            };
            // Its ring is used up here, and leaves the next wait alone. One of a stop would be too, so that is asked after.
            self.bell.wait(Duration::ZERO);
            self.check()?;
            let word = word?;
            let _ = answer.send(());
            if let Some(result) = word {
                return Ok(result);
            }
        }
    }
}
