//! Match explicit stop notices in text already returned by an approved
//! Drive step. Only the kind and an optional wait survive the inspection.
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Notice {
    Verification,
    /// Explicit Retry-After delta in seconds, when present.
    RateLimit(Option<u64>),
}

static VERIFY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\A(?:(?:please )?(?:verify|confirm) (?:that )?you(?: are|'re) (?:a human|human|not a robot)",
        r"(?: to continue| by completing the action below|\. captcha)?",
        r"|are you (?:a )?human\?",
        r"|(?:please )?(?:complete|solve) (?:the |a )?(?:captcha|security check)(?: to continue)?",
        r"|(?:captcha(?: verification)?|human verification) required|robot check|i(?: am|'m) not a robot",
        r"|(?:กรุณา|โปรด)?(?:ยืนยัน|ตรวจสอบ)ว่าคุณ(?:เป็นมนุษย์|ไม่ใช่(?:หุ่นยนต์|บอท|บอต|โปรแกรมอัตโนมัติ))",
        r"(?: *เพื่อดำเนินการต่อ)?",
        r"|ฉันไม่ใช่(?:หุ่นยนต์|โปรแกรมอัตโนมัติ)|(?:กรุณา|โปรด)ทำ captcha(?: ให้เสร็จสมบูรณ์)?)\z"
    ))
    .expect("verification prompts")
});

static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\A(?:(?:(?:http(?:/[0-9.]+)?|error) 429(?::? too many requests)?|(?:429:? )?too many requests|rate limit exceeded)",
        r"(?:[. ]+(?:please )?(?:try again|retry) later)?",
        r"|(?:(?:มี|(?:คุณ(?:ได้)?)?ส่ง)?คำขอมากเกินไป|เกินขีดจำกัดอัตราคำขอ)",
        r"(?: *(?:กรุณา|โปรด)?ลอง(?:ใหม่(?:อีกครั้ง)?|อีกครั้ง)(?:ในภายหลัง|ภายหลัง)?)?)\z"
    )).expect("rate limit prompts")
});

// Skip ordinary results without allocating a lowercased copy. A bare 429
// can be a row number, and is never sufficient on its own.
static HINT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)human|robot|captcha|security|http |http/|error |requests|rate limit|คุณ|ฉัน|คำขอ")
        .expect("notice hints")
});
static GROUP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\Aelements \[(?:check ?box|heading|text|button)\]: ").expect("grouped labels"));
// Native OCR renders one numbered visual or status row per visible line.
// Restrict other roles to the same allowlist as the Python driver.
static ROW: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\A(?:\[[0-9]+\]|[0-9]+) (?:\[ \] )?",
        r"(?:check ?box|button|heading|static ?text|text|alert|dialog|label|visual|status)(?: \[ \])? "
    ))
    .expect("numbered labels")
});

fn space(c: char) -> bool {
    c.is_whitespace() || c == '\x1f'
}

fn row(part: &str, grouped: bool) -> String {
    // Keep an oversized label as a separator. A later Retry-After cannot
    // apply to a notice on the other side of it.
    if part.chars().nth(384).is_some() {
        return String::new();
    }
    let mut label = part
        .split(space)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .replace('’', "'")
        .replace('\u{200b}', "");
    if grouped {
        let digits = label.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && label.as_bytes().get(digits) == Some(&b' ') {
            label.drain(..=digits);
        }
    }
    if let Some(end) = ROW.find(&label).map(|prefix| prefix.end()) {
        label.drain(..end);
    }
    label
}

fn labels(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split([
        '\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}',
    ])
    .filter_map(|line| {
        let line = line.trim_start_matches(space);
        let line = line.strip_prefix('+').unwrap_or(line);
        let line = line.strip_prefix('~').unwrap_or(line).trim_start_matches(space);
        if line.is_empty() || line.starts_with('-') {
            return None;
        }
        let group = GROUP.find(line);
        Some((group.is_some(), &line[group.map_or(0, |m| m.end())..]))
    })
    .flat_map(|(group, line)| line.split(" | ").map(move |part| row(part, group)))
}

const RETRY: &str = "retry-after:";

fn seconds(label: &str) -> Option<u64> {
    let digits = label.strip_prefix(RETRY)?.trim_start_matches(' ');
    if !(1..=8).contains(&digits.len()) || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn inspect_text(text: &str) -> Option<Notice> {
    let first = HINT.find(text)?.start();
    let start = text[..first].rfind('\n').map_or(0, |pos| pos + 1);
    let text = text[start..].to_lowercase();
    let mut labels = labels(&text);
    while let Some(label) = labels.next() {
        if VERIFY.is_match(label.trim_end_matches(['.', '!'])) {
            return Some(Notice::Verification);
        }
        let marker = label.find(RETRY);
        let message = &label[..marker.unwrap_or(label.len())];
        if LIMIT.is_match(message.trim_end_matches([' ', '.', '!'])) {
            let delay = match marker {
                Some(at) => seconds(&label[at..]),
                None => labels.next().as_deref().and_then(seconds),
            };
            return Some(Notice::RateLimit(delay));
        }
    }
    None
}

/// Only the first active notice counts. Retry-After must be on the same
/// label or the very next label in this block. Never inspect image data.
pub(super) fn inspect_notice(content: &[Value]) -> Option<Notice> {
    content
        .iter()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .find_map(inspect_text)
}

#[cfg(test)]
mod tests {
    use super::{inspect_notice, Notice::*, Value};
    use serde_json::json;

    #[test]
    #[ignore = "compare with qa/bench_drive_notice.py on one isolated release host"]
    fn notice_benchmark() {
        use std::time::Instant;

        let cases: Vec<(String, Option<String>, Option<u64>)> =
            serde_json::from_str(include_str!("../../../qa/windows-runtime/drive-notice-cases.json")).unwrap();
        assert_eq!(cases.len(), 27);
        let inputs = cases.iter().map(|c| [block(&c.0)]).collect::<Vec<_>>();
        let mut elapsed = Vec::with_capacity(31);
        for _ in 0..31 {
            let start = Instant::now();
            let results = inputs.iter().map(|input| inspect_notice(input)).collect::<Vec<_>>();
            elapsed.push(start.elapsed().as_nanos() as u64);
            for (actual, (_, kind, delay)) in results.iter().zip(&cases) {
                let expected = match kind.as_deref() {
                    Some("verification") => Some(Verification),
                    Some("rate_limit") => Some(RateLimit(*delay)),
                    None => None,
                    _ => panic!("invalid notice case"),
                };
                assert_eq!(*actual, expected);
            }
        }
        let mut warm = elapsed[1..].to_vec();
        warm.sort_unstable();
        println!(
            "NOTICE_RESULT {}",
            json!({"selector":"rust","batch":cases.len(),"first_ns":elapsed[0],
            "warm_ns":elapsed[1..],"median_ns":(warm[14]+warm[15]) as f64 / 2.0,"p95_ns":warm[28]})
        );
    }

    fn block(text: &str) -> Value {
        json!({"type":"text", "text":text})
    }

    #[test]
    fn active_verification_prompts_including_native_visual_rows() {
        for screen in [
            "Please verify you are human. CAPTCHA",
            "Verify that you are human by completing the action below.",
            "Please verify you're not a robot to continue",
            "Are you human?",
            "Please complete the CAPTCHA to continue.",
            "CAPTCHA verification required",
            "Robot Check",
            "App: Browser\nTree: full\n   14 heading Verify you are a human\n15 button Continue",
            "Tree: changes\n+\t105 [ ] check box I’m not a robot",
            "Elements [checkbox]: 9 Other | 10 I'm not a robot",
            "Tree: full\n  23 text กรุณายืนยันว่าคุณเป็นมนุษย์",
            "โปรดยืนยันว่าคุณไม่ใช่หุ่นยนต์",
            "ฉันไม่ใช่โปรแกรมอัตโนมัติ",
            "ยืนยันว่า\u{200b}คุณไม่ใช่บอต",
            "กรุณาทำ CAPTCHA ให้เสร็จสมบูรณ์",
            "โปรดยืนยันว่าคุณเป็นมนุษย์เพื่อดำเนินการต่อ",
            "Tree: full\n1 visual Continue\n2 visual Verify you are human",
            "[4] status Please solve the security check!",
            "~ 21 checkbox [ ] I am not a robot",
        ] {
            assert_eq!(
                inspect_notice(&[block("App: Browser"), block(screen)]),
                Some(Verification),
                "{screen}"
            );
        }
    }

    #[test]
    fn rate_limits_report_only_explicit_delta_seconds() {
        for (screen, seconds) in [
            ("HTTP 429 Too Many Requests. Retry later.", None),
            ("HTTP/1.1 429 Too Many Requests\r\nRetry-After: 42", Some(42)),
            (
                "Tree: full\n27 heading 429 Too Many Requests\n28 text Retry-After: 90",
                Some(90),
            ),
            ("429 Too Many Requests. Retry-After: 120", Some(120)),
            ("Too many requests. Please try again later.", None),
            ("Rate limit exceeded", None),
            ("Error 429: Too Many Requests", None),
            ("HTTP 429: Too Many Requests. Please retry later.", None),
            ("HTTP 429\nretry-after: 0", Some(0)),
            ("มีคำขอมากเกินไป กรุณาลองใหม่อีกครั้งในภายหลัง", None),
            ("คุณส่งคำขอมากเกินไป", None),
            ("เกินขีดจำกัดอัตราคำขอ", None),
            ("คุณได้ส่งคำขอมากเกินไป โปรดลองอีกครั้งภายหลัง", None),
            ("14 visual HTTP 429\n15 status Retry-After: 99999999", Some(99_999_999)),
            ("Elements [text]: 6 Too many requests | 7 Retry-After: 36", Some(36)),
        ] {
            assert_eq!(inspect_notice(&[block(screen)]), Some(RateLimit(seconds)), "{screen}");
        }
    }

    #[test]
    fn unusable_delays_do_not_hide_or_extend_a_notice() {
        for bad in [
            "-1",
            "0.5",
            "0x21",
            "10 minutes",
            "Wed, 31 Dec 2031 12:00:00 GMT",
            "123456789",
            "๕",
        ] {
            let screen = format!("HTTP 429. Retry-After: {bad}\nRetry-After: 45");
            assert_eq!(inspect_notice(&[block(&screen)]), Some(RateLimit(None)));
        }
        for separator in [
            "App: Notes",
            &"x".repeat(385),
            &format!("Retry-After: {}", "9".repeat(6000)),
        ] {
            let screen = format!("Too many requests\n{separator}\nRetry-After: 45");
            assert_eq!(inspect_notice(&[block(&screen)]), Some(RateLimit(None)));
        }
        assert_eq!(
            inspect_notice(&[block("HTTP 429"), block("Retry-After: 45")]),
            Some(RateLimit(None))
        );
    }

    #[test]
    fn ignore_mentions_removed_rows_and_unrelated_block_types() {
        for screen in [
            "What is a CAPTCHA?\nHow to verify you are human in a browser.",
            "CAPTCHA",
            "reCAPTCHA",
            "Turnstile",
            "CAPTCHA completed",
            "Human verification successful",
            "Tree: full\n3 [x] checkbox I'm not a robot",
            "- 5 text Please verify you are human",
            "Tree: full\n429 button Continue\n430 link Too many requests",
            "HTTP 429 Too Many Requests is a status code.",
            "Retry-After: 90",
            "429",
            "429 orders",
            "Please try again later.",
            "Article: Rate limit exceeded",
            "คำแนะนำเมื่อมีคำขอมากเกินไป",
            "กรุณายืนยันการชำระเงิน",
            "ฉันไม่ใช่หุ่นยนต์เป็นตัวอย่างข้อความ",
            "วิธีทำ CAPTCHA ให้เสร็จสมบูรณ์",
        ] {
            assert_eq!(inspect_notice(&[block(screen)]), None, "{screen}");
        }
        let label = "Verify you are human";
        assert_eq!(
            inspect_notice(&[
                Value::Null,
                json!(label),
                json!({}),
                json!({"type":"text","text":1}),
                json!({"type":"image","text":label,"data":label}),
            ]),
            None
        );
    }

    #[test]
    fn keep_the_first_notice_even_after_many_ordinary_rows() {
        let mut tree = "1 text Select item\n".repeat(10_000);
        assert_eq!(inspect_notice(&[block(&tree)]), None);
        tree.push_str("10001 text Verify you are human\nHTTP 429");
        assert_eq!(inspect_notice(&[block(&tree), block("HTTP 429")]), Some(Verification));
    }
}
