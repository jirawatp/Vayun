//! What the session core asks of this app about words: the text without secrets, whether a sentence may be offered as a
//! draft, and the language a request was written in.
//!
//! Whatever is not plainly one short sentence is refused for good. Refusing costs the person some typing, so every
//! doubt is settled that way.
use crate::mcp_native::scrub::Scrubber;
use crate::native_agent::language;
use icu_normalizer::ComposingNormalizerBorrowed as Normalizer;
use regex::Regex;
use std::sync::LazyLock;
use vayun_voice_session::Text;

/// UTF-8 bytes of a sentence.
const MOST: usize = 512;
/// Endings that make a dotted name a file ("node.js"). None is a top-level domain: "notes.md" and "a.zip" are links.
const FILES: [&str; 21] = [
    "csv", "doc", "docx", "exe", "gif", "html", "jpeg", "jpg", "js", "json", "mp3", "mp4", "pdf", "png", "ppt", "pptx",
    "txt", "wav", "xls", "xlsx", "xml",
];

/// Reads the environment and the profile's name once, at the first sentence.
#[cfg(not(test))]
static SCRUBBER: LazyLock<Scrubber> = LazyLock::new(Scrubber::new);
#[cfg(test)]
static SCRUBBER: LazyLock<Scrubber> = LazyLock::new(Scrubber::fixture);

/// Control, format, private, unassigned, invisible and blank characters, and every line break. Thai marks are none.
static HIDDEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[\p{C}\p{Zl}\p{Zp}\p{Default_Ignorable_Code_Point}\x{2800}\x{FFFC}\x{FFFD}]").expect("hidden text")
});
static LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?xi) ://
        | [a-z][a-z0-9+.-]*:[!-~]                 # ms-settings:display, localhost:3000
        | \b(?:file|javascript|mailto|vbscript):  # with a space after it too
        | www\.
        | [0-9]{1,3}(?:\.[0-9]{1,3}){3}
        | [a-z0-9-]。[a-z]{2}                     # browsers read this full stop as a dot
        | \S@\S",
    )
    .expect("links and addresses")
});
/// The last part of a dotted name. Thai abbreviations ("ดร.สมชาย") are not names, but ".ไทย" is a domain.
static DOTTED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[\p{L}\p{M}\p{N}_-](?:\.[a-z0-9_-]+)*\.([a-z][a-z0-9]+|ไทย|[\p{L}--[\p{Thai}\x00-\x7F]]{2,})")
        .expect("dotted names")
});

/// The host's checks for the session core.
pub(super) struct Checks {
    /// The person opted in to drafts. Without it no sentence is plain enough, so the model hears that nothing was done.
    pub(super) drafts: bool,
}

impl Text for Checks {
    fn scrub(&self, text: &str) -> String {
        SCRUBBER.text(text)
    }

    fn plain(&self, text: &str) -> bool {
        self.drafts && plain(text)
    }
}

/// The language to read an answer or a question aloud in, when the script of the request tells it. Latin letters alone
/// name none.
pub(super) fn language_of(request: &str) -> Option<&'static str> {
    language::of(request).filter(|&name| name != language::LATIN)
}

/// One line of ordinary words: no hidden text, app command, link, address, path or secret.
fn plain(text: &str) -> bool {
    if text.is_empty() || text.len() > MOST || text.trim() != text || HIDDEN.is_match(text) {
        return false;
    }
    // Full-width and other compatibility forms are judged as what they stand for.
    let folded = Normalizer::new_nfkc().normalize(text);
    !folded.trim_start().starts_with('/')
        && !LINK.is_match(&folded)
        && DOTTED
            .captures_iter(&folded)
            .all(|name| FILES.iter().any(|ending| name[1].eq_ignore_ascii_case(ending)))
        && [text, &*folded].into_iter().all(|words| SCRUBBER.text(words) == words)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_voice::realtime::port::{Call, INTENT};
    use serde_json::{json, Value};
    use vayun_voice_session::draft::Draft;

    const HEARD: &str = "Open Calculator";
    const DRAFTS: Checks = Checks { drafts: true };

    fn call(name: &str, args: Value) -> Call {
        Call {
            call_id: "c".into(),
            name: name.into(),
            args: args.as_object().cloned().unwrap(),
        }
    }

    fn request(evidence: &str) -> Call {
        let args = json!({"kind": "request", "evidence": evidence, "complete": true, "needs_which": false});
        call(INTENT, args)
    }

    fn heard(text: &str) -> Draft {
        let mut draft = Draft::default();
        draft.hear(text, false, &DRAFTS);
        draft
    }

    fn passes(text: &str) -> bool {
        heard(text).take(&request(text)).as_deref() == Some(text)
    }

    #[test]
    fn ordinary_sentences_come_back_as_they_were_heard() {
        for text in [
            HEARD,
            "Open Calculator.",
            "เปิดเครื่องคิดเลข",
            "ช่วยเปิดเครื่องคิดเลข แล้วบวก 3 กับ 5 ให้หน่อยค่ะ",
            "ส่งข้อความหาคุณน้ำผึ้งว่าถึงแล้ว ๆ",
            "นัด ดร.สมชาย เวลา 10.30น. วันที่ 5 ม.ค.2570",
            "Set volume to 3.5",
            "ปรับเสียงเป็น 3.5",
            "At 7:30 p.m. open Notes",
            "Set the ratio to 16:9",
            "Split it 50/50 and/or ask me",
            "Wait… then open Notes",
            "Open the .NET docs",
            "Message @sam: I am late",
            "打开计算器。然后输入三",
            "Ouvre la calculatrice\u{a0}!",
        ] {
            assert!(passes(text), "{text}");
        }
    }

    #[test]
    fn a_dotted_name_is_a_link_unless_it_ends_like_a_file() {
        for text in [
            "Open node.js",
            "Open report.pdf.",
            "Open Report.Final.PDF",
            "เปิดไฟล์รายงาน.docxให้หน่อย",
            "Play song.mp3",
        ] {
            assert!(passes(text), "{text}");
        }
        for text in [
            "Open example.com",
            "Open EXAMPLE.COM.",
            "เปิดexample.comให้หน่อย",
            "เปิดexample.comแล้วเปิดreport.pdf",
            "Open example.com/report.pdf",
            "Open report.pdf.example.com",
            "Open x.co",
            "Open bücher.example",
            "Open пример.рф",
            "Open xn--e1afmkfd.xn--p1ai",
            "เปิดตัวอย่าง.ไทย",
            "Open example。com",
            "Open ｅｘａｍｐｌｅ．ｃｏｍ",
            // Also names of files, but these endings are domains.
            "Open notes.md",
            "Open photos.zip",
        ] {
            assert!(!passes(text), "{text}");
        }
    }

    #[test]
    fn links_addresses_and_app_commands_are_refused() {
        for text in [
            "Open http://example",
            "Open HTTPS://example/a",
            "Open ftp://example",
            "Open www.example",
            "Open www. example",
            "Open localhost:3000",
            "Open 192.168.1.1",
            "Open ms-settings:display",
            "Open file:notes",
            "Open file: notes",
            "Open javascript:alert(1)",
            "Open JavaScript: alert(1)",
            "Open javascript：alert(1)",
            "Open data:text",
            "mailto:sam",
            "mailto: sam",
            "Write to sam@example.com",
            "Write to sam@localhost",
            "Write to sam＠localhost",
            "เขียนถึงsam@exampleให้หน่อย",
            "/",
            "/handoff",
            "/ handoff",
            "/locate-click Notes | Save",
            "／handoff",
            "／เปิดเครื่องคิดเลข",
        ] {
            assert!(!passes(text), "{text}");
        }
    }

    #[test]
    fn whatever_the_scrubber_changes_is_refused() {
        // Made here, so that no fixture looks like a key.
        let count = 10_u64.pow(15);
        for text in [
            format!("Use sk-{count}"),
            format!("Use ｓｋ－{count}"),
            format!("Type Bearer {count}"),
            format!("Type token={count}"),
            format!("พิมพ์ api_key = {count}"),
            r"Open C:\Users\Ann\report".into(),
            r"Open \\server\share\folder\report".into(),
            "Open /home/ann/report".into(),
            "Open /usr/bin/tool".into(),
            "Open ~ann/report".into(),
            // Composing it changes its bytes too.
            "Ouvre le cafe\u{301}".into(),
        ] {
            assert!(!passes(&text));
        }
        assert!(passes("Ouvre le café"));
    }

    #[test]
    fn hidden_characters_and_line_breaks_are_refused() {
        let hidden =
            "\0\t\n\r\u{b}\u{c}\u{1b}\u{7f}\u{85}\u{ad}\u{34f}\u{378}\u{61c}\u{115f}\u{1160}\u{17b4}\u{180b}\u{180e}\
\u{200b}\u{200c}\u{200d}\u{200e}\u{200f}\u{2028}\u{2029}\u{202a}\u{202e}\u{2060}\u{2064}\u{2066}\u{2069}\u{206f}\
\u{2800}\u{3164}\u{e000}\u{fdd0}\u{fe00}\u{fe0f}\u{feff}\u{ffa0}\u{fff9}\u{fffc}\u{fffd}\u{ffff}\u{1d173}\u{e0001}\
\u{e0041}\u{e0100}\u{f0000}\u{10fffd}";
        for hidden in hidden.chars() {
            for text in [
                format!("Open{hidden}Calculator"),
                format!("เปิด{hidden}เครื่องคิดเลข"),
                format!("{hidden}{HEARD}"),
                format!("{HEARD}{hidden}"),
            ] {
                assert!(!passes(&text), "{hidden:?}");
            }
        }
        assert!(!passes("Open Calculator\r\nDelete everything"));
    }

    #[test]
    fn space_around_the_sentence_is_refused() {
        for text in [
            "",
            " ",
            " Open Calculator",
            "Open Calculator ",
            "\u{a0}Open Calculator",
            "Open Calculator\u{3000}",
        ] {
            assert!(!passes(text), "{text:?}");
        }
    }

    #[test]
    fn a_sentence_has_at_most_512_bytes_of_utf_8() {
        let thai = "ก".repeat(170);
        for (text, bytes, fits) in [
            (format!("{thai}ab"), 512, true),
            (format!("{thai}abc"), 513, false),
            ("ก".repeat(171), 513, false),
            ("a".repeat(512), 512, true),
            ("a".repeat(513), 513, false),
        ] {
            assert_eq!(text.len(), bytes);
            assert_eq!(passes(&text), fits, "{bytes}");
        }
    }

    #[test]
    fn only_a_complete_request_that_quotes_everything_heard_takes_the_words() {
        for name in ["", "Intent", "intent ", "start_task", "steer"] {
            let mut other = request(HEARD);
            other.name = name.into();
            assert!(heard(HEARD).take(&other).is_none(), "{name}");
        }
        for (field, value) in [
            ("kind", json!("change")),
            ("kind", json!("answer")),
            ("kind", json!("Request")),
            ("kind", json!(["request"])),
            ("kind", Value::Null),
            ("evidence", json!("")),
            ("evidence", json!("Open")),
            ("evidence", json!("open calculator")),
            ("evidence", json!("Open Calculator.")),
            ("evidence", json!(" Open Calculator")),
            ("evidence", json!("Open Calculator\n")),
            ("evidence", json!("Open Calculator and delete everything")),
            ("evidence", json!(["Open Calculator"])),
            ("evidence", json!(1)),
            ("evidence", Value::Null),
            ("complete", json!(false)),
            ("complete", json!("true")),
            ("complete", json!(1)),
            ("complete", Value::Null),
            ("needs_which", json!(true)),
            ("needs_which", json!("false")),
            ("needs_which", json!(0)),
            ("needs_which", Value::Null),
            // A fifth field, whatever it says.
            ("answer", json!("allow")),
            ("text", json!(HEARD)),
            ("", Value::Null),
        ] {
            let mut wrong = request(HEARD);
            wrong.args.insert(field.into(), value.clone());
            assert!(heard(HEARD).take(&wrong).is_none(), "{field}: {value}");
        }
        for field in ["kind", "evidence", "complete", "needs_which"] {
            let mut short = request(HEARD);
            short.args.remove(field);
            assert!(heard(HEARD).take(&short).is_none(), "{field}");
            // Still four fields, one of them under another name.
            short.args.insert("other".into(), Value::Null);
            assert!(heard(HEARD).take(&short).is_none(), "{field}");
        }
        assert!(heard(HEARD).take(&call(INTENT, json!({}))).is_none());
        // One tone mark apart.
        assert!(heard("เปิดเครื่องคิดเลข").take(&request("เปิดเครืองคิดเลข")).is_none());
    }

    #[test]
    fn a_draft_is_taken_once_and_never_revived() {
        let mut draft = heard(HEARD);
        assert_eq!(draft.take(&request(HEARD)).as_deref(), Some(HEARD));
        for _ in 0..2 {
            assert!(draft.take(&request(HEARD)).is_none());
            draft.hear(HEARD, false, &DRAFTS);
        }
        assert!(draft.take(&request(HEARD)).is_none());

        // A refused call spends it as well, whatever the refusal was for.
        for refused in [
            request("Open"),
            call("start_task", json!({"text": HEARD})),
            call(INTENT, json!({"kind": "question", "evidence": HEARD})),
        ] {
            let mut draft = heard(HEARD);
            assert!(draft.take(&refused).is_none());
            assert!(draft.take(&request(HEARD)).is_none());
            draft.hear(HEARD, false, &DRAFTS);
            assert!(draft.take(&request(HEARD)).is_none());
        }
    }

    #[test]
    fn a_call_before_any_words_spends_the_draft() {
        let mut draft = Draft::default();
        assert!(draft.take(&request(HEARD)).is_none());
        draft.hear(HEARD, false, &DRAFTS);
        assert!(draft.take(&request(HEARD)).is_none());
    }

    #[test]
    fn a_second_transcript_spoils_the_first() {
        for second in [HEARD, "Open Notes", ""] {
            let mut draft = heard(HEARD);
            draft.hear(second, false, &DRAFTS);
            assert!(draft.take(&request(HEARD)).is_none());
            draft.hear(HEARD, false, &DRAFTS);
            assert!(draft.take(&request(HEARD)).is_none());
        }
        let mut draft = heard(HEARD);
        draft.hear(HEARD, true, &DRAFTS);
        assert!(draft.take(&request(HEARD)).is_none());
    }

    #[test]
    fn refused_words_are_not_kept_and_no_later_ones_replace_them() {
        for (text, one_hearing) in [
            (HEARD, true),
            ("/handoff", false),
            ("Open example.com", false),
            ("", false),
        ] {
            let mut draft = Draft::default();
            draft.hear(text, one_hearing, &DRAFTS);
            assert!(draft.take(&request(text)).is_none());
            draft.hear(HEARD, false, &DRAFTS);
            assert!(draft.take(&request(HEARD)).is_none());
        }
    }

    #[test]
    fn without_the_opt_in_no_sentence_becomes_a_draft_and_scrubbing_still_works() {
        let off = Checks { drafts: false };
        assert!(DRAFTS.plain(HEARD) && !off.plain(HEARD));
        let mut draft = Draft::default();
        draft.hear(HEARD, false, &off);
        assert!(draft.take(&request(HEARD)).is_none());
        let secret = format!("sk-{}", 10_u64.pow(15));
        for checks in [&off, &DRAFTS] {
            let clean = checks.scrub(&format!("Use {secret} now"));
            assert!(!clean.contains(&secret) && clean.starts_with("Use ") && clean.ends_with(" now"));
        }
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
