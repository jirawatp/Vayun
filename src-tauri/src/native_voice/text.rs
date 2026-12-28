//! What the session core asks of this app about words: the text without secrets, and the language a request was written
//! in.
use crate::mcp_native::scrub::Scrubber;
use crate::native_agent::language;
use std::sync::LazyLock;
use vayun_voice_session::Text;

/// Reads the environment and the profile's name once, at the first sentence.
#[cfg(not(test))]
static SCRUBBER: LazyLock<Scrubber> = LazyLock::new(Scrubber::new);
#[cfg(test)]
static SCRUBBER: LazyLock<Scrubber> = LazyLock::new(Scrubber::fixture);

/// The host's checks for the session core.
pub(super) struct Checks;

impl Text for Checks {
    fn scrub(&self, text: &str) -> String {
        SCRUBBER.text(text)
    }

    /// Asked only for words that may start nothing, in a conversation that is ending. None is left behind in the bar.
    fn plain(&self, _: &str) -> bool {
        false
    }
}

/// The language to read an answer or a question aloud in, when the script of the request tells it. Latin letters alone
/// name none.
pub(super) fn language_of(request: &str) -> Option<&'static str> {
    language::of(request).filter(|&name| name != language::LATIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_taken_out_and_the_words_around_it_stay() {
        let secret = format!("sk-{}", 10_u64.pow(15));
        let clean = Checks.scrub(&format!("Use {secret} now"));
        assert!(!clean.contains(&secret) && clean.starts_with("Use ") && clean.ends_with(" now"));
    }

    #[test]
    fn a_language_is_named_only_when_the_script_tells_it() {
        for (request, language) in [
            ("打开记事本，写上明天下午三点开会", Some("Chinese")),
            ("メモ帳を開いて、明日の会議と書いて", Some("Japanese")),
            ("메모장을 열고 내일 회의라고 써 줘", Some("Korean")),
            ("ช่วยสรุปข้อความในหน้าต่างนี้ให้หน่อย", Some("Thai")),
            // English, Spanish and French look alike here: the model is told no language.
            ("Open Notepad and write tomorrow's meeting", None),
            ("", None),
        ] {
            assert_eq!(language_of(request), language, "{request}");
        }
    }
}
