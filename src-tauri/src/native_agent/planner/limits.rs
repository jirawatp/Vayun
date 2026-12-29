//! The bounds of one planned task. The consent questions take their numbers
//! from here, so a question can never promise less than the planner may send.
use super::{failure::TIMED_OUT, LIMIT};
use std::time::{Duration, Instant};

/// Requests to the model in one task, as `max_iterations` in the Python agent.
/// The look that Vayun proposes after an input takes none. The first look at a
/// named app and each part of a checked plan take one too, without a request.
pub(in crate::native_agent) const MAX_TURNS: usize = 40;
/// Earlier steps that a request may repeat, and their size as JSON. The oldest are left out first.
pub(in crate::native_agent) const HISTORY: usize = 12;
pub(super) const HISTORY_BYTES: usize = 16 * 1024;
/// The words of a request in UTF-8, with the changes made while it runs. The page warns before it sends more
/// (`REQUEST_LIMIT` in requestLimit.ts).
pub(crate) const REQUEST_BYTES: usize = 16 * 1024;
/// What a follow-up tells of the turn before it, apart from its own words: that request had the same room, and its
/// result needs some.
pub(crate) const RECAP_BYTES: usize = REQUEST_BYTES + 4 * 1024;
/// Time for the model and the driver to work. A waiting question does not use it, see `Clock`.
pub(in crate::native_agent) const TASK_TIME: Duration = Duration::from_secs(900);
pub(super) const TURN_TIME: Duration = Duration::from_secs(90);
/// The final answer in UTF-8, where a Thai or Chinese letter takes three bytes. With the room that `RECAP_BYTES` leaves
/// for a result, a follow-up can always repeat it.
pub(super) const ANSWER_BYTES: usize = 4000;
/// One answer as JSON. The longest text of a step fits, so a text that is too long for its question is told as such.
pub(super) const STEP_BYTES: usize = 16 * 1024;
/// A whole reply. Thinking comes with it and is dropped, the answer itself has the two limits above.
pub(super) const MAX_BODY: usize = 256 * 1024;
/// An error's text is only matched against known phrases.
pub(super) const MAX_REFUSAL: usize = 16 * 1024;
/// Tokens of one reply, thinking included, as `MAX_OUTPUT_TOKENS` in model_config.py.
pub(super) const REPLY_TOKENS: u64 = 8192;

/// The task's time. It stands still while a question waits for the person or
/// the task is paused, so neither a slow answer nor a pause ends the task.
pub(super) struct Clock {
    pub(super) deadline: Instant,
    held: Option<Instant>,
}

impl Clock {
    pub(super) fn new() -> Self {
        Self {
            deadline: Instant::now() + TASK_TIME,
            held: None,
        }
    }

    /// A second hold keeps the first one's start: a pause can follow a question.
    pub(super) fn hold(&mut self, now: Instant) {
        self.held.get_or_insert(now);
    }

    /// The planner works again. Only the time since the hold is given back.
    pub(super) fn release(&mut self, now: Instant) {
        if let Some(since) = self.held.take() {
            self.deadline += now.saturating_duration_since(since);
        }
    }

    pub(super) fn left(&self, now: Instant) -> Duration {
        self.deadline.saturating_duration_since(now)
    }

    /// The time of one request, and what to say when it ran out: that the model is slow, or that the task's own
    /// time is over.
    pub(super) fn turn(&self, now: Instant) -> (Duration, &'static str) {
        let left = self.left(now);
        (left.min(TURN_TIME), if left > TURN_TIME { TIMED_OUT } else { LIMIT })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_waiting_question_costs_no_time_and_a_hold_adds_none() {
        let mut clock = Clock::new();
        let start = clock.deadline - TASK_TIME;
        let at = |secs| start + Duration::from_secs(secs);
        assert_eq!(clock.left(at(100)), TASK_TIME - Duration::from_secs(100));
        clock.hold(at(100));
        clock.hold(at(150)); // a pause while the question waits
        clock.release(at(400));
        assert_eq!(clock.left(at(400)), TASK_TIME - Duration::from_secs(100));
        // Nothing is given back twice, or for time that was worked.
        clock.release(at(500));
        assert_eq!(clock.left(at(500)), TASK_TIME - Duration::from_secs(200));
        clock.hold(at(600));
        clock.release(at(550));
        assert_eq!(clock.left(at(600)), TASK_TIME - Duration::from_secs(300));
        assert!(clock.left(at(5000)).is_zero());
        // A slow model is named as long as the task itself has time.
        let (early, late) = (TASK_TIME - TURN_TIME * 2, TASK_TIME - TURN_TIME / 2);
        let clock = Clock::new();
        let start = clock.deadline - TASK_TIME;
        assert_eq!(clock.turn(start + early), (TURN_TIME, TIMED_OUT));
        assert_eq!(clock.turn(start + late), (TURN_TIME / 2, LIMIT));
    }
}
