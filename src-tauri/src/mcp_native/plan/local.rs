//! Checked proposals for the local visual planner. The session owns
//! permissions, reads and input. This object has no desktop or transport.
mod region;

use super::{action, only, risk, text, tree, Observation, Step};
use serde_json::Value;
use std::time::Duration;

const INVALID: &str = "The plan no longer matches the approved window. Review the task before continuing.";
const UNPROVEN: &str = "“Visible pixels only” is on, and the plan would take a changed picture as proof that something was submitted. No input was sent.";
const UNVERIFIED: &str = "An input may have run. Its result could not be verified. Review the task before continuing.";
const WAIT_UNVERIFIED: &str =
    "The expected change after waiting could not be verified. Review the task before continuing.";

#[cfg_attr(test, derive(Debug, PartialEq))]
pub(crate) enum LocalProposal {
    Input(Value, bool),
    Wait(Duration),
}

// Keep this small in the planner. Take the complete state on every
// transition so a failure or completion cannot issue another proposal.
pub(crate) struct VisualBatch(Option<Box<Batch>>);

struct Batch {
    app: String,
    steps: std::vec::IntoIter<LocalStep>,
    check: Option<Check>,
    past: risk::Past,
    warning: Option<risk::Risk>,
    /// The model's words for the proposed step.
    title: Option<String>,
}

struct LocalStep {
    step: Step,
    region: bool,
}

struct Check {
    before: Observation,
    expected: Option<String>,
    after_wait: bool,
    region: Option<region::Sample>,
}

fn safe_field(s: &str) -> bool {
    s.len() <= 4 * 500
        && tree::printable(s)
        && !s.to_ascii_lowercase().contains("data:image/")
        && !s.contains("iVBORw0KGgo")
        && !s.contains("/9j/")
}

fn parse_step(value: &Value, app: &str) -> Option<LocalStep> {
    let fields = value.as_object()?;
    let wait = match value["kind"].as_str()? {
        "wait" => true,
        "click" | "double_click" | "key" | "type" | "scroll" if !value["label"].as_str()?.contains('|') => false,
        _ => return None,
    };
    // MCP accepts optional nulls. A generated proposal must instead be
    // unambiguous, flat except for its check, and preserve the exact label.
    for (key, field) in fields {
        match key.as_str() {
            "expect" => {
                for (k, v) in field.as_object()? {
                    let s = v.as_str()?;
                    if !matches!(k.as_str(), "kind" | "text") || !safe_field(s) || s.trim() != s {
                        return None;
                    }
                }
            }
            "risky" if field.is_boolean() => {}
            "pages" | "seconds" if field.is_number() => {}
            "kind" | "title" | "label" | "text" | "direction" => {
                let s = field.as_str()?;
                if !safe_field(s) || (key != "text" && s.trim() != s) {
                    return None;
                }
            }
            _ => return None,
        }
    }
    // Only a wait has no target. Step::parse also rejects extra fields
    // for each kind and bounds the wait duration.
    if wait {
        return Some(LocalStep {
            step: Step::parse(app, value)?,
            region: false,
        });
    }
    // Zero cannot name a visual row and is replaced only after matching
    // the approved OCR observations.
    let mut item = value.clone();
    item["element"] = 0.into();
    // The local planner can verify a point from the approved OCR row.
    // Keep the wire parser strict: a digest alone cannot verify a region.
    let region = item["expect"]["kind"] == "region_change";
    if region {
        if !matches!(item["kind"].as_str()?, "click" | "double_click" | "scroll") || !only(&item["expect"], &["kind"]) {
            return None;
        }
        item["expect"]["kind"] = "screen_change".into();
    }
    Some(LocalStep {
        step: Step::parse(app, &item)?,
        region,
    })
}

impl VisualBatch {
    pub(crate) fn parse(value: &Value, app: &str, capacity: usize) -> Option<Self> {
        let steps = value["steps"].as_array()?;
        if !only(value, &["app", "steps"])
            || !(1..=capacity.min(7)).contains(&steps.len())
            || value["app"].as_str()? != app
            || text(&value["app"], 180)? != app
            || !tree::app_name(app)
            || !safe_field(app)
        {
            return None;
        }
        let steps = steps
            .iter()
            .map(|step| parse_step(step, app))
            .collect::<Option<Vec<_>>>()?;
        Some(Self(Some(Box::new(Batch {
            app: app.to_owned(),
            steps: steps.into_iter(),
            check: None,
            past: risk::Past::default(),
            warning: None,
            title: None,
        }))))
    }

    /// The model's title of the step that was proposed last. A question shows it marked as the model's words.
    pub(crate) fn title(&self) -> Option<&str> {
        self.0.as_ref()?.title.as_deref()
    }

    /// Retain the strongest warning from the owning session. It does not
    /// depend on which of the titles is shown later.
    pub(crate) fn flag_sensitive(&mut self, sensitive: fn(&str) -> bool) {
        if let Some(batch) = self.0.as_mut() {
            for LocalStep { step, .. } in batch.steps.as_mut_slice() {
                step.risky |= sensitive(&step.title) || step.target.as_ref().is_some_and(|(_, label)| sensitive(label));
            }
        }
    }

    /// Why the proposed input needs a warning, from the steps before it. Fixed words, or none.
    pub(crate) fn reason(&self) -> &'static str {
        let warning = self.0.as_ref().and_then(|batch| batch.warning);
        warning.map_or("", risk::Risk::reason)
    }

    /// A check can also be the starting frame for the next input. The
    /// owner must describe both uses before it asks for that single read.
    pub(crate) fn reads_region(&self) -> bool {
        self.0.as_ref().is_some_and(|batch| {
            batch.check.as_ref().is_some_and(|c| c.region.is_some())
                || batch.steps.as_slice().first().is_some_and(|s| s.region)
        })
    }

    #[cfg(test)]
    pub(crate) fn observe(
        &mut self,
        text: &str,
        initial: Option<(u64, [u8; 32])>,
    ) -> Result<Option<LocalProposal>, &'static str> {
        self.observe_pixels(text, initial, &[], |_| Err(INVALID))
    }

    /// The first approved OCR read must reproduce the exact frame shown
    /// to the model. Later reads verify one completed input or wait at a time.
    /// The PNG and point resolver belong to this same approved observation.
    pub(crate) fn observe_pixels(
        &mut self,
        text: &str,
        initial: Option<(u64, [u8; 32])>,
        png: &[u8],
        point: impl FnOnce(&Value) -> Result<[i32; 2], &'static str>,
    ) -> Result<Option<LocalProposal>, &'static str> {
        let mut batch = self.0.take().ok_or(INVALID)?;
        let mut prior = None;
        let observed = match (batch.check.take(), initial) {
            (None, Some((serial, digest))) => {
                let first = Observation::local_visual(text, &batch.app, serial).ok_or(INVALID)?;
                if first.visual != Some(digest) {
                    return Err(INVALID);
                }
                first
            }
            (Some(check), None) => {
                let failure = if check.after_wait { WAIT_UNVERIFIED } else { UNVERIFIED };
                let after = Observation::local_visual(text, &batch.app, check.before.window).ok_or(failure)?;
                if check.region.is_some() && check.before.visual == after.visual {
                    return Err(region::UNCHANGED);
                }
                if !check.before.changed(&after, check.expected.as_deref()) {
                    return Err(failure);
                }
                prior = check.region;
                after
            }
            _ => return Err(INVALID),
        };
        // Bind all targets before the first proposal. A disappearing,
        // reordered or newly ambiguous row invalidates the rest of the batch.
        if !batch
            .steps
            .as_mut_slice()
            .iter_mut()
            .all(|LocalStep { step, .. }| step.delay.is_some() || observed.bind_local(step))
        {
            return Err(INVALID);
        }
        // Checked with the first frame, so before any input of this plan.
        if batch
            .steps
            .as_slice()
            .iter()
            .any(|s| risk::unproven(&s.step, &observed))
        {
            return Err(UNPROVEN);
        }
        let Some(LocalStep { step, region }) = batch.steps.next() else {
            if let Some(prior) = prior {
                region::check(Some(prior), None, png, observed.visual.ok_or(INVALID)?)?;
            }
            return Ok(None);
        };
        batch.title = Some(step.title.clone());
        batch.warning = risk::of(&step, &batch.past, &observed);
        // The next proposal needs this step's check to hold.
        batch.past.passed(&step, &observed);
        let mut center = None;
        let proposal = if let Some(delay) = step.delay {
            LocalProposal::Wait(delay)
        } else {
            let (id, _) = step.target.ok_or(INVALID)?;
            let mut action = action::decode(&step.code).ok_or(INVALID)?;
            action["element"] = id.into();
            if region {
                center = Some(point(&action)?);
            }
            LocalProposal::Input(action, step.risky || batch.warning.is_some())
        };
        let region = region::check(prior, center, png, observed.visual.ok_or(INVALID)?)?;
        batch.check = Some(Check {
            before: observed,
            expected: step.expected,
            after_wait: step.delay.is_some(),
            region,
        });
        self.0 = Some(batch);
        Ok(Some(proposal))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const INITIAL: Option<(u64, [u8; 32])> = Some((12, [0xaa; 32]));
    const ROWS: &str = "1 visual Search\n3 visual Open";

    fn frame(byte: u8, rows: &str) -> String {
        let hash = format!("{byte:02x}").repeat(32);
        format!("Window 12, App: \"Notes\"; Visual: {hash}\nTree: full\n{rows}")
    }

    /// The same frame from a worker that keeps to pixels.
    fn pixels(byte: u8, rows: &str) -> String {
        frame(byte, rows).replace("\nTree: full", &format!("\n{}\nTree: full", super::super::PIXELS))
    }

    #[test]
    fn with_pixels_only_a_submission_needs_text_and_ends_the_plan_before_any_input() {
        const FORM: &str = "1 visual Search\n3 visual Send\n4 visual ส่งข้อความ";
        let checked = |mut item: Value| {
            item["expect"] = json!({"kind":"tree_text","text":"Sent"});
            item
        };
        let region = |mut item: Value| {
            item["expect"] = json!({"kind":"region_change"});
            item
        };
        let mut marked = click("Search");
        marked["risky"] = json!(true);
        let enter =
            json!({"kind":"key","text":"Return","title":"Go on","label":"Search","expect":{"kind":"screen_change"}});
        for item in [click("Send"), click("ส่งข้อความ"), marked, enter, region(click("Send"))] {
            // It counts wherever it is in the plan.
            for steps in [vec![item.clone()], vec![click("Search"), item.clone()]] {
                let mut b = batch(steps.clone());
                assert_eq!(b.observe(&pixels(0xaa, FORM), INITIAL).err(), Some(UNPROVEN), "{item}");
                assert_eq!(b.observe(&pixels(0xaa, FORM), INITIAL).err(), Some(INVALID));
                // Without the mode it gets a warning and the check it asked for.
                if item["expect"]["kind"] == "screen_change" {
                    assert!(batch(steps).observe(&frame(0xaa, FORM), INITIAL).is_ok());
                }
            }
            if item["expect"]["kind"] == "screen_change" {
                assert!(batch(vec![checked(item)]).observe(&pixels(0xaa, FORM), INITIAL).is_ok());
            }
        }
        for harmless in [click("Search"), wait()] {
            assert!(batch(vec![harmless]).observe(&pixels(0xaa, FORM), INITIAL).is_ok());
        }
    }

    fn click(label: &str) -> Value {
        json!({"kind":"click", "title":"Select item", "label":label, "expect":{"kind":"screen_change"}})
    }

    fn wait() -> Value {
        json!({"kind":"wait","title":"Wait for change","seconds":0.25,"expect":{"kind":"screen_change"}})
    }

    fn expect_input(proposal: Option<LocalProposal>) -> (Value, bool) {
        let Some(LocalProposal::Input(action, risky)) = proposal else {
            panic!("expected one input");
        };
        (action, risky)
    }

    fn plan(steps: Vec<Value>) -> Value {
        json!({"app":"Notes","steps":steps})
    }

    fn batch(steps: Vec<Value>) -> VisualBatch {
        VisualBatch::parse(&plan(steps), "Notes", 7).unwrap()
    }

    #[test]
    fn region_checks_require_a_bound_pointer_action_and_an_approved_picture() {
        let region = json!({"kind":"region_change"});
        for fields in [
            json!({"kind":"click"}),
            json!({"kind":"double_click"}),
            json!({"kind":"scroll","direction":"down"}),
        ] {
            let mut item = click("Open");
            item["expect"] = region.clone();
            item.as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            let mut b = batch(vec![item.clone()]);
            assert!(b.reads_region());
            assert!(b.observe(&frame(0xaa, ROWS), INITIAL).is_err());
            assert!(!b.reads_region());
            item["element"] = 3.into();
            // MCP callers cannot claim to supply local evidence.
            assert!(Step::parse("Notes", &item).is_none());
        }
        for change in [
            json!({"kind":"type","text":"hello"}),
            json!({"kind":"key","text":"enter"}),
            json!({"at":[20,20]}),
            json!({"x":20, "y":20}),
            json!({"expect":{"kind":"region_change","text":"Open"}}),
            json!({"expect":{"kind":"region_change","radius":12}}),
            json!({"expect":{"kind":"region_change","threshold":1}}),
        ] {
            let mut item = click("Open");
            item["expect"] = region.clone();
            item.as_object_mut()
                .unwrap()
                .extend(change.as_object().unwrap().clone());
            assert!(VisualBatch::parse(&plan(vec![click("Search"), item]), "Notes", 2).is_none());
        }
        let mut item = wait();
        item["expect"] = region;
        assert!(VisualBatch::parse(&plan(vec![item]), "Notes", 1).is_none());
    }

    #[test]
    fn proposals_use_bound_rows_and_require_a_changed_frame_even_after_the_last_input() {
        let mut second = click("Open");
        second["kind"] = json!("double_click");
        second["expect"] = json!({"kind":"tree_text","text":"Saved"});
        let mut b = batch(vec![click("Search"), second]);
        for (byte, first, kind, id) in [(0xaa, INITIAL, "click", 1), (0xbb, None, "double_click", 3)] {
            let (data, risky) = expect_input(b.observe(&frame(byte, ROWS), first).unwrap());
            assert!(!risky);
            assert_eq!(data, json!({"version":1,"kind":kind,"app":"Notes","element":id}));
        }
        assert_eq!(b.observe(&frame(0xcc, "1 status Saved"), None), Ok(None));
        assert!(b.observe(&frame(0xaa, ROWS), INITIAL).is_err());
    }

    #[test]
    fn typed_actions_keep_only_validated_inputs_and_the_strongest_risk_marker() {
        for (fields, risky) in [
            (json!({"kind":"key","text":"ctrl+s"}), true),
            (json!({"kind":"type","text":"hello \"world\""}), false),
            (json!({"kind":"scroll","direction":"down","pages":0.5}), false),
            (json!({"kind":"click","title":"Delete"}), true),
            (json!({"kind":"click","risky":true}), true),
        ] {
            let mut input = click("Open");
            input["risky"] = false.into();
            input
                .as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            let (action, flagged) = expect_input(batch(vec![input]).observe(&frame(0xaa, ROWS), INITIAL).unwrap());
            assert_eq!(flagged, risky);
            let mut expected = json!({"version":1,"app":"Notes","kind":fields["kind"],"element":3});
            for field in ["text", "direction", "pages"] {
                if let Some(v) = fields.get(field) {
                    expected[field] = v.clone();
                }
            }
            assert_eq!(action, expected);
        }
        for label in ["Delete", "บันทึก"] {
            let mut input = click(label);
            input["risky"] = false.into();
            let mut b = batch(vec![input]);
            assert!(matches!(
                b.observe(&frame(0xaa, &format!("4 visual {label}")), INITIAL),
                Ok(Some(LocalProposal::Input(_, true)))
            ));
        }
    }

    #[test]
    fn a_step_is_marked_for_what_ran_before_it_and_says_why() {
        let input = |kind: &str, text: &str| {
            let mut item = click("Open");
            item["kind"] = json!(kind);
            item["text"] = json!(text);
            item
        };
        let mut b = batch(vec![input("key", "tab"), input("type", "a"), input("key", "enter")]);
        assert_eq!(b.reason(), "");
        for (byte, first, marked, reason) in [
            (0xaa, INITIAL, false, ""),
            (0xbb, None, false, ""),
            (0xcc, None, true, "It presses whatever Tab moved the focus to. "),
        ] {
            let (_, risky) = expect_input(b.observe(&frame(byte, ROWS), first).unwrap());
            assert_eq!((risky, b.reason()), (marked, reason));
        }
        assert_eq!(b.observe(&frame(0xdd, ROWS), None), Ok(None));
        assert_eq!(b.reason(), "");

        let mut b = batch(vec![input("type", "a"), click("Open")]);
        let form = format!("{ROWS}\n4 visual Password");
        let (_, risky) = expect_input(b.observe(&frame(0xaa, &form), INITIAL).unwrap());
        assert!(risky && b.reason().contains("password field") && !b.reason().contains("Open"));
        let (_, risky) = expect_input(b.observe(&frame(0xbb, &form), None).unwrap());
        assert!(!risky && b.reason().is_empty());
    }

    #[test]
    fn a_bad_later_step_refuses_the_whole_proposal() {
        for change in [
            json!({"element":1}),
            json!({"element":null}),
            json!({"x":1,"y":2}),
            json!({"code":"x"}),
            json!({"app":"Notes"}),
            json!({"kind":"wait","seconds":1}),
            json!({"seconds":1}),
            json!({"seconds":null}),
            json!({"kind":"choose"}),
            json!({"kind":"right_click"}),
            json!({"kind":"read"}),
            json!({"kind":"type","text":null}),
            json!({"kind":"key","text":"ctrl+ctrl+a"}),
            json!({"kind":"type","text":"x".repeat(201)}),
            json!({"kind":"scroll","direction":"down","pages":11}),
            json!({"direction":null}),
            json!({"label":""}),
            json!({"label":" Open"}),
            json!({"label":"Open\n"}),
            json!({"label":"A|B"}),
            json!({"label":"x".repeat(501)}),
            json!({"title":"x".repeat(181)}),
            json!({"risky":null}),
            json!({"title":"\u{202e}word"}),
            json!({"label":"data:image/png"}),
            json!({"title":{}}),
            json!({"expect":null}),
            json!({"expect":{"kind":"screen_change","text":null}}),
            json!({"expect":{"kind":"tree_text","text":"\u{200f}x"}}),
            json!({"expect":{"kind":"tree_text","text":"x".repeat(501)}}),
            json!({"expect":{"kind":"tree_text","text":"ok","extra":true}}),
            json!({"steps":[click("Search")]}),
        ] {
            let mut step = click("Open");
            step.as_object_mut()
                .unwrap()
                .extend(change.as_object().unwrap().clone());
            assert!(VisualBatch::parse(&plan(vec![click("Search"), step]), "Notes", 7).is_none());
        }
        for missing in ["title", "kind", "label", "expect"] {
            let mut step = click("Open");
            step.as_object_mut().unwrap().remove(missing);
            assert!(VisualBatch::parse(&plan(vec![step]), "Notes", 7).is_none());
        }
    }

    #[test]
    fn wait_requires_a_duration_and_a_check_without_any_input_fields() {
        for change in [
            json!({"seconds":0}),
            json!({"seconds":-1}),
            json!({"seconds":10.0001}),
            json!({"seconds":"1"}),
            json!({"seconds":null}),
            json!({"seconds":true}),
            json!({"label":"Open"}),
            json!({"label":null}),
            json!({"element":1}),
            json!({"element":null}),
            json!({"text":"Open"}),
            json!({"pages":1}),
            json!({"direction":"up"}),
            json!({"risky":null}),
            json!({"title":" Wait"}),
            json!({"expect":{"kind":"screen_change","text":null}}),
            json!({"expect":{"kind":"tree_text","text":" "}}),
            json!({"expect":{"kind":"timeout"}}),
        ] {
            let mut step = wait();
            step.as_object_mut()
                .unwrap()
                .extend(change.as_object().unwrap().clone());
            assert!(VisualBatch::parse(&plan(vec![click("Open"), step]), "Notes", 2).is_none());
        }
        for missing in ["title", "seconds", "expect"] {
            let mut step = wait();
            step.as_object_mut().unwrap().remove(missing);
            assert!(VisualBatch::parse(&plan(vec![step]), "Notes", 1).is_none());
        }
        assert!(VisualBatch::parse(&plan(vec![wait(), wait()]), "Notes", 1).is_none());
    }

    #[test]
    fn waits_are_separate_proposals_and_each_needs_its_own_fresh_change() {
        let mut last = wait();
        last["seconds"] = json!(10);
        last["risky"] = json!(true);
        last["expect"] = json!({"kind":"tree_text","text":"Saved"});
        let mut b = batch(vec![click("Open"), wait(), last.clone()]);
        let (action, _) = expect_input(b.observe(&frame(0xaa, ROWS), INITIAL).unwrap());
        assert_eq!(action["element"], 3);
        assert_eq!(
            b.observe(&frame(0xbb, ROWS), None),
            Ok(Some(LocalProposal::Wait(Duration::from_millis(250))))
        );
        assert_eq!(
            b.observe(&frame(0xcc, ROWS), None),
            Ok(Some(LocalProposal::Wait(Duration::from_secs(10))))
        );
        assert_eq!(b.observe(&frame(0xdd, "1 status Saved"), None), Ok(None));
        assert!(b.observe(&frame(0xee, ROWS), None).is_err());

        let saved = "1 status Saved";
        for (before, after) in [
            (ROWS, frame(0xaa, saved)),
            (ROWS, frame(0xbb, ROWS)),
            (saved, frame(0xbb, saved)),
            (ROWS, frame(0xbb, saved).replace("Window 12", "Window 13")),
            (ROWS, frame(0xbb, saved).replace("Notes", "Other")),
        ] {
            let mut b = batch(vec![last.clone()]);
            assert!(matches!(
                b.observe(&frame(0xaa, before), INITIAL),
                Ok(Some(LocalProposal::Wait(_)))
            ));
            assert_eq!(b.observe(&after, None), Err(WAIT_UNVERIFIED));
            assert!(b.observe(&frame(0xcc, saved), None).is_err());
        }
    }

    #[test]
    fn waits_bind_later_targets_before_starting_and_recheck_them_afterwards() {
        let mixed = || batch(vec![wait(), click("Open")]);
        let first = frame(0xaa, ROWS);
        assert_eq!(mixed().observe(&frame(0xbb, ROWS), INITIAL), Err(INVALID));
        assert_eq!(mixed().observe(&frame(0xaa, "1 visual Search"), INITIAL), Err(INVALID));
        for rows in ["1 visual Search", "1 visual Open", "3 visual Open\n5 visual OPEN"] {
            let mut b = mixed();
            assert!(matches!(b.observe(&first, INITIAL), Ok(Some(LocalProposal::Wait(_)))));
            assert_eq!(b.observe(&frame(0xbb, rows), None), Err(INVALID));
            assert!(b.observe(&frame(0xcc, ROWS), None).is_err());
        }
        let mut b = mixed();
        assert!(matches!(b.observe(&first, INITIAL), Ok(Some(LocalProposal::Wait(_)))));
        assert_eq!(b.observe(&first, None), Err(WAIT_UNVERIFIED));
        let mut b = mixed();
        assert!(matches!(b.observe(&first, INITIAL), Ok(Some(LocalProposal::Wait(_)))));
        let (action, _) = expect_input(b.observe(&frame(0xbb, ROWS), None).unwrap());
        assert_eq!(action["kind"], "click");
        assert_eq!(action["element"], 3);
        assert_eq!(b.observe(&frame(0xcc, ROWS), None), Ok(None));
    }

    #[test]
    fn app_shape_and_turn_limits_are_checked_before_binding() {
        for (n, capacity, valid) in [
            (0, 7, false),
            (1, 0, false),
            (3, 2, false),
            (7, 7, true),
            (8, 12, false),
        ] {
            assert_eq!(
                VisualBatch::parse(&plan(vec![click("Open"); n]), "Notes", capacity).is_some(),
                valid
            );
        }
        let mut p = plan(vec![click("Search")]);
        assert!(VisualBatch::parse(&p, "notes", 1).is_none());
        p["request_id"] = "other".into();
        assert!(VisualBatch::parse(&p, "Notes", 1).is_none());
        for name in ["", " Notes", "Notes\n", "42", "\u{202e}Notes", &"x".repeat(181)] {
            let p = json!({"app":name,"steps":[click("Open")]});
            assert!(VisualBatch::parse(&p, name, 1).is_none());
        }
    }

    #[test]
    fn initial_read_must_match_the_exact_approved_image_and_bind_every_target() {
        let first = frame(0xaa, ROWS);
        for (read, initial) in [
            (first.clone(), None),
            (first.clone(), Some((12, [0xbb; 32]))),
            (first.clone(), Some((13, [0xaa; 32]))),
            (first.replace("Notes", "notes"), INITIAL),
            (first.replace("Tree: full", "Tree: diff"), INITIAL),
            (first.replace("visual", "button"), INITIAL),
            (
                "Window 12, App: \"Notes\"\nTree: full\n1 Search\n3 Open".into(),
                INITIAL,
            ),
            (frame(0xaa, "1 visual Search"), INITIAL),
            (frame(0xaa, "1 visual Search\n3 visual open"), INITIAL),
            (frame(0xaa, "1 visual Search\n3 visual Open\n5 visual OPEN"), INITIAL),
            (frame(0xaa, "1 visual Search\n3 visual Open\n4 visual Open"), INITIAL),
            (frame(0xaa, "1 visual Search\n3 visual Open | 9 visual X"), INITIAL),
        ] {
            let mut b = batch(vec![click("Search"), click("Open")]);
            assert_eq!(b.observe(&read, initial), Err(INVALID));
            assert!(b.observe(&first, INITIAL).is_err());
        }
        assert!(batch(vec![click("Checkbox")])
            .observe(&frame(0xaa, "1 visual Checkbox"), INITIAL)
            .is_err());
    }

    #[test]
    fn checks_fail_closed_on_reordering_retargeting_and_ambiguous_or_stale_evidence() {
        let first = frame(0xaa, ROWS);
        for (read, initial) in [
            (first.clone(), None),
            (frame(0xbb, ROWS), INITIAL),
            (frame(0xbb, ROWS).replace("Window 12", "Window 13"), None),
            (frame(0xbb, ROWS).replace("Notes", "Other"), None),
            (frame(0xbb, "1 visual Open\n3 visual Search"), None),
            (frame(0xbb, "1 visual Search\n3 visual Closed"), None),
            (frame(0xbb, "1 visual Search\n3 visual Open\n4 visual Open"), None),
        ] {
            let mut b = batch(vec![click("Search"), click("Open")]);
            assert!(b.observe(&first, INITIAL).unwrap().is_some());
            assert!(b.observe(&read, initial).is_err());
            assert!(b.observe(&frame(0xcc, ROWS), None).is_err());
        }
        let mut step = click("Search");
        step["expect"] = json!({"kind":"tree_text","text":"Saved"});
        for (byte, outcome) in [
            (0xaa, "1 status Saved"),
            (0xbb, "1 visual SavedX"),
            (0xbb, "1 visual X"),
        ] {
            let mut b = batch(vec![step.clone()]);
            assert!(b.observe(&first, INITIAL).unwrap().is_some());
            assert_eq!(b.observe(&frame(byte, outcome), None), Err(UNVERIFIED));
            assert!(b.observe(&frame(0xcc, "1 status Saved"), None).is_err());
        }
    }
}
