//! The local tools of jiuwen_local_tools.py in the middle of a task: a search
//! for a described thing, and repeated clicks on one control or in one area.
//! The model only proposes them, for the window it just saw. The session asks
//! about each part, and the answer goes back together with a fresh picture.
use super::*;
use crate::native_agent::{
    locator::{self, Request as Query},
    title::quoted,
};

/// What this task may propose. The session decides, once the person agreed to
/// the model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::native_agent) struct Offer {
    pub(in crate::native_agent) locate: bool,
    pub(in crate::native_agent) watch: bool,
}

const LOCATE: &str = r#"
If you cannot tell from the image where an item of this app is (an icon, a small swatch, a canvas item), you may instead return {"locate":{"app":"exact app name","description":"the gear icon"}}. A local model on the user's PC takes a fresh picture and points at what looks most like the description. It gives a candidate even when the item is not there. Among many similar small items add "region":[left,top,right,bottom] around where the item should be, given like points in the image and at least 112 window pixels each way. The user approves the search, the picture and the answer. It clicks nothing."#;

const WATCH: &str = r#"
Only if the user wants a target clicked again and again you may instead return {"watch_and_click":{"app":"exact app name","target":"the + button"}} with at most 80 characters for the target. It clicks one control that stays in its place, and checks before each click that it is still the same. For a target without text that shows somewhere new each time (a game's lit cell) add "region":[left,top,right,bottom], given like points in the image: the whole part where it can show, its edges included, at least 112 window pixels each way and at most 60% of the window. It then clicks blocks of the colour and size of the first one, only inside that part. Add "max_seconds" (default 30, at most 120) or "max_clicks" (default 600, at most 1000) only if the user asked for a limit. Not for one click, and never for approvals, passwords or payments. The user approves the search, the picture and the run, and ends it with the mouse or keyboard."#;

const AFTER: &str = "\nBoth tools are followed by a new image of the app. Judge from it before any input.";

const BAD_LOCATE: &str = "Not run: `description` must be one plain phrase, and `region` four numbers that span at least 112 window pixels each way.";
const BAD_WATCH: &str = "Not run: `target` must be one plain phrase of at most 80 characters, the limits whole numbers above 0, and `region` four numbers that span at least 112 window pixels each way.";

/// One proposal. What cannot be asked is an answer of its own.
pub(in crate::native_agent) struct Proposal {
    action: Value,
    /// The region as the model wrote it.
    given: Option<Value>,
    pub(in crate::native_agent) ask: Result<Query, &'static str>,
}

pub(super) fn is(action: &Value) -> bool {
    matches!(action["kind"].as_str(), Some("locate" | "watch_and_click"))
}

impl Offer {
    pub(super) fn any(self) -> bool {
        self.locate || self.watch
    }

    pub(super) fn rules(self) -> String {
        let mut rules = String::new();
        for (on, text) in [(self.locate, LOCATE), (self.watch, WATCH), (self.any(), AFTER)] {
            rules.push_str(if on { text } else { "" });
        }
        rules
    }

    /// Only for the app of the picture that this answers. `there` turns a
    /// number of the model into the picture's pixel.
    pub(super) fn read(self, root: &Value, app: &str, there: impl Fn(u64, usize) -> Option<u64>) -> Option<Proposal> {
        let fields = root.as_object().filter(|fields| fields.len() == 1)?;
        let (kind, fields) = fields.iter().next()?;
        let (known, bad): (&[&str], _) = match kind.as_str() {
            "locate" if self.locate => (&["app", "description", "region"], BAD_LOCATE),
            "watch_and_click" if self.watch => (&["app", "target", "region", "max_seconds", "max_clicks"], BAD_WATCH),
            _ => return None,
        };
        let named = fields.as_object()?;
        if fields["app"] != app || named.keys().any(|key| !known.contains(&key.as_str())) {
            return None;
        }
        let given = named.get("region").cloned();
        let mut asked = fields.clone();
        let pixels = given.as_ref().map(|region| {
            let points = region.as_array().filter(|all| all.len() == 4)?;
            let mut pixels = Vec::with_capacity(4);
            for (n, point) in points.iter().enumerate() {
                let at = point.as_f64().filter(|at| (0.0..=1e6).contains(at))?;
                pixels.push(there(at.round_ties_even() as u64, n % 2)?);
            }
            Some(json!(pixels))
        });
        let query = match pixels {
            Some(None) => None,
            Some(Some(pixels)) => {
                asked["region"] = pixels;
                Some(&asked)
            }
            None => Some(&asked),
        };
        let query = query.and_then(|fields| match kind.as_str() {
            "locate" => locator::locate_fields(fields),
            // The question shows the target in quotes. A word of the person can hold any sign, one of a model may not
            // hide any.
            _ => locator::watch_fields(fields).filter(|query| quoted(&query.description) == query.description),
        });
        if query.is_none() {
            // Nothing of a value that was not understood goes on.
            asked = json!({"app":app});
        }
        asked["kind"] = json!(kind);
        Some(Proposal {
            action: asked,
            given: given.filter(|_| query.is_some()),
            ask: query.ok_or(bad),
        })
    }
}

impl Planner {
    pub(in crate::native_agent) fn offer_tools(&mut self, offer: Offer) {
        let fits = self.sees() && !self.background && !self.guide && !self.dry;
        self.tools = if fits { offer } else { Offer::default() };
    }

    /// It counts as a step, and a new read has to follow it.
    pub(super) fn propose_tool(&mut self, tool: &Proposal, remaining: usize) -> Result<(), &'static str> {
        let history = &mut self.conversation.history;
        let read = history.back().is_some_and(|last| {
            last["action"]["kind"] == "read" && last["action"]["app"] == tool.action["app"] && !restart::lost(last)
        });
        if !read {
            return Err(READ_FIRST);
        }
        // One turn is for that read, one for the model to see it.
        if remaining <= 2 {
            return Err(LIMIT);
        }
        if history.len() == HISTORY {
            history.pop_front();
        }
        let mut step = json!({"action":tool.action});
        if let Some(region) = &tool.given {
            step["grid"] = json!({"region":region});
        }
        history.push_back(step);
        self.remaining = remaining - 1;
        Ok(())
    }

    /// From here on a cut run may have clicked.
    pub(in crate::native_agent) fn tool_begins(&mut self) {
        self.held.begun = self.conversation.history.back().map(|step| step["action"].clone());
    }

    /// What it answered. It stays, whatever happens to the task next.
    pub(in crate::native_agent) fn tool_ended(&mut self, answer: &str) -> Result<(), &'static str> {
        let last = self.conversation.history.back_mut().ok_or(READ_FIRST)?;
        if !is(&last["action"]) || last.get("feedback").is_some() {
            return Err(READ_FIRST);
        }
        // The text comes from a window, so it can hold anything.
        let answer = if plain(answer, 2048) {
            answer
        } else {
            "It ended, but its answer cannot be shown here. Judge from the new image."
        };
        last["feedback"] = json!(answer);
        Ok(())
    }

    /// A point of a new picture of the same window, as this model counts them.
    pub(in crate::native_agent) fn place(&self, at: [i32; 2], size: [u32; 2]) -> String {
        self.sight.place(at, size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: Offer = Offer {
        locate: true,
        watch: true,
    };

    fn read(offer: Offer, content: Value) -> Option<Proposal> {
        offer.read(&content, "Notes", |at, _| Some(at))
    }

    #[test]
    fn a_tool_is_read_only_when_it_was_offered_and_for_the_app_in_the_picture() {
        let locate = json!({"locate":{"app":"Notes","description":"the gear icon","region":[10,20,200.4,240]}});
        let watch = json!({"watch_and_click":{"app":"Notes","target":"the + button","max_clicks":9}});
        let found = read(BOTH, locate.clone()).unwrap();
        let query = found.ask.ok().unwrap();
        assert_eq!(query.region, Some([10, 20, 200, 240]));
        assert_eq!(
            found.action,
            json!({"kind":"locate","app":"Notes","description":"the gear icon","region":[10,20,200,240]})
        );
        let run = read(BOTH, watch.clone()).unwrap().ask.ok().unwrap();
        let limits = run.watch.unwrap();
        assert_eq!((limits.clicks, limits.seconds, limits.region), (9, 30, None));
        for (offer, content) in [
            (Offer { locate: false, ..BOTH }, &locate),
            (Offer { watch: false, ..BOTH }, &watch),
        ] {
            assert!(read(offer, content.clone()).is_none());
            assert!(offer.any());
        }
        assert_eq!(Offer::default().rules(), "");
        for offer in [
            Offer {
                locate: true,
                watch: false,
            },
            Offer {
                locate: false,
                watch: true,
            },
        ] {
            let rules = offer.rules();
            assert_eq!(rules.contains("\"locate\""), offer.locate);
            assert_eq!(rules.contains("\"watch_and_click\""), offer.watch);
        }
        // Not a proposal at all.
        for content in [
            json!({"locate":{"app":"Mail","description":"the gear icon"}}),
            json!({"locate":{"app":"Notes","description":"x","click":true}}),
            json!({"locate":{"app":"Notes","description":"x"},"done":"ok"}),
            json!({"locate":"Notes"}),
            json!({"watch_and_click":{"app":"Notes","target":"x","approve":true}}),
            json!({"action":{"kind":"locate","app":"Notes"}}),
            json!([]),
        ] {
            assert!(read(BOTH, content).is_none());
        }
    }

    #[test]
    fn a_proposal_that_cannot_be_asked_is_answered_and_keeps_none_of_its_values() {
        for (content, why) in [
            (json!({"locate":{"app":"Notes","description":"a | b"}}), BAD_LOCATE),
            (
                json!({"locate":{"app":"Notes","description":"x","region":[0,0,50,50]}}),
                BAD_LOCATE,
            ),
            (
                json!({"locate":{"app":"Notes","description":"x","region":[0,0,"a",500]}}),
                BAD_LOCATE,
            ),
            (
                json!({"locate":{"app":"Notes","description":"x","region":[-5,0,500,500]}}),
                BAD_LOCATE,
            ),
            (
                json!({"locate":{"app":"Notes","description":"x","region":null}}),
                BAD_LOCATE,
            ),
            (
                json!({"watch_and_click":{"app":"Notes","target":"x".repeat(81)}}),
                BAD_WATCH,
            ),
            (
                json!({"watch_and_click":{"app":"Notes","target":"x","max_clicks":0}}),
                BAD_WATCH,
            ),
            (json!({"watch_and_click":{"app":"Notes","target":"“Allow”"}}), BAD_WATCH),
            // The person would not see what stands in the question.
            (json!({"watch_and_click":{"app":"Notes","target":"De\u{ad}lete"}}), BAD_WATCH),
            (json!({"watch_and_click":{"app":"Notes","target":"\u{3164}"}}), BAD_WATCH),
        ] {
            let kind = content.as_object().unwrap().keys().next().unwrap().clone();
            let found = read(BOTH, content).unwrap();
            assert_eq!(found.ask.err(), Some(why));
            assert_eq!(found.action, json!({"kind":kind,"app":"Notes"}));
            assert_eq!(found.given, None);
        }
        // A point outside the picture is no place in the window.
        let content = json!({"locate":{"app":"Notes","description":"x","region":[0,0,500,1001]}});
        let found = BOTH.read(&content, "Notes", |at, _| (at <= 1000).then_some(at));
        assert_eq!(found.unwrap().ask.err(), Some(BAD_LOCATE));
    }
}
