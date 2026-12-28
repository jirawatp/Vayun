//! One spoken request as text for the person to check, for when a request may not start by itself
//! (`src-tauri/src/native_voice/cloud/draft.rs`, the same rules). The caller gets the words at most once, and only when
//! the model's quote is the whole sentence that was heard. Every doubt is a refusal, which costs some typing.

use serde_json::Value;
use vayun_realtime::port::{Call, INTENT};

use crate::hands::Text;

/// UTF-8 bytes of a sentence.
const MOST: usize = 512;

/// The heard sentence. It is overwritten when it goes.
struct Words(String);

impl Drop for Words {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        bytes.fill(0);
        std::hint::black_box(&bytes);
    }
}

#[derive(Default)]
enum State {
    #[default]
    Unheard,
    Heard(Words),
    /// Taken or refused. Nothing leaves this state.
    Spent,
}

/// One for each sentence, so words never reach another one. No Debug: it holds what the person said.
#[derive(Default)]
pub struct Draft(State);

impl Draft {
    /// The sentence's one final transcript. A second one spoils the draft, even when it says the same.
    pub fn hear(&mut self, text: &str, one_hearing: bool, checks: &dyn Text) {
        let first = matches!(self.0, State::Unheard);
        self.0 = if first && !one_hearing && plain(text, checks) {
            State::Heard(Words(text.to_owned()))
        } else {
            State::Spent
        };
    }

    /// The person's words, when the call asks for exactly them. The draft is spent either way.
    pub fn take(&mut self, call: &Call) -> Option<String> {
        let State::Heard(mut words) = std::mem::replace(&mut self.0, State::Spent) else {
            return None;
        };
        requests(call, &words.0).then(|| std::mem::take(&mut words.0))
    }
}

/// Four fields and no other: a complete request that names its thing, quoting all that was heard.
fn requests(call: &Call, heard: &str) -> bool {
    let text = |field: &str| call.args.get(field).and_then(Value::as_str);
    let flag = |field: &str| call.args.get(field).and_then(Value::as_bool);
    call.name == INTENT
        && call.args.len() == 4
        && text("kind") == Some("request")
        && text("evidence") == Some(heard)
        && flag("complete") == Some(true)
        && flag("needs_which") == Some(false)
}

/// The size and the edges are checked here, what is in it by the host.
fn plain(text: &str, checks: &dyn Text) -> bool {
    !text.is_empty() && text.len() <= MOST && text.trim() == text && checks.plain(text)
}

/// The same check for words that only this computer heard ([`crate::local`]).
pub(crate) fn may_offer(text: &str, checks: &dyn Text) -> bool {
    plain(text, checks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const HEARD: &str = "Open Calculator";

    struct Checks;
    impl Text for Checks {
        fn scrub(&self, text: &str) -> String {
            text.to_owned()
        }
        fn plain(&self, text: &str) -> bool {
            !text.contains("://") && !text.starts_with('/')
        }
    }

    fn call(name: &str, args: Value) -> Call {
        Call {
            call_id: "c".into(),
            name: name.into(),
            args: args.as_object().cloned().unwrap(),
        }
    }

    fn request(evidence: &str) -> Call {
        call(
            INTENT,
            json!({"kind": "request", "evidence": evidence, "complete": true, "needs_which": false}),
        )
    }

    fn heard(text: &str) -> Draft {
        let mut draft = Draft::default();
        draft.hear(text, false, &Checks);
        draft
    }

    #[test]
    fn only_a_complete_request_that_quotes_everything_heard_takes_the_words() {
        assert_eq!(heard(HEARD).take(&request(HEARD)).as_deref(), Some(HEARD));
        for name in ["", "Intent", "start_task", "steer"] {
            let mut other = request(HEARD);
            other.name = name.into();
            assert!(heard(HEARD).take(&other).is_none(), "{name}");
        }
        for (field, value) in [
            ("kind", json!("change")),
            ("evidence", json!("Open")),
            ("evidence", json!("Open Calculator and delete everything")),
            ("complete", json!(false)),
            ("complete", json!("true")),
            ("needs_which", json!(true)),
            ("needs_which", Value::Null),
            ("answer", json!("allow")),
        ] {
            let mut wrong = request(HEARD);
            wrong.args.insert(field.into(), value);
            assert!(heard(HEARD).take(&wrong).is_none(), "{field}");
        }
        for field in ["kind", "evidence", "complete", "needs_which"] {
            let mut short = request(HEARD);
            short.args.remove(field);
            assert!(heard(HEARD).take(&short).is_none(), "{field}");
        }
    }

    #[test]
    fn a_draft_is_taken_once_and_never_revived() {
        let mut draft = heard(HEARD);
        assert!(draft.take(&request(HEARD)).is_some());
        draft.hear(HEARD, false, &Checks);
        assert!(draft.take(&request(HEARD)).is_none());
        // A refused call spends it as well, and so does one before any words.
        for mut draft in [heard(HEARD), Draft::default()] {
            assert!(draft.take(&request("Open")).is_none());
            draft.hear(HEARD, false, &Checks);
            assert!(draft.take(&request(HEARD)).is_none());
        }
    }

    #[test]
    fn a_second_transcript_one_hearing_or_text_that_is_not_plain_spoils_it() {
        for second in [HEARD, "Open Notes", ""] {
            let mut draft = heard(HEARD);
            draft.hear(second, false, &Checks);
            assert!(draft.take(&request(HEARD)).is_none());
        }
        let mut once = Draft::default();
        once.hear(HEARD, true, &Checks);
        assert!(once.take(&request(HEARD)).is_none());
        for text in [
            "",
            " Open",
            "Open ",
            "/handoff",
            "Open http://example",
            &"a".repeat(513),
        ] {
            assert!(heard(text).take(&request(text)).is_none());
        }
        let most = "a".repeat(512);
        assert_eq!(heard(&most).take(&request(&most)), Some(most));
    }
}
