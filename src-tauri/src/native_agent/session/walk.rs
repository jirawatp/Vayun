//! A guide that goes on with the person. The model names one step, the person
//! does it, and after a new look at the app the model names the next one. One
//! yes covers the looks at one app, up to a number and a time that its
//! question says. Nothing here sends input.
use super::super::desktop::Spot;
use super::super::input_monitor::{alongside, Act, Hands};
use super::super::planner::{GuideStep, Place};
use super::*;

/// The looks that one yes covers, the first one included, and how long.
const LOOKS: usize = 16;
const LIMIT: Duration = Duration::from_secs(5 * 60);
/// A step waits for the person as long as a question does.
const WAITS: Duration = expiry::LIFETIME;
/// How soon a click in the circle is seen, and an old circle goes.
const SHOWN: Duration = Duration::from_millis(50);
/// A menu or a page needs a moment after a click.
const QUIET: Duration = Duration::from_millis(400);
const AGAIN: Duration = Duration::from_secs(1);
const END: &str = "Suggestions only. No input was sent.";

#[cfg(test)]
pub(super) type Eyes = fn(&str, &Place) -> Option<Spot>;

#[derive(Default)]
pub(super) struct Walk {
    leave: Option<Leave>,
    step: Option<Shown>,
    /// A control that waits in the mailbox has set it.
    owner: Arc<AtomicBool>,
}

/// What is left of the person's yes.
struct Leave {
    app: String,
    left: usize,
    until: Instant,
}

/// The step on screen.
struct Shown {
    n: usize,
    title: String,
    /// One click at the place finishes it.
    click: bool,
    spot: Option<Spot>,
    hands: Hands,
    until: Instant,
    next: Next,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    /// The person has yet to do the step.
    Person,
    /// They did. The look at what came of it is due then.
    Look(Instant),
    /// That look or its question began, or the model has it.
    Under,
}

impl Task {
    fn step(&self) -> Option<&Shown> {
        self.walk.as_ref()?.step.as_ref()
    }

    fn step_mut(&mut self) -> Option<&mut Shown> {
        self.walk.as_mut()?.step.as_mut()
    }

    /// The person has a step of the guide on screen.
    pub(super) fn has_step(&self) -> bool {
        self.step().is_some()
    }

    /// Nothing is asked and nothing runs until the person did the step.
    pub(super) fn step_waits(&self) -> bool {
        self.step().is_some_and(|step| step.next != Next::Under)
    }

    /// The person acts now, not Vayun.
    pub(super) fn walking(&self) -> bool {
        self.step_waits() && !self.paused && self.waiting.is_none()
    }

    /// A control for another task, or the end of a hold, came with a new flag.
    pub(super) fn walk_on(&mut self, owner: &Arc<AtomicBool>) {
        if let Some(walk) = &mut self.walk {
            walk.owner = owner.clone();
        }
    }

    /// The next look asks, whatever an earlier yes covered.
    pub(super) fn end_leave(&mut self) {
        if let Some(walk) = &mut self.walk {
            walk.leave = None;
        }
    }

    /// The pause is over and the step is still there. Its time starts again.
    pub(super) fn step_again(&mut self, owner: &Arc<AtomicBool>) {
        self.walk_on(owner);
        if let Some(step) = self.step_mut() {
            step.hands = Hands::now();
            step.until = Instant::now() + WAITS;
        }
    }

    /// A look that did not work comes again a little later, while its step is
    /// on screen and the yes for it lasts.
    pub(super) fn look_later(&mut self) -> bool {
        let Some(walk) = &mut self.walk else { return false };
        let lasts = walk.leave.as_ref().is_some_and(Leave::lasts);
        let Some(step) = walk.step.as_mut().filter(|_| lasts) else {
            return false;
        };
        step.next = Next::Look(Instant::now() + AGAIN);
        self.refused = None;
        true
    }
}

impl Leave {
    fn lasts(&self) -> bool {
        self.left != 0 && Instant::now() < self.until
    }
}

impl<F: Fn(String)> Engine<F> {
    pub(in crate::native_agent) fn walking(&self) -> bool {
        self.task.as_ref().is_some_and(Task::walking)
    }

    /// What the question for a look at the app adds in a guide.
    pub(super) fn walk_question(&self, task: &Task, target: &str) -> String {
        if !self.local_guide(task) {
            return String::new();
        }
        let named = if self.finds_names(task) {
            " Vayun also reads these pictures on this PC to circle the control of a step. They are not kept or sent."
        } else {
            ""
        };
        format!(
            " This yes also covers up to {} more looks like this one within {} minutes: one after each step you do, and \
             only while {target} is in front.{named} No input will be sent.",
            LOOKS - 1,
            LIMIT.as_secs() / 60
        )
    }

    /// Whether the person's yes for this guide covers this look too.
    pub(super) fn walk_covers(&self, task: &mut Task, op: &Operation) -> bool {
        if !self.local_guide(task)
            || op.data["kind"] != READ
            || op.id.is_some()
            || op.stream.is_some()
            || task.paused
            || task.changes.needs_consent()
        {
            return false;
        }
        let leave = task.walk.as_mut().and_then(|walk| walk.leave.as_mut());
        let Some(leave) = leave.filter(|leave| leave.lasts() && op.data["app"] == leave.app.as_str()) else {
            return false;
        };
        leave.left -= 1;
        true
    }

    /// The person said yes to a look. It covers the next ones, as its question
    /// said. Meanwhile they are free to use the mouse and the keyboard.
    pub(super) fn guide_look(&mut self, task: &mut Task, op: Operation, cancelled: &Arc<AtomicBool>) -> bool {
        let walk = task.walk.get_or_insert_default();
        walk.leave = Some(Leave {
            app: op.data["app"].as_str().unwrap_or_default().to_owned(),
            left: LOOKS - 1,
            until: Instant::now() + LIMIT,
        });
        walk.owner = cancelled.clone();
        alongside(|| self.execute(task, op, cancelled))
    }

    /// The next step, in the model's words. It is shown and nothing else.
    pub(super) fn show_step(&mut self, task: &mut Task, step: GuideStep, cancelled: &Arc<AtomicBool>) -> bool {
        let app = task.observation.as_ref().map(|(app, _)| app.clone());
        let app = app.filter(|_| {
            self.local_guide(task)
                && matches!(task.route, Route::Model(_))
                && task.walk.is_some()
                && !task.paused
                && task.waiting.is_none()
        });
        let Some(app) = app else {
            self.end(task, RESTRICTED);
            return false;
        };
        let spot = self.find_step(task, &app, &step.place, cancelled);
        if interrupted(cancelled) {
            return self.cut_off(task);
        }
        let title = self.scrubber.text(&step.title);
        self.preview(task, None, &title);
        task.refusals = 0;
        let shown = Shown {
            n: task.guided,
            title,
            click: step.click,
            spot,
            // Only what they do once the step is there is about it.
            hands: Hands::now(),
            until: Instant::now() + WAITS,
            next: Next::Person,
        };
        if let Some(walk) = &mut task.walk {
            walk.step = Some(shown);
            walk.owner = cancelled.clone();
        }
        self.mark(task, false);
        // The task's time stands still until the next look.
        task.hold();
        true
    }

    /// A model without a picture or a list knows a control by name only.
    fn finds_names(&self, task: &Task) -> bool {
        !self.shows(task) && !self.gives_lists() && self.one_app.is_none() && !self.private_bar()
    }

    fn find_step(&mut self, task: &Task, app: &str, place: &Place, cancelled: &Arc<AtomicBool>) -> Option<Spot> {
        let named = self.finds_names(task);
        if named && matches!(place, Place::Named(_)) {
            // One more look at the window, for this PC alone. The event that shows the step ends its time.
            task.log.step(READ, None, false);
        }
        #[cfg(test)]
        if let Some(eyes) = self.eyes {
            return eyes(app, place);
        }
        let desktop = self.desktop.as_mut()?;
        let spot = match place {
            Place::Unknown => return None,
            Place::Named(name) if named => desktop.find_control(app, name, cancelled).ok()??,
            place => desktop.spot(app, place).ok()?,
        };
        // Without a sure place the words of the step have to do.
        (spot.stands)().then_some(spot)
    }

    /// The step on screen again: with its circle, without it, or done.
    fn mark(&self, task: &Task, acted: bool) {
        let Some(step) = task.step() else { return };
        let (shape, [x, y, w, h]) = match &step.spot {
            Some(spot) => (if spot.round { "circle" } else { "box" }, spot.rect),
            None => ("none", [0; 4]),
        };
        let mut fields = json!({
            "n": step.n, "total": 0, "title": step.title, "label": step.title,
            "shape": shape, "x": x, "y": y, "w": w, "h": h, "next": format!("guide-{}", step.n),
        });
        if acted {
            fields["acted"] = json!(true);
        }
        self.event(task, "guide", fields);
    }

    /// Take the circle away. The step stays.
    fn hide_spot(&self, task: &mut Task) {
        if task.step_mut().is_some_and(|step| step.spot.take().is_some()) {
            self.mark(task, false);
        }
    }

    /// A pause ends what the yes covers.
    pub(super) fn rest_walk(&self, task: &mut Task) {
        self.hide_spot(task);
        task.end_leave();
    }

    /// The step stays on screen for the person, and nothing follows it.
    pub(super) fn end_walk(&mut self, task: &mut Task) -> bool {
        self.rest_walk(task);
        self.done(task, END);
        false
    }

    /// The person is done with a step, as they said in the bar.
    pub(super) fn step_done(&mut self, task: &mut Task, msg: &Value) -> bool {
        let done = msg["id"].as_str().and_then(|id| id.strip_prefix("guide-"));
        let current = task
            .step()
            .is_some_and(|step| step.next == Next::Person && done == Some(step.n.to_string().as_str()));
        // A press for a step that is over already changes nothing.
        if current && msg["allow"] == true && !task.paused && task.waiting.is_none() {
            self.followed(task, Instant::now());
        }
        true
    }

    /// The person did the step on screen.
    fn followed(&self, task: &mut Task, now: Instant) {
        let Some(step) = task.step_mut() else { return };
        step.spot = None;
        step.next = Next::Look(now + QUIET);
        step.until = now + WAITS;
        let title = step.title.clone();
        if let Some((app, _)) = task.observation.clone() {
            // A request that goes on from this guide has what the person did, as it has the steps of an Act task.
            self.did(task, &title, &app);
        }
        self.mark(task, true);
    }

    pub(in crate::native_agent) fn walk_timeout(&self) -> Option<Duration> {
        let task = self.task.as_ref().filter(|task| task.walking())?;
        if task.walk.as_ref()?.owner.load(Ordering::Acquire) {
            return None;
        }
        let step = task.step()?;
        if step.spot.is_some() {
            return Some(SHOWN);
        }
        let at = match step.next {
            // While someone holds the task, letting go of it wakes the worker.
            Next::Look(at) if self.controls.free() => at.min(step.until),
            _ => step.until,
        };
        // Not at once again if a poll could not act on it.
        Some(at.saturating_duration_since(Instant::now()).max(SHOWN))
    }

    pub(in crate::native_agent) fn advance_walk(&mut self, now: Instant) {
        if !self.walking() {
            return;
        }
        let Some(mut task) = self.task.take() else { return };
        if self.walked(&mut task, now) {
            self.task = Some(task);
        }
    }

    fn walked(&mut self, task: &mut Task, now: Instant) -> bool {
        let Some(walk) = &mut task.walk else { return true };
        if walk.owner.load(Ordering::Acquire) {
            return true;
        }
        let owner = walk.owner.clone();
        let Some(step) = &mut walk.step else { return true };
        if now >= step.until {
            return self.end_walk(task);
        }
        let act = step.hands.acted();
        if let Some(spot) = &step.spot {
            let inside = matches!(act, Act::Pressed { at, .. } if spot.contains(at));
            if inside && step.click {
                self.followed(task, now);
            } else if !(inside || matches!(act, Act::Nothing | Act::Moved)) || !(spot.stands)() {
                // The wheel, a key or a click elsewhere can move what is on
                // screen, and only a new look could tell where it is now.
                self.hide_spot(task);
            }
            return true;
        }
        let Next::Look(at) = &mut step.next else { return true };
        if matches!(act, Act::Pressed { .. } | Act::Other) {
            *at = (*at).max(now + QUIET);
        }
        if now < *at || task.deferred.is_some() || !self.controls.free() {
            return true;
        }
        if !self.in_front() {
            *at = now + AGAIN;
            return true;
        }
        step.next = Next::Under;
        alongside(|| self.look_on(task, &owner))
    }

    /// The bar still has the focus, or the person is in another program.
    fn in_front(&self) -> bool {
        #[cfg(test)]
        if self.eyes.is_some() {
            return true;
        }
        self.desktop.as_ref().is_none_or(Desktop::in_front)
    }

    /// Look at what the step did, and ask the model for the next one.
    fn look_on(&mut self, task: &mut Task, cancelled: &Arc<AtomicBool>) -> bool {
        let Route::Model(planner) = &mut task.route else {
            return self.end_walk(task);
        };
        match planner.step_followed() {
            Ok(read) => self.offer(task, None, None, read, cancelled),
            Err(reason) => {
                self.end(task, reason);
                false
            }
        }
    }
}

// Only the Windows build has a local guide.
#[cfg(all(test, windows, feature = "native-runtime"))]
mod tests;
