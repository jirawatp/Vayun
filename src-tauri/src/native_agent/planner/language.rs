//! The script of a request, read from its text alone as request_language.py
//! does. Models told only to answer in the user's language answered English
//! requests in Chinese. Only a name of the fixed list below can come out, so
//! no word of the request becomes an instruction. A doubtful text says nothing.
use crate::native_agent::commitment::word_char;
use regex::Regex;
use std::sync::LazyLock;

/// Not a language. Every letter is in the Latin alphabet, in English and in Spanish alike.
pub(crate) const LATIN: &str = "Latin";
/// Fewer words may be a name, a file, an address or a reply such as "OK".
const MIN_LATIN_WORDS: usize = 3;
/// The words of an app's name have 2 to 23 letters.
const APP_WORD: std::ops::RangeInclusive<usize> = 2..=23;
const APP_CUES: [&str; 9] = ["เปิด", "ปิด", "ใน", "บน", "จาก", "ผ่าน", "แอป", "โปรแกรม", "ไปที่"];
/// How steering.rs joins a correction to the task.
const CHANGED: &str = "\n\nChanged while it ran: ";

fn matches(pattern: &'static LazyLock<Regex>, c: char) -> bool {
    pattern.is_match(c.encode_utf8(&mut [0; 4]))
}

fn latin(c: char) -> bool {
    static SCRIPT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\p{Latin}$").expect("a script"));
    c.is_ascii_alphabetic() || (!c.is_ascii() && matches(&SCRIPT, c))
}

/// A letter as Python's `[^\W\d_]` takes it.
fn letter(c: char) -> bool {
    static DIGIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\p{Nd}$").expect("a category"));
    c != '_' && word_char(c) && !matches(&DIGIT, c)
}

/// Base letters only, without digits, tone marks and repetition signs.
fn thai(c: char) -> bool {
    matches!(c, 'ก'..='ฮ' | 'ะ' | 'า' | 'ำ' | 'เ'..='ไ')
}

/// The first run of one or two capitalised ASCII words that stands alone, as byte offsets.
fn app(text: &str) -> Option<(usize, usize)> {
    let word = |from: usize| {
        let rest = &text[from..];
        let length = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
        let alone = !rest[length..].starts_with(word_char);
        (APP_WORD.contains(&length) && alone && rest.starts_with(|c: char| c.is_ascii_uppercase()))
            .then_some(from + length)
    };
    text.char_indices()
        .filter(|(at, _)| text[..*at].chars().next_back().is_none_or(char::is_whitespace))
        .find_map(|(start, _)| {
            let end = word(start)?;
            let gap = text[end..].bytes().take_while(|b| matches!(b, b' ' | b'\t')).count();
            let longer = if gap == 0 { None } else { word(end + gap) };
            Some((start, longer.unwrap_or(end)))
        })
}

/// An app's name can follow a Thai cue such as เปิด. An English prefix or a path is ambiguous.
fn thai_request(text: &str) -> bool {
    let text = text.trim();
    let file = text
        .match_indices('.')
        .any(|(at, _)| text[at + 1..].starts_with(word_char));
    if !text.starts_with(thai) || text.contains(['\\', '/', '@', '_']) || file {
        return false;
    }
    let found = app(text);
    let rest = match found {
        Some((start, end)) => {
            let before = text[..start].trim_end();
            if !APP_CUES.iter().any(|cue| before.ends_with(cue)) {
                return false;
            }
            format!("{before}{}", &text[end..])
        }
        None => text.to_owned(),
    };
    if rest
        .chars()
        .any(|c| c.is_alphabetic() && !('\u{e01}'..='\u{e4e}').contains(&c))
    {
        return false;
    }
    rest.chars().filter(|c| thai(*c)).count() >= 6 || (found.is_some() && matches!(rest.as_str(), "เปิด" | "ปิด"))
}

fn of_text(text: &str) -> Option<&'static str> {
    if text.contains(thai) {
        return thai_request(text).then_some("Thai");
    }
    let (mut kana, mut hangul, mut han, mut roman, mut letters) = (0, 0, 0, 0, 0);
    for c in text.chars() {
        match c {
            // Kana letters. The middle dot and the long mark are used in Chinese too.
            '\u{3041}'..='\u{3096}' | '\u{30a1}'..='\u{30fa}' => kana += 1,
            '\u{ac00}'..='\u{d7a3}' | '\u{1100}'..='\u{11ff}' | '\u{3131}'..='\u{318e}' => hangul += 1,
            '\u{4e00}'..='\u{9fff}' | '\u{3400}'..='\u{4dbf}' | '\u{f900}'..='\u{faff}' => han += 1,
            _ if latin(c) => roman += 1,
            _ => {}
        }
        // These marks are letters to Unicode, but of no script of their own.
        letters += usize::from(letter(c) && !matches!(c, '\u{30fc}' | '\u{ff70}' | '\u{3005}'));
    }
    let cjk = kana + hangul + han;
    if roman + cjk < letters {
        return None; // a letter of another script
    }
    if cjk > 0 {
        let words = text
            .split(|c: char| {
                !(c.is_ascii_alphabetic()
                    || matches!(c, '\'' | '’' | '-' | '\u{c0}'..='\u{24f}' | '\u{ff21}'..='\u{ff5a}')
                        && c != '×'
                        && c != '÷')
            })
            .filter(|word| word.contains(latin))
            .count();
        if words >= MIN_LATIN_WORDS || 2 * cjk < 3 * words {
            return None; // an English request with a name or something to type in another script
        }
        return match (kana > 0, hangul > 0, han > 0) {
            (false, true, false) => Some("Korean"),
            (true, false, _) if kana > han => Some("Japanese"),
            (false, false, true) => Some("Chinese"),
            _ => None,
        };
    }
    let first: Vec<char> = text
        .split_whitespace()
        .filter_map(|token| token.chars().find(|c| latin(*c)))
        .collect();
    (first.len() >= MIN_LATIN_WORDS && !first.iter().all(|c| c.is_uppercase())).then_some(LATIN)
}

/// The latest instruction decides. A correction that says nothing keeps the language of the task.
pub(crate) fn of(goal: &str) -> Option<&'static str> {
    goal.rsplit(CHANGED).find_map(of_text)
}

#[cfg(test)]
mod tests {
    use super::*;

    // The same cases as bridge/tests/test_request_language.py.
    #[test]
    fn a_requests_script_is_read_from_its_own_text() {
        for (text, language) in [
            (
                "在 Google Chrome 里打开的工单收件箱中，把所有未读工单勾选上，然后点“归档”。",
                "Chinese",
            ),
            ("打开记事本，写上明天下午三点开会", "Chinese"),
            ("メモ帳を開いて、明日の会議と書いて", "Japanese"),
            ("메모장을 열고 내일 회의라고 써 줘", "Korean"),
            ("打开 Chrome", "Chinese"),
            ("打开 乔治・马丁 的邮件", "Chinese"),
            ("打开 乔治ー马丁 的邮件", "Chinese"),
            ("ช่วยสรุปข้อความในหน้าต่างนี้ให้หน่อย", "Thai"),
            ("เปิดเครื่องคิดเลขแล้วคำนวณ 12 × 7", "Thai"),
            ("เปิด Notepad", "Thai"),
            ("ช่วยเปิด Google Chrome ให้หน่อย", "Thai"),
            ("Open Notepad and write: tomorrow meeting at 3 p.m.", LATIN),
            ("Open Notepad now", LATIN),
            ("Ouvre le Bloc-notes et écris : réunion demain à 15 h.", LATIN),
            ("Abre el Bloc de notas y escribe reunion manana", LATIN),
            ("Öffne den Editor und schreib: Besprechung morgen", LATIN),
        ] {
            assert_eq!(of(text), Some(language), "{text}");
        }
    }

    #[test]
    fn a_mix_a_fragment_or_an_unknown_script_names_no_language() {
        for text in [
            "Открой блокнот",
            "افتح المفكرة",
            "Open блокнот",
            "",
            "12 * 7",
            "Open the file 报告.docx and email it to Mara",
            "Type 你好 into Notepad",
            "Rename the folder to 東京",
            "Reply to 김민수 in Mail",
            "把「こんにちは」翻译成中文",
            "打开优の良品网站",
            "Open Notepad and write: 明天下午三点开会",
            "Type 明天下午三点开会 into Notepad",
            "Send 报告 to 张伟 and 李娜 via 微信",
            "Translate 我今天很高兴 to English",
            "Rename the folder to 東京都渋谷区",
            "Reply to 김민수 with 감사합니다 내일 뵙겠습니다",
            "Write こんにちは、ありがとうございます in Notes",
            "在 Google Chrome 里打开 report.docx，然后发给 Mara",
            "Type สวัสดีครับ",
            "Write กรุณาเปิดหน้าต่างใหม่",
            "Type เปิดเครื่องคิดเลข into Notepad",
            "Open รายงานประจำเดือน.pdf",
            "รายงานประจำเดือน.xlsx",
            "เอกสาร/รายงานประจำเดือน",
            "เลขที่_รายงานสรุป",
            "๑๒๓๔",
            "฿๑๐๐",
            "ตกลง",
            "ครับ",
            "ได้",
            "ต่อ",
            "เปิด",
            "ๆๆๆๆๆๆๆ",
            "ช่วยแปล 你好 เป็นภาษาไทย",
            "ช่วยเปิด Chrome and send mail",
            "ช่วยสรุปข้อความ please",
            "ช่วยเปิด Visual Studio Code",
            "ช่วยเปิด Chrome แล้วไปที่ Excel",
            "เปิดไฟล์ отчёт",
            "ช่วยพิมพ์ Hello World",
            "รายงานประจำเดือน.เอกสาร",
            "ช่วยแปลเป็นภาษาไทย Please",
            "OK",
            "Chrome",
            "report.docx",
            "https://example.com/reports/q3?id=7",
            "Go on",
            "Notepad",
            "Visual Studio Code",
            "Microsoft Word Online",
        ] {
            assert_eq!(of(text), None, "{text}");
        }
    }

    #[test]
    fn a_correction_can_change_the_language_and_a_short_one_keeps_it() {
        let changed = |more: &str| format!("打开记事本，写上明天开会{CHANGED}{more}");
        assert_eq!(of(&changed("Write it in the other window instead")), Some(LATIN));
        assert_eq!(of(&changed("OK")), Some("Chinese"));
        assert_eq!(of(&format!("OK{CHANGED}Go on")), None);
    }
}
