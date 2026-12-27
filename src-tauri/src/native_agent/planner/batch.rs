//! A local plan is a queue of proposals. Every observation and input goes
//! back through the session's approval path. Only the final, independent
//! image read can restart communication with the local model.
use super::*;
use crate::mcp_native::VisualBatch;

pub(super) fn rules(capacity: usize) -> String {
    format!(
        r#"For 1 to {capacity} predictable inputs in this same image you may instead propose one JSON object:
{{"run_plan":{{"app":"exact app name","steps":[{{"kind":"click","title":"Select Open","label":"Open","expect":{{"kind":"tree_text","text":"Ready"}}}}]}}}}
Every target must be an exact, unique, already visible line of text. Use only stable labels. Never supply numbers for targets, coordinates or code. Each step requires title, label, kind and expect. Use click, double_click, key or type with text for the latter two, or scroll with direction and optional pages. Expect tree_text with new visible text or screen_change without text. Mark sensitive actions risky:true. If any step depends on future content, propose just one ordinary action. Every read and input still needs consent. The local checker stops on any mismatch."#
    )
}

pub(super) struct Active {
    plan: VisualBatch,
    first: bool,
    pending_risk: Option<bool>,
}

impl Planner {
    pub(in crate::native_agent) fn enable_bar_plans(&mut self) {
        self.allow_batch = self.visual && !self.dry && matches!(self.destination, Destination::Local(_));
    }

    pub(super) fn batch_capacity(&self, remaining: usize) -> usize {
        // One initial OCR read, input + check per step, then one separately
        // approved image and one model turn to inspect the result.
        if self.allow_batch {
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
        if self.batch_capacity(remaining) == 0 || !self.visual || !matches!(self.destination, Destination::Local(_)) {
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
            first: true,
            pending_risk: None,
        });
        self.remaining = remaining - 1;
        Ok(read)
    }

    pub(in crate::native_agent) fn checking_plan(&self) -> bool {
        self.batch.is_some()
    }

    pub(in crate::native_agent) fn needs_origin(&self) -> bool {
        self.batch.as_ref().is_some_and(|b| b.first)
    }

    pub(in crate::native_agent) fn pending_risk(&self) -> Option<bool> {
        self.batch.as_ref()?.pending_risk
    }

    pub(in crate::native_agent) fn cancel_batch(&mut self) {
        self.batch = None;
    }

    pub(super) fn take_batch_input(&mut self) -> Result<(), &'static str> {
        let batch = self.batch.as_mut().ok_or(INVALID)?;
        batch.pending_risk.take().ok_or(INVALID)?;
        Ok(())
    }

    pub(in crate::native_agent) fn local_check(
        &mut self,
        text: &str,
        initial: Option<(u64, [u8; 32])>,
        cancelled: &AtomicBool,
    ) -> Result<Turn, &'static str> {
        self.check_budget()?;
        let remaining = std::mem::take(&mut self.remaining);
        let mut batch = self.batch.take().ok_or(INVALID)?;
        if interrupted(cancelled) {
            return Err(STOPPED);
        }
        if !self.visual || !self.allow_batch || batch.pending_risk.is_some() || batch.first != initial.is_some() {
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
        let next = batch.plan.observe(text, initial)?;
        pending["feedback"] = json!(if batch.first {
            "Plan targets checked locally."
        } else {
            "Plan step checked locally."
        });
        let turn = if let Some((action, risky)) = next {
            if action["app"] != pending["action"]["app"]
                || action.get("element").is_none()
                || !super::super::desktop::Desktop::supports(&action)
            {
                return Err(INVALID);
            }
            batch.first = false;
            batch.pending_risk = Some(risky);
            self.batch = Some(batch);
            Turn::Action(action)
        } else {
            Turn::Action(json!({"version":1,"kind":"read","app":pending["action"]["app"],"view":"image"}))
        };
        self.conversation.check(&turn, remaining)?;
        if self.batch.is_some() {
            self.conversation.history.back_mut().ok_or(INVALID)?["local_input"] = json!(true);
        }
        self.remaining = remaining - 1;
        Ok(turn)
    }
}
