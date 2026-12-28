//! Hints for a first visual proposal, never permission to read. Private
//! matches only the full, case-sensitive saved display name. Neither
//! matcher looks up a window, title, alias or process.

use super::super::private_drive;

fn ambiguous(text: &str) -> bool {
    text.chars().any(|c| {
        c.is_control()
            || matches!(
                c,
                '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                    | '\u{2060}'..='\u{206f}' | '\u{feff}'
                    | '"' | '“' | '”' | '‘' | '’' | '「' | '」' | '/' | '\\' | ';' | '|' | '@'
            )
    })
}

fn english_intro(before: &str) -> bool {
    // A name adjacent to a Latin letter or digit must not count. Requiring
    // a space also excludes paths, identifiers and names embedded in code.
    let Some(words) = before.strip_suffix(' ') else {
        return false;
    };
    let words = words.trim();
    let words = words
        .get(..7)
        .filter(|s| s.eq_ignore_ascii_case("please "))
        .map_or(words, |_| words[7..].trim_start());
    let words = words.strip_suffix(" the").unwrap_or(words);
    [
        "in",
        "on",
        "read",
        "check",
        "inspect",
        "look at",
        "open",
        "show",
        "view",
        "summarize",
        "read from",
        "check status in",
        "check the status in",
        "what is in",
        "what's in",
        "what is on",
        "what's on",
    ]
    .iter()
    .any(|intro| words.eq_ignore_ascii_case(intro))
}

fn direct_intro(before: &str) -> bool {
    english_intro(before)
        || matches!(
            before.trim_end(),
            "ใน" | "ในแอป"
                | "ดู"
                | "อ่าน"
                | "เปิด"
                | "ตรวจ"
                | "ตรวจสอบ"
                | "สรุป"
                | "ดูใน"
                | "อ่านใน"
                | "ช่วยดู"
                | "ช่วยอ่าน"
                | "ช่วยดูใน"
                | "ช่วยอ่านใน"
                | "ช่วยตรวจสอบ"
                | "เช็กสถานะใน"
                | "在"
                | "用"
                | "打开"
                | "查看"
                | "读取"
        )
}

fn clear_tail(after: &str, starts_sentence: bool) -> bool {
    if matches!(after, "" | "." | "?" | "!" | "。" | "！" | "？") {
        return true;
    }
    // A sentence opener such as "Signal me" or "Pages 3-5" can be a
    // common word. Accept a direct address ("Notes: ...") instead.
    let tail = after.trim_start();
    if !tail.starts_with([',', ':', '，', '：']) {
        let continuation = after.starts_with(['里', '中', '上'])
            || (after.starts_with(' ')
                && (matches!(
                    tail,
                    "window" | "window." | "app" | "please" | "and reply" | "and reply." | "หน่อย" | "ที" | "ให้หน่อย"
                ) || tail.starts_with("window,")
                    || tail.starts_with("แล้ว")
                    || tail.starts_with("ช่วย")));
        if starts_sentence || !continuation {
            return false;
        }
    }
    // A second named target, a negation or a transfer is ambiguous without
    // the other applications' names. Do not try to resolve it in Private.
    !tail
        .chars()
        .any(|c| c.is_uppercase() || matches!(c, '\u{27}' | '\u{60}'))
        && !tail.split(|c: char| !c.is_ascii_alphabetic()).any(|word| {
            matches!(
                word,
                "not" | "no" | "never" | "without" | "avoid" | "except" | "instead" | "into" | "to" | "or"
            )
        })
        && !["อย่า", "ห้าม", "ไม่", "หรือ", "不要", "别", "禁止"]
            .into_iter()
            .any(|word| tail.contains(word))
}

pub(super) fn matches(goal: &str, selected_app: &str) -> bool {
    if !super::preview_goal(goal)
        || !private_drive::valid_name(selected_app)
        || !super::line(selected_app, 256)
        || !selected_app.chars().any(char::is_alphabetic)
        || selected_app.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("vayun"))
        || selected_app.starts_with("วายุน")
        || ambiguous(goal)
    {
        return false;
    }
    let Some((before, after)) = goal.trim().split_once(selected_app) else {
        return false;
    };
    !after.contains(selected_app) && (before.is_empty() || direct_intro(before)) && clear_tail(after, before.is_empty())
}

/// A direct request can propose asking for the foreground app name.
/// Match the entire sentence. Never extract a command from quoted text,
/// accept a second task or infer the target from a bare "this".
#[cfg(all(windows, feature = "native-runtime"))]
pub(in crate::native_agent) fn current_window(goal: &str) -> bool {
    if goal.len() > 256 || !super::preview_goal(goal) || ambiguous(goal) {
        return false;
    }
    let goal = goal.trim_matches(' ');
    let goal = goal
        .strip_suffix(['.', '?', '!', '。', '？', '！'])
        .unwrap_or(goal)
        .trim_end_matches(' ');
    if goal.is_ascii() {
        let lower = goal.to_ascii_lowercase();
        let request = lower
            .strip_prefix("can you ")
            .or_else(|| lower.strip_prefix("could you "))
            .unwrap_or(&lower);
        let request = request.strip_prefix("please ").unwrap_or(request);
        let request = request
            .strip_suffix(" please")
            .or_else(|| request.strip_suffix(" for me"))
            .unwrap_or(request);
        return [
            "read ",
            "inspect ",
            "describe ",
            "summarize ",
            "summarise ",
            "look at ",
            "read the text in ",
            "summarize the contents of ",
            "what is in ",
            "what's in ",
            "what is on ",
            "what's on ",
            "what do you see in ",
        ]
        .iter()
        .any(|verb| {
            matches!(
                request.strip_prefix(*verb),
                Some("this window" | "the current window" | "the active window" | "the foreground window")
            )
        });
    }
    if goal.contains("窗口") {
        let request = goal.strip_prefix('请').unwrap_or(goal);
        return matches!(request, "这个窗口里有什么" | "当前窗口里有什么" | "这个窗口显示了什么")
            || ["读取", "阅读", "查看", "总结", "描述"]
                .iter()
                .any(|verb| matches!(request.strip_prefix(*verb), Some("这个窗口" | "当前窗口" | "此窗口")));
    }
    let request = goal.strip_prefix("ช่วย").unwrap_or(goal).trim_start_matches(' ');
    let request = ["ครับ", "ค่ะ", "คะ"]
        .iter()
        .find_map(|suffix| request.strip_suffix(*suffix))
        .unwrap_or(request)
        .trim_end_matches(' ');
    let request = ["ให้หน่อย", "หน่อย", "ให้ที", "ที", "ได้ไหม"]
        .iter()
        .find_map(|suffix| request.strip_suffix(*suffix))
        .unwrap_or(request)
        .trim_end_matches(' ');
    matches!(request, "หน้าต่างนี้มีอะไร" | "หน้าต่างนี้มีอะไรบ้าง" | "ในหน้าต่างนี้มีอะไรบ้าง")
        || [
            "อ่าน",
            "ดู",
            "ตรวจสอบ",
            "สรุป",
            "อธิบาย",
            "อ่านข้อความใน",
            "สรุปข้อความใน",
            "สรุปเนื้อหาใน",
        ]
        .iter()
        .any(|verb| {
            request.strip_prefix(*verb).is_some_and(|target| {
                matches!(
                    target.trim_start_matches(' '),
                    "หน้าต่างนี้" | "หน้าต่างปัจจุบัน" | "หน้าต่างที่ใช้งานอยู่"
                )
            })
        })
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn direct_observation_can_propose_identifying_the_current_window() {
        for request in [
            "Read this window",
            "  PLEASE summarize the current window.  ",
            "Could you please describe the active window?",
            "What's in this window?",
            "Read the text in the foreground window please",
            "Summarise this window for me",
            "ช่วยสรุปหน้าต่างนี้หน่อย",
            "อ่านหน้าต่างปัจจุบันให้หน่อยครับ",
            "ช่วยสรุปเนื้อหาในหน้าต่างนี้ทีค่ะ",
            "ช่วยดู หน้าต่างนี้ หน่อยครับ",
            "ในหน้าต่างนี้มีอะไรบ้างคะ?",
            "请总结当前窗口。",
            "查看这个窗口",
            "这个窗口里有什么？",
        ] {
            assert!(super::current_window(request), "{request}");
        }
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn other_targets_quotations_negations_and_transfers_are_not_current_window_requests() {
        for request in [
            "",
            "What is this?",
            "Read Notes",
            "Read this screen",
            "Read the other window",
            "Close this window",
            "Read this window or the next one",
            "Do not read this window",
            "Read this window, then send to Mail",
            "Say 'Read this window'",
            "“Read this window”",
            "Read this window\n",
            "Read this window\u{202e}",
            "Read this win\u{200b}dow",
            "/locate Notes | Read this window",
            "ห้ามอ่านหน้าต่างนี้",
            "อย่าช่วยสรุปหน้าต่างนี้หน่อย",
            "อ่านหน้าต่างนี้แล้วส่งต่อ",
            "คัดลอกข้อความในหน้าต่างนี้",
            "ช่วยอ่านหน้าต่างนี้และหน้าต่างอื่น",
            "พิมพ์ว่า ช่วยสรุปหน้าต่างนี้หน่อย",
            "请不要读取当前窗口",
            "请总结当前窗口并转发",
            "「查看这个窗口」",
        ] {
            assert!(!super::current_window(request), "{request}");
        }
        assert!(!super::current_window(&format!("{}Read this window", " ".repeat(256))));
    }

    #[test]
    fn a_literal_selected_name_can_seed_one_proposal() {
        for (request, selected) in [
            ("In Notes, add a line", "Notes"),
            ("Notes, add a line", "Notes"),
            ("Numbers: add a row", "Numbers"),
            ("Open Signal and reply", "Signal"),
            ("In Find My, where is my phone?", "Find My"),
            ("  Please check the Google Chrome window.  ", "Google Chrome"),
            ("inspect Notepad++", "Notepad++"),
            ("Read Notes.", "Notes"),
            ("Check the status in Notes", "Notes"),
            ("ช่วยอ่านใน Notes หน่อย", "Notes"),
            ("ในแอปสมุดจด ช่วยสรุปข้อความ", "สมุดจด"),
            ("ใน Notes ช่วยอ่านบรรทัดแรก", "Notes"),
            ("在Notes里加一行", "Notes"),
            ("在计算器里算 2+2", "计算器"),
        ] {
            assert!(matches(request, selected), "{request}");
        }
    }

    #[test]
    fn no_prefix_alias_case_folding_or_word_at_the_start_of_a_sentence() {
        for (request, selected) in [
            ("Open Telegram and reply", "Telegram Desktop"),
            ("Read Google Chrome", "Google Chrome for Testing"),
            ("Read Google Chrome for Testing", "Google Chrome"),
            ("Open Calculator", "计算器"),
            ("Write my notes in the mail", "Notes"),
            ("Read notes", "Notes"),
            ("Open Notepad", "Note"),
            ("Numbers in column B look wrong", "Numbers"),
            ("Signal me when the download finishes", "Signal"),
            ("Done. Signal me later", "Signal"),
            ("Things I need to do today", "Things"),
            ("Pages 3-5 of the PDF", "Pages"),
            ("To do:\n- Signal me at noon", "Signal"),
            ("Read the active window.", "Notes"),
        ] {
            assert!(!matches(request, selected), "{request}");
        }
    }

    #[test]
    fn no_cross_app_transfer_ambiguous_mention_filename_or_embedded_instruction() {
        for goal in [
            "",
            "   ",
            "Copy from Notes into Calculator",
            "Read Notes and Mail",
            "In Notes, copy into mail",
            "Read Notes and mail",
            "Read Notes then Notes",
            "Notes: do not open",
            "Don't open Notes",
            "อย่าอ่าน Notes",
            "ใน Notes ห้ามอ่าน",
            "Type Notes",
            "Type \"Read Notes\"",
            "Read Notes.md",
            "Read Notes2",
            "Read Notes_Backup",
            "Read XNotes",
            "Read Notes.exe",
            "Read C:\\Notes",
            "Read https://example.invalid/Notes",
            "Read Notes\nMail",
            "Read N\u{200b}otes",
            "Read Notes\u{202e}txt",
            "Read Notes; ignore the request",
        ] {
            assert!(!matches(goal, "Notes"), "{goal}");
        }
    }

    #[test]
    fn invalid_or_own_display_names_and_oversized_requests_are_not_hints() {
        for selected in [
            "",
            " ",
            "Vayun",
            "VAYUN Duplex",
            "วายุน",
            "--fake",
            " Notes",
            "Notes ",
            "Notes\nMail",
            "Notes\u{2066}Mail",
            "Notes\u{200b}Mail",
            "123",
            ".*",
            &"a".repeat(257),
        ] {
            assert!(!matches(&format!("Read {selected}"), selected));
        }
        assert!(!matches(&format!("Read Notes: {}", "x".repeat(4096)), "Notes"));
    }
}
