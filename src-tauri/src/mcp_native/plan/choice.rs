//! Preflight every branch. The adviser can only return an index into this fixed list.
use super::{only, picture, text, tree, Next, Plan, Query, Stage, Step};
use crate::mcp_native::scrub::Scrubber;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub(super) enum Item {
    Action(Step),
    Visual(Choice),
}

pub(super) struct Choice {
    goal: String,
    options: Vec<(String, Step)>,
}

fn folded(s: &str) -> String {
    // Include Unicode expansions, e.g. upper/lower variants of sharp S and ligatures.
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .to_uppercase()
        .chars()
        .flat_map(char::to_lowercase)
        .collect()
}

fn echoes(description: &str, input: &str, typed: bool) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    !input.is_empty()
        && description.match_indices(input).any(|(i, _)| {
            (typed && input.chars().count() >= 3)
                || (!description[..i].chars().next_back().is_some_and(word)
                    && !description[i + input.len()..].chars().next().is_some_and(word))
        })
}

pub(super) fn parse(app: &str, raw: &[Value], allow: bool, scrub: &Scrubber) -> Option<(Vec<Item>, Vec<String>)> {
    let mut inputs = Vec::new();
    let mut parse_step = |item: &Value| {
        let step = Step::parse(app, item)?;
        if matches!(step.kind.as_str(), "type" | "key") {
            inputs.push((folded(item["text"].as_str()?), step.kind == "type"));
        }
        Some(step)
    };
    let mut choices = 0;
    let mut descriptions = Vec::new();
    let mut items = Vec::with_capacity(raw.len());
    for item in raw {
        if item["kind"] != "choose" {
            items.push(Item::Action(parse_step(item)?));
            continue;
        }
        choices += 1;
        if !allow || choices > 4 || !only(item, &["kind", "goal", "options"]) {
            return None;
        }
        let goal = text(&item["goal"], 240)?;
        descriptions.push(goal);
        let options = item["options"].as_array()?;
        if !(2..=6).contains(&options.len()) {
            return None;
        }
        let mut branches = Vec::with_capacity(options.len());
        let mut conditions = std::collections::HashSet::with_capacity(options.len());
        for option in options {
            let when = text(&option["when"], 180)?;
            let action = parse_step(&option["action"])?;
            if !only(option, &["when", "action"]) || action.expected.is_none() || !conditions.insert(folded(when)) {
                return None;
            }
            descriptions.push(when);
            branches.push((when.to_owned(), action));
        }
        items.push(Item::Visual(Choice {
            goal: goal.to_owned(),
            options: branches,
        }));
    }
    for description in descriptions {
        if !tree::printable(description) || scrub.text(description) != description {
            return None;
        }
        if !inputs.is_empty() {
            let normalized = folded(description);
            if inputs.iter().any(|(input, typed)| echoes(&normalized, input, *typed)) {
                return None;
            }
        }
    }
    Some((
        items,
        inputs
            .into_iter()
            .filter_map(|(input, typed)| typed.then_some(input))
            .collect(),
    ))
}

impl Choice {
    pub(super) fn request(&self) -> Value {
        let options: Vec<_> = self
            .options
            .iter()
            .map(|(when, step)| json!({"kind":step.kind,"when":when}))
            .collect();
        json!({"goal":self.goal, "options":options})
    }

    pub(super) fn take(&mut self, number: usize) -> Option<Step> {
        (1..=self.options.len())
            .contains(&number)
            .then(|| self.options.swap_remove(number - 1).1)
    }
}

impl Plan {
    pub(super) fn capture(&mut self, stage: Stage) -> Next {
        self.stage = stage;
        Next::Step {
            title: "Check the app window for a visual choice".into(),
            code: format!("computer.app({}).read(view=\"image\")", json!(self.app)),
            risky: false,
        }
    }

    pub(super) fn fingerprint(&self, reply: &Value) -> Option<picture::Fingerprint> {
        let observed = self.before.as_ref()?;
        let frame = picture::fingerprint(reply, &self.app, observed.window)?;
        // Compare the PNG itself against the approved OCR source both
        // before asking Vision and again after receiving its choice.
        if let Some(digest) = observed.visual {
            return (digest == frame.sha256 && frame.title.is_empty()).then_some(frame);
        }
        observed.matches_caption(&frame.title).then_some(frame)
    }

    pub(super) fn choose(&mut self, reply: &Value) -> Next {
        let Some(frame) = self.fingerprint(reply) else {
            return Next::Done(self.report(Some("vision_window_unavailable")));
        };
        let Item::Visual(choice) = &self.steps[self.records.len()] else {
            return Next::Done(self.interrupted());
        };
        self.stage = Stage::Selecting(frame);
        Next::Ask {
            query: Query::Vision,
            fields: choice.request(),
            until: Instant::now() + Duration::from_secs(9),
        }
    }

    pub(super) fn selected(&mut self, reply: &Value, frame: picture::Fingerprint) -> Next {
        let item = &mut self.steps[self.records.len()];
        let Item::Visual(choice) = item else {
            return Next::Done(self.interrupted());
        };
        let Some(index) = reply["choice"].as_u64().and_then(|n| usize::try_from(n).ok()) else {
            return Next::Done(self.report(Some("vision_unavailable")));
        };
        if index == 0 {
            return Next::Done(self.report(Some("vision_abstained")));
        }
        let Some(mut step) = choice.take(index) else {
            return Next::Done(self.report(Some("vision_unavailable")));
        };
        if !self.before.as_ref().is_some_and(|obs| obs.bind(&mut step)) {
            return Next::Done(self.report(Some("element_label")));
        }
        *item = Item::Action(step);
        self.hints.choice = Some(index);
        self.capture(Stage::Recapture(frame))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_only_choices_still_scrub_descriptions_and_reject_equivalent_conditions() {
        let action = json!({"kind":"click","element":1,"label":"Open","title":"Open",
            "expect":{"kind":"tree_text","text":"Opened"}});
        let check = |goal: &str, when: &str| {
            let choice = json!({"kind":"choose","goal":goal,"options":[
                {"when":"Straße","action":action}, {"when":when,"action":action}
            ]});
            parse("Notes", &[choice], true, &Scrubber::fixture()).is_some()
        };
        assert!(check("Pick one", "Other"));
        assert!(!check("Pick one", "STRASSE"));
        assert!(!check("Open /home/example/private/report.txt", "Other"));
        assert!(!check("Pick one", "Open /home/example/private/report.txt"));
    }
}
