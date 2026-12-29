//! A checked plan is a queue of proposals. Every observation and input goes
//! back through the session's approval path. Only the final, independent
//! image read can restart communication with the model.
use super::*;
use crate::mcp_native::{LocalProposal, VisualBatch};
use std::sync::Arc;

#[cfg(test)]
mod region;

pub(super) fn rules(capacity: usize) -> String {
    format!(
        r#"For 1 to {capacity} predictable steps in this image you may propose:
{{"run_plan":{{"app":"exact app name","steps":[{{"kind":"click","title":"Open","label":"Open","expect":{{"kind":"tree_text","text":"Ready"}}}}]}}}}
Require title, kind, expect. Inputs need an exact unique stable label visible now. No future targets, element IDs, coordinates or code. Use click, double_click, scroll (direction, optional pages), key or type (text), or wait (0 < seconds <= 10, no label). Expect tree_text with newly visible text, screen_change without text, or region_change without text if click, double_click or scroll changes pixels at the label. Changed pixels never prove a submission: a click or key that sends, submits, pays, deletes or confirms needs tree_text. Mark sensitive actions risky:true. Each read and input needs consent. Stop on any mismatch."#
    )
}

pub(super) struct Active {
    plan: VisualBatch,
    stage: Stage,
}

enum Stage {
    Origin,
    Input(bool),
    AfterInput,
    Waiting { until: Instant, owner: Arc<AtomicBool> },
    AfterWait,
}

impl Planner {
    pub(in crate::native_agent) fn enable_bar_plans(&mut self) {
        self.allow_batch = self.sees() && !self.dry && !self.background && self.conversation.private_app.is_none();
    }

    pub(super) fn batch_capacity(&self, remaining: usize) -> usize {
        // One initial OCR read, input/wait + check per step, then one separately
        // approved image and one model turn to inspect the result.
        if self.allow_batch && self.sees() {
            (remaining.saturating_sub(3) / 2).min(7)
        } else {
            0
        }
    }

    pub(super) fn begin_batch(
        &mut self,
        plan: VisualBatch,
        remaining: usize,
        cancelled: &AtomicBool,
    ) -> Result<Turn, &'static str> {
        if self.batch_capacity(remaining) == 0 || !self.sees() {
            return Err(INVALID);
        }
        if interrupted(cancelled) {
            return Err(STOPPED);
        }
        let last = self.conversation.history.back().ok_or(READ_FIRST)?;
        if last["action"]["kind"] != "read" || last.get("feedback").is_none() {
            return Err(READ_FIRST);
        }
        let read =
            Turn::Action(json!({"version":1,"kind":"read","app":last["action"]["app"],"view":"tree","full":true}));
        self.conversation.check(&read, remaining)?;
        self.batch = Some(Active {
            plan,
            stage: Stage::Origin,
        });
        self.remaining = remaining - 1;
        Ok(read)
    }

    pub(in crate::native_agent) fn checking_plan(&self) -> bool {
        self.batch.is_some()
    }

    pub(in crate::native_agent) fn needs_origin(&self) -> bool {
        self.batch.as_ref().is_some_and(|b| matches!(b.stage, Stage::Origin))
    }

    pub(in crate::native_agent) fn reads_region(&self) -> bool {
        self.batch.as_ref().is_some_and(|b| b.plan.reads_region())
    }

    pub(in crate::native_agent) fn pending_risk(&self) -> Option<bool> {
        match self.batch.as_ref()?.stage {
            Stage::Input(risky) => Some(risky),
            _ => None,
        }
    }

    pub(in crate::native_agent) fn pending_reason(&self) -> &'static str {
        self.batch.as_ref().map_or("", |b| b.plan.reason())
    }

    /// The model's words for the input of a plan that is proposed now.
    pub(super) fn plan_words(&self) -> Option<&str> {
        self.batch
            .as_ref()
            .filter(|b| matches!(b.stage, Stage::Input(_)))?
            .plan
            .title()
    }

    pub(in crate::native_agent) fn cancel_batch(&mut self) {
        self.batch = None;
    }

    pub(super) fn take_batch_input(&mut self) -> Result<(), &'static str> {
        let batch = self.batch.as_mut().ok_or(INVALID)?;
        if !matches!(batch.stage, Stage::Input(_)) {
            return Err(INVALID);
        }
        batch.stage = Stage::AfterInput;
        Ok(())
    }

    pub(in crate::native_agent) fn plan_delay(&self) -> Option<(Instant, &Arc<AtomicBool>)> {
        match &self.batch.as_ref()?.stage {
            Stage::Waiting { until, owner } => Some((*until, owner)),
            _ => None,
        }
    }

    pub(in crate::native_agent) fn rebind_delay(&mut self, next: &Arc<AtomicBool>) {
        if let Some(Active {
            stage: Stage::Waiting { owner, .. },
            ..
        }) = &mut self.batch
        {
            *owner = next.clone();
        }
    }

    pub(in crate::native_agent) fn after_wait(&self) -> bool {
        self.batch.as_ref().is_some_and(|b| matches!(b.stage, Stage::AfterWait))
    }

    /// Release only the request for consent, never a capture or an input.
    pub(in crate::native_agent) fn finish_wait(&mut self, now: Instant) -> Result<Turn, &'static str> {
        self.check_budget()?;
        let (until, owner) = self.plan_delay().ok_or(INVALID)?;
        if interrupted(owner) || now < until {
            return Err(STOPPED);
        }
        if self.clock.left(now).is_zero() {
            return Err(LIMIT);
        }
        let pending = self.conversation.history.back().ok_or(READ_FIRST)?;
        let read = &pending["action"];
        if pending.get("feedback").is_some() || read["kind"] != "read" || read["view"] != "tree" || read["full"] != true
        {
            return Err(INVALID);
        }
        self.batch.as_mut().ok_or(INVALID)?.stage = Stage::AfterWait;
        Ok(Turn::Action(read.clone()))
    }

    #[cfg(all(test, any(feature = "qa-agent", not(feature = "qa-shell"))))]
    pub(in crate::native_agent) fn local_check(
        &mut self,
        text: &str,
        initial: Option<(u64, [u8; 32])>,
        cancelled: &Arc<AtomicBool>,
    ) -> Result<Turn, &'static str> {
        self.check_observation(text, initial, cancelled, &[], |_| Err(INVALID))
    }

    pub(in crate::native_agent) fn check_observation(
        &mut self,
        text: &str,
        initial: Option<(u64, [u8; 32])>,
        cancelled: &Arc<AtomicBool>,
        png: &[u8],
        point: impl FnOnce(&Value) -> Result<[i32; 2], &'static str>,
    ) -> Result<Turn, &'static str> {
        self.check_budget()?;
        let remaining = std::mem::take(&mut self.remaining);
        let mut batch = self.batch.take().ok_or(INVALID)?;
        if interrupted(cancelled) {
            return Err(STOPPED);
        }
        let first = matches!(batch.stage, Stage::Origin);
        if !self.sees()
            || !self.allow_batch
            || matches!(batch.stage, Stage::Input(_) | Stage::Waiting { .. })
            || first != initial.is_some()
        {
            return Err(INVALID);
        }
        let pending = self.conversation.history.back_mut().ok_or(READ_FIRST)?;
        if pending.get("feedback").is_some()
            || pending["action"]["kind"] != "read"
            || pending["action"]["view"] != "tree"
            || pending["action"]["full"] != true
        {
            return Err(READ_FIRST);
        }
        // Never store or send the OCR output, including model-supplied
        // labels or expected text. The next proposal contains a row ID
        // resolved only for this approved observation.
        let next = batch.plan.observe_pixels(text, initial, png, point)?;
        if interrupted(cancelled) {
            return Err(STOPPED);
        }
        if self.clock.left(Instant::now()).is_zero() {
            return Err(LIMIT);
        }
        pending["feedback"] = json!(if first {
            "Plan targets checked locally."
        } else {
            "Plan step checked locally."
        });
        let turn = match next {
            Some(LocalProposal::Wait(duration)) => {
                let until = Instant::now() + duration;
                // Reserve the wait, its local check, a separate final image and
                // one model response. A pause replaces this pending read.
                if until >= self.clock.deadline || remaining < 4 {
                    return Err(LIMIT);
                }
                let read = Turn::Action(pending["action"].clone());
                self.conversation.check(&read, remaining - 1)?;
                self.remaining = remaining - 2;
                batch.stage = Stage::Waiting {
                    until,
                    owner: cancelled.clone(),
                };
                self.batch = Some(batch);
                return Ok(Turn::Waiting);
            }
            Some(LocalProposal::Input(action, risky)) => {
                if action["app"] != pending["action"]["app"]
                    || action.get("element").is_none()
                    || !super::super::desktop::Desktop::supports(&action)
                {
                    return Err(INVALID);
                }
                batch.stage = Stage::Input(risky);
                self.batch = Some(batch);
                Turn::Action(action)
            }
            None => Turn::Action(json!({"version":1,"kind":"read","app":pending["action"]["app"],"view":"image"})),
        };
        self.conversation.check(&turn, remaining)?;
        if self.batch.is_some() {
            self.conversation.history.back_mut().ok_or(INVALID)?["local_input"] = json!(true);
        }
        self.remaining = remaining - 1;
        Ok(turn)
    }
}
