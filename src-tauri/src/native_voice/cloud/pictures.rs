//! The one picture that may go with a sentence, made on a thread of its own: a small copy of the task's window as its own
//! model was given it, or of the main display while no task runs. The session core asks for it and checks its switch again
//! before it goes. A missing or late picture never delays a sentence, and none is kept.
use super::inbox::Inbox;
use super::talk::Studio;
use super::wire::Cancels;
use crate::native_agent::holds::Shot;
use crate::picture::{self, Recipe, Source};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

/// A read of the display that took longer shows something older than the sentence (`IDLE_TIMEOUT_S`).
const LATE: Duration = Duration::from_millis(1500);

pub(super) enum Subject {
    Task(Arc<Shot>),
    Display,
}

pub(super) struct Painter {
    jobs: mpsc::SyncSender<(u32, Subject)>,
    busy: Arc<AtomicBool>,
}

impl Painter {
    pub(super) fn start<S: Studio>(studio: &Arc<S>, inbox: &Inbox, cancels: &Cancels) -> Option<Self> {
        let (jobs, work) = mpsc::sync_channel::<(u32, Subject)>(1);
        let busy = Arc::new(AtomicBool::new(false));
        let (studio, inbox, cancels, free) = (studio.clone(), inbox.clone(), cancels.clone(), busy.clone());
        let paint = move || {
            while let Ok((sentence, subject)) = work.recv() {
                // A fault in the codec is no picture, and the next sentence may have one.
                let made = std::panic::AssertUnwindSafe(|| make(&*studio, subject, &|| cancels.are_over()));
                let jpeg = std::panic::catch_unwind(made).unwrap_or(None);
                inbox.picture(sentence, jpeg);
                free.store(false, Ordering::Release);
            }
        };
        std::thread::Builder::new()
            .name("vayun-voice-picture".into())
            .spawn(paint)
            .ok()?;
        Some(Self { jobs, busy })
    }

    /// False: the picture before is still being made, so this sentence goes without one.
    pub(super) fn ask(&self, sentence: u32, subject: Subject) -> bool {
        if self.busy.swap(true, Ordering::AcqRel) {
            return false;
        }
        self.jobs.try_send((sentence, subject)).is_ok()
    }
}

fn make<S: Studio>(studio: &S, subject: Subject, stop: &dyn Fn() -> bool) -> Option<Vec<u8>> {
    match subject {
        Subject::Task(shot) => {
            let png = STANDARD.decode(shot.png()).ok()?;
            let small = picture::encode(Source::Png(&png), &Recipe::VOICE_TASK, stop).ok()?;
            Some(small.into_bytes())
        }
        Subject::Display => {
            let asked = studio.now();
            let read = studio.screen(stop)?;
            (studio.now().saturating_duration_since(asked) < LATE).then_some(read)
        }
    }
}
