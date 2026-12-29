//! The area mode of `watch_and_click` between the person and the desktop: the
//! question with its picture, the overlay stepping aside, and the one run.
use super::*;
use crate::native_agent::{
    area::{End, Report, Why},
    desktop::{AreaTerms, Refused},
};

/// It gets the flag of the message with the yes.
type Run = Box<dyn FnOnce(&Arc<AtomicBool>) -> Report>;

/// The question, and all that a yes to it can start. Dropping it ends the
/// driver and forgets the picture.
pub(in crate::native_agent::session) struct Agreement {
    pub(in crate::native_agent::session) question: String,
    /// One small JPEG of the window as a data URL, for the overlay only.
    pub(in crate::native_agent::session) preview: String,
    pub(in crate::native_agent::session) screen_text: Vec<String>,
    pub(in crate::native_agent::session) target: String,
    /// The area, and the size of the picture it lies in.
    pub(in crate::native_agent::session) area: ([i32; 4], [u32; 2]),
    pub(in crate::native_agent::session) run: Run,
}

/// One run that ended, in words for a planner or for the person.
pub(super) struct Ran {
    pub(super) clicks: u32,
    pub(super) answer: String,
    /// It went as agreed to: a limit was reached, or nothing was left to click.
    pub(super) complete: bool,
}

impl Agreement {
    /// The overlay refuses a yes without the picture, and shows the text apart
    /// from the question.
    pub(super) fn show(&self, fields: &mut Value) {
        fields["preview"] = json!(self.preview);
        fields["target"] = json!(self.target);
        if !self.screen_text.is_empty() {
            fields["screen_text"] = json!(self.screen_text);
        }
    }
}

impl<F: Fn(String)> Engine<F> {
    /// After a yes to one look at the window and to the search in it.
    pub(super) fn area_agreement(
        &self,
        request: &Request,
        limits: local::WatchLimits,
        region: [i32; 4],
        mut search: Box<local::Search>,
        cancel: &Arc<AtomicBool>,
        until: Instant,
    ) -> Result<Agreement, Refused> {
        #[cfg(test)]
        if let Some(fixture) = self.tool_fixture {
            return (fixture.area)(request, cancel);
        }
        let terms = AreaTerms {
            app: &request.app,
            target: &request.description,
            region,
            seconds: limits.seconds,
            clicks: limits.clicks,
        };
        let target = request.description.clone();
        let mut look = move |rgb: &[u8], size: [u32; 2], view: [i32; 4], stop: &dyn Fn() -> bool| {
            search.point(&target, rgb, size, view, stop)
        };
        let mut offer = Desktop::with_door(&self.invocation.cwd, Door::Closed)
            .area_offer(&terms, cancel, until, &mut look, |text| self.scrubber.text(text))?;
        // The person may speak in the middle of the run, as between two clicks on one control.
        let controls = self.controls.clone();
        offer.wait_while(move || !controls.free());
        Ok(Agreement {
            question: std::mem::take(&mut offer.question),
            preview: std::mem::take(&mut offer.preview),
            screen_text: std::mem::take(&mut offer.screen_text),
            target: std::mem::take(&mut offer.target),
            area: offer.area(),
            run: Box::new(move |cancel| offer.run(&mut look, cancel)),
        })
    }

    /// The overlay lets go first, and takes everything back however it ends.
    pub(super) fn run_area(
        &self,
        task: &Task,
        target: &str,
        limits: local::WatchLimits,
        agreement: Agreement,
        cancel: &Arc<AtomicBool>,
    ) -> Ran {
        let (area, size) = agreement.area;
        let nothing = |why: Why, reason: &str| {
            Report::nothing(if interrupted(cancel) {
                End::new(Why::Paused, "")
            } else {
                End::new(why, reason)
            })
        };
        let aside = match &self.aside {
            Some(aside) => aside.agree(&task.id, limits.seconds, cancel).map(Some),
            // Only a test has no app to ask.
            None if cfg!(test) => Ok(None),
            None => Err("there is no app to ask"),
        };
        let report = match aside {
            Err(reason) => nothing(Why::NoStopKey, reason),
            Ok(held) => {
                let report = match self.bar_gone(cancel) {
                    Ok(()) => (agreement.run)(cancel),
                    Err(reason) => nothing(Why::FrontUnknown, reason),
                };
                drop(held);
                report
            }
        };
        Ran {
            clicks: report.clicks,
            answer: report.answer(target, area, size),
            complete: report.clicks > 0 && matches!(report.end.why, Why::LimitSeconds | Why::LimitClicks | Why::Absent),
        }
    }

    /// A press on Allow can leave the overlay in front for a moment.
    pub(super) fn bar_gone(&self, cancel: &AtomicBool) -> Result<(), &'static str> {
        #[cfg(test)]
        if self.locator_fixture.is_some() || self.tool_fixture.is_some() {
            return if interrupted(cancel) { Err(INTERRUPTED) } else { Ok(()) };
        }
        Desktop::wait_for_bar(cancel)
    }
}
