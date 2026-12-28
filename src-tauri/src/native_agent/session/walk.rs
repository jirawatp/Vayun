//! A guide that follows along. It circles the control of the current step on
//! the screen and goes to the next step when the person clicked there. It
//! begins after a question of its own, looks at one app for a few minutes,
//! keeps all of it on this PC and sends no input.
use super::super::desktop::Spot;
use super::super::input_monitor::{undisturbed, Act, Hands};
use super::super::planner::guided_control;
use super::*;

const LIMIT: Duration = Duration::from_secs(5 * 60);
/// How soon a click in the circle is seen, and an old circle goes.
const SHOWN: Duration = Duration::from_millis(50);
/// A menu or a page needs a moment after a click.
const QUIET: Duration = Duration::from_millis(400);
const AGAIN: Duration = Duration::from_secs(1);
const LATER: Duration = Duration::from_secs(3);
const END: &str = "Suggestions only. No input was sent.";

#[cfg(test)]
pub(super) type Eyes = fn(&str, &str) -> Result<Option<Spot>, &'static str>;

/// The list on screen and the step the person is at.
pub(super) struct Walk {
    app: String,
    steps: Vec<String>,
    at: usize,
    live: Option<Live>,
}

struct Live {
    until: Instant,
    /// The next look at the app.
    next: Instant,
    hands: Hands,
    spot: Option<Spot>,
    /// A control that waits in the mailbox has set it.
    owner: Arc<AtomicBool>,
}

impl Walk {
    fn control(&self) -> Option<(&'static str, bool)> {
        guided_control(self.steps.get(self.at)?)
    }

    pub(super) fn count(&self) -> usize {
        self.steps.len()
    }

    /// Whether a step that has yet to be done has a control to look for.
    fn helps(&self) -> bool {
        self.steps
            .iter()
            .skip(self.at)
            .any(|title| guided_control(title).is_some())
    }
}

impl Live {
    fn wait(&mut self, now: Instant, time: Duration) {
        self.next = self.next.max(now + time);
    }
}

impl Task {
    pub(super) fn walking(&self) -> bool {
        self.walk.as_ref().is_some_and(|walk| walk.live.is_some())
    }

    fn live(&mut self) -> Option<&mut Live> {
        self.walk.as_mut()?.live.as_mut()
    }

    /// A control for another task, or the end of a hold, came with a new flag.
    pub(super) fn walk_on(&mut self, owner: &Arc<AtomicBool>) {
        if let Some(live) = self.live() {
            live.owner = owner.clone();
        }
    }
}

impl<F: Fn(String)> Engine<F> {
    pub(in crate::native_agent) fn walking(&self) -> bool {
        self.task.as_ref().is_some_and(Task::walking)
    }

    /// Only for the person's own request in the bar, and only when a circle
    /// could help. The guide was made from an approved read of this app.
    pub(super) fn walk(&self, task: &Task, steps: &[String]) -> Option<Box<Walk>> {
        let (app, _) = task.observation.as_ref()?;
        let walk = Walk {
            app: app.clone(),
            steps: steps.to_vec(),
            at: 0,
            live: None,
        };
        (self.local_bar.is_some() && !self.text_handoff && walk.helps() && self.can_look(app)).then(|| Box::new(walk))
    }

    fn can_look(&self, app: &str) -> bool {
        #[cfg(test)]
        if self.eyes.is_some() {
            return true;
        }
        self.desktop.as_ref().is_some_and(|desktop| desktop.has_read(app))
    }

    /// Also after a pause: an earlier yes does not last through one.
    pub(super) fn offer_walk(&mut self, task: &mut Task) -> bool {
        let Some(walk) = &task.walk else {
            self.end(task, INTERRUPTED);
            return false;
        };
        let question = format!(
            "Follow along in {}? For up to {} minutes, Vayun takes pictures of that app's window while it is in \
             front and reads them on this PC, to circle the next control and to see when you click it. The pictures \
             and their text are not kept and not sent to a model. No input will be sent. Skip to only see the list.",
            Value::from(walk.app.as_str()),
            LIMIT.as_secs() / 60
        );
        self.confirmation(task, Approval::Walk, question)
    }

    pub(super) fn begin_walk(&mut self, task: &mut Task, cancelled: &Arc<AtomicBool>) -> bool {
        let now = Instant::now();
        if self.private || !self.local_guide(task) {
            self.end(task, RESTRICTED);
            return false;
        }
        let Some(walk) = &mut task.walk else {
            self.end(task, INTERRUPTED);
            return false;
        };
        walk.live = Some(Live {
            until: now + LIMIT,
            // The panel gives the app its focus back first.
            next: now + QUIET,
            hands: Hands::now(),
            spot: None,
            owner: cancelled.clone(),
        });
        // Each step now has an answer for "done with it". The current one last.
        for at in (walk.at..walk.steps.len()).rev() {
            self.mark(task, at, None, false);
        }
        true
    }

    /// The list stays on screen for the person, without a circle.
    pub(super) fn end_walk(&mut self, task: &mut Task) -> bool {
        if let Some(walk) = &mut task.walk {
            walk.live = None;
            if walk.at < walk.steps.len() {
                let at = walk.at;
                self.mark(task, at, None, false);
            }
        }
        self.done(task, END);
        false
    }

    /// One step of the list again: with its circle, without it, or done.
    fn mark(&self, task: &Task, at: usize, place: Option<[i32; 4]>, acted: bool) {
        let Some(walk) = &task.walk else { return };
        let Some(title) = walk.steps.get(at) else { return };
        let [x, y, w, h] = place.unwrap_or_default();
        let mut fields = json!({
            "n": at + 1, "total": walk.count(), "title": title, "label": title,
            "shape": if place.is_some() { "box" } else { "none" }, "x": x, "y": y, "w": w, "h": h,
            "next": format!("guide-{}", at + 1),
        });
        if acted {
            fields["acted"] = json!(true);
        }
        self.event(task, "guide", fields);
    }

    /// Take the circle away. The step stays.
    fn hide_spot(&self, task: &mut Task) {
        let Some(live) = task.live() else { return };
        if live.spot.take().is_some() {
            let at = task.walk.as_ref().map_or(0, |walk| walk.at);
            self.mark(task, at, None, false);
        }
    }

    /// A pause ends the looking. Going on asks again.
    pub(super) fn rest_walk(&self, task: &mut Task) {
        self.hide_spot(task);
        if let Some(walk) = &mut task.walk {
            walk.live = None;
        }
    }

    /// The person is done with a step, as they said in the bar.
    pub(super) fn step_done(&mut self, task: &mut Task, msg: &Value) -> bool {
        let done = msg["id"]
            .as_str()
            .and_then(|id| id.strip_prefix("guide-"))
            .and_then(|n| n.parse::<usize>().ok());
        let Some(walk) = &mut task.walk else { return true };
        // A press for a step that is over already changes nothing.
        match done {
            Some(n) if msg["allow"] == true && n > walk.at && n <= walk.steps.len() => walk.at = n,
            _ => return true,
        }
        let helps = walk.helps();
        if let Some(live) = &mut walk.live {
            // The bar shows the next step already, so the old circle is gone.
            live.spot = None;
            live.next = Instant::now() + QUIET;
        }
        helps || self.end_walk(task)
    }

    pub(in crate::native_agent) fn walk_timeout(&self) -> Option<Duration> {
        let walk = self.task.as_ref()?.walk.as_ref()?;
        let live = walk.live.as_ref()?;
        if live.owner.load(Ordering::Acquire) {
            return None;
        }
        if live.spot.is_some() {
            return Some(SHOWN);
        }
        // While someone holds the task, letting go wakes the worker. A step
        // without a control of its own waits for the person's Next.
        let next = if self.controls.free() && walk.control().is_some() {
            live.next.min(live.until)
        } else {
            live.until
        };
        // Not at once again if a poll could not act on it.
        Some(next.saturating_duration_since(Instant::now()).max(SHOWN))
    }

    pub(in crate::native_agent) fn advance_walk(&mut self, now: Instant) {
        let Some(mut task) = self.task.take() else { return };
        if self.walked(&mut task, now) {
            self.task = Some(task);
        }
    }

    fn walked(&mut self, task: &mut Task, now: Instant) -> bool {
        let Some(walk) = &mut task.walk else { return true };
        let control = walk.control();
        let Some(live) = &mut walk.live else { return true };
        if live.owner.load(Ordering::Acquire) {
            return true;
        }
        let act = live.hands.acted();
        if !self.controls.free() {
            self.hide_spot(task);
            return true;
        }
        if now >= live.until {
            return self.end_walk(task);
        }
        if let Some(spot) = &live.spot {
            let clicked = |at, right| spot.contains(at) && control.is_some_and(|(_, other)| other == right);
            if matches!(act, Act::Pressed { at, right } if clicked(at, right)) {
                return self.step_seen(task, now);
            }
            // The wheel, a key, a click elsewhere or time can move what is
            // on screen, so the place is found again rather than believed.
            let calm = matches!(act, Act::Nothing | Act::Moved);
            if !calm || now.saturating_duration_since(spot.seen) >= FRESH || !(spot.stands)() {
                live.wait(now, QUIET);
                self.hide_spot(task);
            }
            return true;
        }
        if act != Act::Nothing {
            live.wait(now, QUIET);
        }
        let Some((name, _)) = control.filter(|_| now >= live.next) else {
            return true;
        };
        let (app, owner) = (walk.app.clone(), live.owner.clone());
        let found = undisturbed(|| self.look_for(&app, name, &owner));
        self.found(task, found, &owner)
    }

    fn look_for(&mut self, app: &str, name: &str, cancelled: &Arc<AtomicBool>) -> Result<Option<Spot>, &'static str> {
        #[cfg(test)]
        if let Some(eyes) = self.eyes {
            return eyes(app, name);
        }
        self.desktop.as_mut().ok_or(EXPIRED)?.find_control(app, name, cancelled)
    }

    fn found(
        &mut self,
        task: &mut Task,
        found: Option<Result<Option<Spot>, &'static str>>,
        owner: &AtomicBool,
    ) -> bool {
        let Some(walk) = &mut task.walk else { return true };
        let at = walk.at;
        let Some(live) = &mut walk.live else { return true };
        let now = Instant::now();
        // A pause, a stop or a setting came in while it looked.
        let cut = owner.load(Ordering::Acquire) || !self.controls.free();
        match found {
            Some(Ok(Some(spot))) if !cut && now.saturating_duration_since(spot.seen) < FRESH && (spot.stands)() => {
                let rect = spot.rect;
                live.spot = Some(spot);
                // Only what they do once the circle is there is about it.
                live.hands = Hands::now();
                self.mark(task, at, Some(rect), false);
            }
            // The person was at work, or the window is not in front.
            None | Some(Err(_)) => live.wait(now, AGAIN),
            Some(Ok(_)) => live.wait(now, LATER),
        }
        true
    }

    /// The person clicked in the circle.
    fn step_seen(&mut self, task: &mut Task, now: Instant) -> bool {
        let Some(walk) = &mut task.walk else { return true };
        let at = walk.at;
        walk.at += 1;
        let helps = walk.helps();
        if let Some(live) = &mut walk.live {
            live.spot = None;
            live.next = now + QUIET;
        }
        self.mark(task, at, None, true);
        helps || self.end_walk(task)
    }
}

// Only the Windows build has a local guide.
#[cfg(all(
    test,
    windows,
    feature = "native-drive",
    any(feature = "qa-agent", not(feature = "qa-shell"))
))]
mod tests;
