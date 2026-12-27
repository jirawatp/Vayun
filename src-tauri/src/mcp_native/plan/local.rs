//! Checked proposals for the local visual planner. The session owns
//! permissions, reads and input. This object has no desktop or transport.
use super::{action, only, text, tree, Observation, Step};
use serde_json::Value;

const INVALID: &str = "The plan no longer matches the approved window. Review the task before continuing.";
const UNVERIFIED: &str = "An input may have run. Its result could not be verified. Review the task before continuing.";

// Keep this small in the planner. Take the complete state on every
// transition so a failure or completion cannot issue another proposal.
pub(crate) struct VisualBatch(Option<Box<Batch>>);

struct Batch {
    app: String,
    steps: std::vec::IntoIter<Step>,
    check: Option<(Observation, Option<String>)>,
}

fn safe_field(s: &str) -> bool {
    s.len() <= 4 * 500
        && tree::printable(s)
        && !s.to_ascii_lowercase().contains("data:image/")
        && !s.contains("iVBORw0KGgo")
        && !s.contains("/9j/")
}

fn parse_step(value: &Value, app: &str) -> Option<Step> {
    let fields = value.as_object()?;
    if !matches!(
        value["kind"].as_str()?,
        "click" | "double_click" | "key" | "type" | "scroll"
    ) || fields.contains_key("element")
        || value["label"].as_str()?.contains('|')
    {
        return None;
    }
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
            "pages" if field.is_number() => {}
            "kind" | "title" | "label" | "text" | "direction" => {
                let s = field.as_str()?;
                if !safe_field(s) || (key != "text" && s.trim() != s) {
                    return None;
                }
            }
            _ => return None,
        }
    }
    // Reuse MCP's kind-specific grammar. Zero cannot name a visual row
    // and is replaced only after matching the approved OCR observations.
    let mut item = value.clone();
    item["element"] = 0.into();
    Step::parse(app, &item)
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
        }))))
    }

    /// Retain the strongest warning from the owning session before
    /// discarding model-supplied titles. No model text becomes a prompt.
    pub(crate) fn flag_sensitive(&mut self, sensitive: fn(&str) -> bool) {
        if let Some(batch) = self.0.as_mut() {
            for step in batch.steps.as_mut_slice() {
                step.risky |= sensitive(&step.title) || step.target.as_ref().is_some_and(|(_, label)| sensitive(label));
            }
        }
    }

    /// The first approved OCR read must reproduce the exact frame shown
    /// to the model. Later reads verify one completed input at a time.
    pub(crate) fn observe(
        &mut self,
        text: &str,
        initial: Option<(u64, [u8; 32])>,
    ) -> Result<Option<(Value, bool)>, &'static str> {
        let mut batch = self.0.take().ok_or(INVALID)?;
        let observed = match (batch.check.take(), initial) {
            (None, Some((serial, digest))) => {
                let first = Observation::local_visual(text, &batch.app, serial).ok_or(INVALID)?;
                if first.visual != Some(digest) {
                    return Err(INVALID);
                }
                first
            }
            (Some((before, expected)), None) => {
                let after = Observation::local_visual(text, &batch.app, before.window).ok_or(UNVERIFIED)?;
                if !before.changed(&after, expected.as_deref()) {
                    return Err(UNVERIFIED);
                }
                after
            }
            _ => return Err(INVALID),
        };
        // Bind all targets before the first proposal. A disappearing,
        // reordered or newly ambiguous row invalidates the rest of the batch.
        if !batch.steps.as_mut_slice().iter_mut().all(|s| observed.bind_local(s)) {
            return Err(INVALID);
        }
        let Some(step) = batch.steps.next() else {
            return Ok(None);
        };
        let (id, _) = step.target.ok_or(INVALID)?;
        let mut proposal = action::decode(&step.code).ok_or(INVALID)?;
        proposal["element"] = id.into();
        batch.check = Some((observed, step.expected));
        self.0 = Some(batch);
        Ok(Some((proposal, step.risky)))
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

    fn click(label: &str) -> Value {
        json!({"kind":"click", "title":"Select item", "label":label, "expect":{"kind":"screen_change"}})
    }

    fn plan(steps: Vec<Value>) -> Value {
        json!({"app":"Notes","steps":steps})
    }

    fn batch(steps: Vec<Value>) -> VisualBatch {
        VisualBatch::parse(&plan(steps), "Notes", 7).unwrap()
    }

    #[test]
    fn proposals_use_bound_rows_and_require_a_changed_frame_even_after_the_last_input() {
        let mut second = click("Open");
        second["kind"] = json!("double_click");
        second["expect"] = json!({"kind":"tree_text","text":"Saved"});
        let mut b = batch(vec![click("Search"), second]);
        for (byte, first, kind, id) in [(0xaa, INITIAL, "click", 1), (0xbb, None, "double_click", 3)] {
            let (data, risky) = b.observe(&frame(byte, ROWS), first).unwrap().unwrap();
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
            let (action, flagged) = batch(vec![input])
                .observe(&frame(0xaa, ROWS), INITIAL)
                .unwrap()
                .unwrap();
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
            assert!(
                b.observe(&frame(0xaa, &format!("4 visual {label}")), INITIAL)
                    .unwrap()
                    .unwrap()
                    .1
            );
        }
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
