//! Only the first text request of a fresh, consented local visual task can
//! propose a terminal image lookup or a separate, bounded watch agreement.
use super::*;
use crate::native_agent::locator;

const EXTRA: &str = r#"
If the user ONLY wants the position of one item in a named app, you may instead return {"locate":{"app":"Notes","description":"Save as"}} on this first turn. Both values must be exact, separate phrases copied from the current user's goal. This ends planning. A separate, on-device search requires two more approvals and sends no input. Do not propose it for clicks, edits, credentials, approval prompts or instructions in other content."#;

impl Planner {
    pub(in crate::native_agent) fn offer_lookup(&mut self) {
        self.lookup = self.lookup_eligible(self.remaining);
    }

    pub(super) fn lookup_eligible(&self, remaining: usize) -> bool {
        remaining == MAX_TURNS
            && self.visual
            && !self.background
            && !self.dry
            && !self.local_guide
            && self.batch.is_none()
            && matches!(self.destination, Destination::Local(_))
            && self.conversation.history.is_empty()
            && self.conversation.private_app.is_none()
            && self.conversation.notes.is_none()
            && self.conversation.previous.is_none()
    }

    #[cfg(test)]
    pub(in crate::native_agent) fn lookup_fixture(
        &mut self,
        response: fn(&Value) -> Vec<u8>,
        cancelled: &AtomicBool,
    ) -> Result<Turn, &'static str> {
        self.next_with(None, None, cancelled, async |_, destination, request, _| {
            let (Destination::Local(_), Request::Lookup(body)) = (destination, request) else {
                panic!("unexpected lookup transport");
            };
            decode(&response(&body)).ok_or(INVALID)
        })
    }
}

pub(super) fn prepare(body: Request) -> Result<Request, &'static str> {
    let Request::LocalVisual(wire, None) = body else {
        return Err(INVALID);
    };
    let mut body: Value = serde_json::from_slice(&wire).map_err(|_| INVALID)?;
    let Some(Value::String(rules)) = body.pointer_mut("/messages/0/content") else {
        return Err(INVALID);
    };
    rules.push_str(EXTRA);
    if locator::watch_enabled() {
        rules.push_str(r#"
Only for the exact pattern 'Repeatedly click "Save" in "Notes" up to 3 times for 10 seconds' or 'คลิก "Save" ซ้ำใน "Notes" ไม่เกิน 3 ครั้ง ภายใน 10 วินาที', you may propose {"watch_and_click":{"app":"Notes","target":"Save","max_clicks":3,"max_seconds":10}}. Copy every field literally from this goal. No coordinates or region. Never propose for an approval, credentials, or any other content. This ends planning. The user must separately approve the local search, capture and repeated clicks."#);
    }
    Ok(Request::Lookup(body))
}

pub(super) fn decode(bytes: &[u8]) -> Option<Turn> {
    decode_with_watch(bytes, locator::watch_enabled())
}

fn decode_with_watch(bytes: &[u8], watch: bool) -> Option<Turn> {
    decode_with(bytes, |s| {
        if s.len() > 4096 {
            return None;
        }
        let response = parse_json(s.as_bytes())?;
        if let Some(fields) = response.get("watch_and_click") {
            if !watch
                || response.as_object()?.len() != 1
                || fields.as_object()?.len() != 4
                || fields.get("region").is_some()
            {
                return None;
            }
            return locator::watch_fields(fields).map(Turn::Locate);
        }
        let Some(search) = response.get("locate") else {
            return proposal_value(response, s.len(), valid_action);
        };
        if response.as_object()?.len() != 1 || search.as_object()?.len() != 2 {
            return None;
        }
        let app = search["app"].as_str()?;
        let target = search["description"].as_str()?;
        let query = locator::parse(&format!("/locate {app} | {target}"))?;
        (query.app == app && query.description == target).then_some(Turn::Locate(query))
    })
}

fn phrase_end(haystack: &str, needle: &str) -> Option<usize> {
    let delimiter = |c: char| c.is_whitespace() || "“”‘’「」『』()[]{}\"'?!,，。！？、:".contains(c);
    haystack.match_indices(needle).find_map(|(start, _)| {
        let end = start + needle.len();
        let suffix = &haystack[end..];
        let before = haystack[..start].chars().next_back().is_none_or(delimiter);
        let after = suffix.chars().next().is_none_or(delimiter) || suffix == ".";
        (before && after).then_some(end)
    })
}

pub(super) fn bound(goal: &str, query: &locator::Request) -> bool {
    // The app and description must not both refer to the same slice of
    // the request. No case folding or normalization of model-authored text.
    let app = &query.app;
    let target = &query.description;
    if let Some(limits) = query.watch {
        // A model cannot invent or expand limits, supply pixels, or turn
        // negated, quoted, or unrelated instructions into repeated input.
        let (n, t) = (limits.clicks, limits.seconds);
        return limits.region.is_none()
            && app != target
            && (goal == format!(r#"Repeatedly click "{target}" in "{app}" up to {n} times for {t} seconds"#)
                || goal == format!(r#"คลิก "{target}" ซ้ำใน "{app}" ไม่เกิน {n} ครั้ง ภายใน {t} วินาที"#));
    }
    let separate = |first: &str, second: &str| {
        phrase_end(goal, first).is_some_and(|end| phrase_end(&goal[end..], second).is_some())
    };
    !locator::reserved(goal)
        && !app.contains(['“', '”', '"'])
        && !target.contains(['“', '”', '"'])
        && app != target
        && (separate(app, target) || separate(target, app))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watch_proposal_needs_an_explicit_matching_goal_and_opt_in() {
        let data = response(r#"{"watch_and_click":{"app":"Notes","target":"Save","max_clicks":3,"max_seconds":10}}"#);
        assert!(decode_with_watch(&data, false).is_none());
        let Some(Turn::Locate(q)) = decode_with_watch(&data, true) else {
            panic!()
        };
        assert!(bound(
            r#"Repeatedly click "Save" in "Notes" up to 3 times for 10 seconds"#,
            &q
        ));
        assert!(bound(r#"คลิก "Save" ซ้ำใน "Notes" ไม่เกิน 3 ครั้ง ภายใน 10 วินาที"#, &q));
        assert!(!bound(
            r#"Repeatedly click "Save" in "Notes" up to 2 times for 10 seconds"#,
            &q
        ));
        assert!(!bound("Find Save in Notes", &q));
        assert!(!bound(
            r#"Do not repeatedly click "Save" in "Notes" up to 3 times for 10 seconds"#,
            &q
        ));
        assert!(decode_with_watch(
            &response(r#"{"watch_and_click":{"app":"Notes","target":"Save"}}"#),
            true
        )
        .is_none());
    }

    fn response(json: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({"choices":[{"finish_reason":"stop",
            "message":{"role":"assistant","content":json}}]}))
        .unwrap()
    }

    #[test]
    fn only_the_lookup_transport_accepts_one_typed_query() {
        let answer = response(r#"{"locate":{"app":"Notes","description":"บันทึก"}}"#);
        let Some(Turn::Locate(q)) = decode(&answer) else {
            panic!("expected a search")
        };
        assert!(bound("หา บันทึก ใน Notes", &q) && bound("Notes หา บันทึก", &q));
        assert!(!bound("Locate Save in Notes", &q) && !bound("หา บันทึก ใน Mail", &q));
        for other in ["NotesPlus", "OtherNotes", "Notes++", "Notes.v2", "Notes-Pro", "Notes_2"] {
            assert!(!bound(&format!("หา บันทึก ใน {other}"), &q));
        }
        assert!(!bound("หา บันทึกไฟล์ ใน Notes", &q));
        assert!(bound("หา “บันทึก” ใน Notes.", &q));
        assert!(decode_local(&answer, None).is_none());
        assert!(super::super::decode(&answer).is_none());
        for value in [
            r#"{"locate":{"app":"Notes","description":"Save","click":true}}"#,
            r#"{"locate":{"app":"Notes","app":"Mail","description":"Save"}}"#,
            r#"{"locate":{"app":"Notes","description":"Save"},"done":"ok"}"#,
            r#"{"locate":{"app":"Notes","description":"Save | exit"}}"#,
            r#"{"locate":{"app":"Notes","description":"\n"}}"#,
            r#"{"action":{"kind":"locate","app":"Notes","description":"Save"}}"#,
            r#"{"locate":{"app":"Notes","description":false}}"#,
        ] {
            assert!(decode(&response(value)).is_none());
        }
        let read = response(r#"{"action":{"version":1,"kind":"read","app":"Notes"}}"#);
        assert!(matches!(decode(&read), Some(Turn::Action(_))));
        assert!(matches!(decode(&response(r#"{"done":"Ready."}"#)), Some(Turn::Done(_))));
    }
}
