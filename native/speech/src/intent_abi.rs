//! Windows live session adapter. UTF-8 fields are NUL separated, with no
//! terminator. A reply is either a scalar or the number of bytes written.
//! No pointers or text survive the call.
use crate::{normalize::nfkc_casefold, numbers, policy, t2s, uppercase};
use std::borrow::Cow;
use std::panic::{catch_unwind, AssertUnwindSafe};

const LIMIT: usize = 64 * 1024;
const MAX_REPLY: usize = 16 * LIMIT;
const MAX_FIELDS: usize = 512;
// Before normalization a UTF-8 scalar takes up to four bytes. A canonical
// composite can represent multiple scalars. The actual policy input still
// has to fit in LIMIT bytes including the field separators.
const MAX_RAW: usize = 16 * LIMIT;

#[no_mangle]
extern "C" fn vayun_voice_policy_abi() -> u32 {
    3
}

fn policy_input(op: u32, raw: &str) -> Option<Cow<'_, str>> {
    if raw.len() > MAX_RAW || !matches!(op, 1..=16) {
        return None;
    }
    // The uppercase number parser and isolated t2s comparison use original text.
    if op >= 14 {
        return (raw.len() <= LIMIT).then_some(Cow::Borrowed(raw));
    }
    // Readbacks need both the original and the comparable text, even for ASCII.
    if matches!(op, 8 | 9) {
        if raw.len() >= LIMIT {
            return None;
        }
        let normalized = nfkc_casefold(raw)?;
        if raw.len() + 1 + normalized.len() > LIMIT {
            return None;
        }
        return Some(Cow::Owned(format!("{raw}\0{normalized}")));
    }
    if raw.is_ascii() && !raw.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return (raw.len() <= LIMIT).then_some(Cow::Borrowed(raw));
    }
    let mut packed = String::with_capacity(raw.len().min(LIMIT));
    for (index, field) in raw.split('\0').enumerate() {
        if index == MAX_FIELDS || packed.len() == LIMIT {
            return None;
        }
        if index != 0 {
            packed.push('\0');
        }
        // Intent and answer are protocol tags. A different spelling or
        // case must never turn into a valid action or approval.
        let spoken;
        let value = if op == 6 && matches!(index, 0 | 3) {
            field
        } else {
            spoken = nfkc_casefold(field)?;
            &spoken
        };
        if value.len() > LIMIT - packed.len() {
            return None;
        }
        packed.push_str(value);
    }
    Some(Cow::Owned(packed))
}

fn decision(fields: &[&str], flags: u32) -> Option<String> {
    let &[kind, evidence, transcript, answer, local] = fields else {
        return None;
    };
    if flags >= (1 << 16) || ((flags >> 9) & 3) == 3 {
        return None;
    }
    let has = |i: u32| flags & (1u32 << i) != 0;
    if (!has(14) && !kind.is_empty()) || (!has(15) && !answer.is_empty()) {
        return None;
    }
    let state = policy::State {
        running: has(0),
        voice_paused: has(1),
        other_paused: has(2),
        hands_paused: has(3),
        card: has(4),
        queued: has(5),
        echo: has(6),
        overtaken: has(7),
        quiet: has(8),
        paused_at_start: if has(9) {
            Some(true)
        } else if has(10) {
            Some(false)
        } else {
            None
        },
    };
    let heard = policy::Heard {
        kind: has(14).then_some(kind),
        evidence,
        transcript,
        answer: has(15).then_some(answer),
        needs_which: has(11),
        no_speech: has(12),
        unsent_noise: has(13),
        local,
    };
    let (action, reason) = policy::decide(heard, state, t2s::simplify)?;
    Some(format!("{action}\0{reason}"))
}

fn dispatch(op: u32, flags: u32, input: &str, output: &mut [u8]) -> Option<i32> {
    let mut write = |value: String| {
        output
            .get_mut(..value.len())?
            .copy_from_slice(value.as_bytes());
        i32::try_from(value.len()).ok()
    };
    if (op != 6 && op != 14 && flags != 0) || (op == 14 && flags > 1) {
        return None;
    }
    if matches!(op, 1 | 2 | 7 | 11 | 13..=16) {
        if input.contains('\0') {
            return None;
        }
        return match op {
            1 => Some(policy::hold(input) as i32),
            2 => i32::try_from(policy::syllables(input)).ok(),
            7 => Some(numbers::needs_checking(input) as i32),
            11 => write(numbers::to_compare(input)),
            13 => Some(numbers::is_yes(input) as i32),
            14 => write(uppercase::in_digits(input, flags == 1)),
            15 => Some(uppercase::ends_on_a_number(input) as i32),
            // Compare the exact conversion against the pinned reference
            // independently of punctuation stripping and case folding.
            16 => write(t2s::simplify(input)?),
            _ => None,
        };
    }
    let fields: Vec<&str> = input.split('\0').take(MAX_FIELDS + 1).collect();
    if fields.len() > MAX_FIELDS {
        return None;
    }
    match (op, fields.as_slice()) {
        (3, [a, b]) => Some(policy::grounded(a, b) as i32),
        (4, [a, b]) => Some(policy::whole(a, b, t2s::simplify)? as i32),
        (5, [heard, local, spoken @ ..]) => {
            Some(policy::echoes(heard, local, spoken, t2s::simplify)? as i32)
        }
        (6, _) => write(decision(&fields, flags)?),
        (8, [raw, norm]) => write(numbers::read_back(raw, norm)),
        (9, [raw, norm]) => write(numbers::heard_once(raw, norm)),
        (10, _) => Some(numbers::numbers_conflict(&fields) as i32),
        (12, [quote, text]) => Some(numbers::quote_differs(quote, text) as i32),
        _ => None,
    }
}

// SAFETY: the adapter supplies independent readable/writable buffers with
// their exact byte lengths. Neither buffer may be retained.
#[no_mangle]
unsafe extern "C" fn vayun_voice_query_v3(
    op: u32,
    flags: u32,
    data: *const u8,
    size: usize,
    out: *mut u8,
    cap: usize,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        if size > MAX_RAW || cap > MAX_REPLY || data.is_null() || (cap != 0 && out.is_null()) {
            return None;
        }
        // Operation 17 compares one utterance in two forms. Do not pass
        // a case-folded field to the word counter. Hold and word checks
        // both require the complete normalized field to fit the budget.
        if op == 17 && (flags != 0 || cap != 0 || size > 4 * LIMIT) {
            return None;
        }
        // SAFETY: bounded by the caller's independent buffer lengths.
        let input = std::str::from_utf8(unsafe { std::slice::from_raw_parts(data, size) }).ok()?;
        if op == 17 {
            return policy::enough_to_start(input).map(i32::from);
        }
        let output = if cap == 0 {
            &mut []
        } else {
            // SAFETY: exclusive for the duration of this call.
            unsafe { std::slice::from_raw_parts_mut(out, cap) }
        };
        dispatch(op, flags, &policy_input(op, input)?, output)
    }))
    .ok()
    .flatten()
    .unwrap_or(-1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_utterances_are_one_field_and_do_not_accept_flags() {
        let call = |text: &str, flags| {
            // SAFETY: these calls only read the supplied text.
            unsafe {
                vayun_voice_query_v3(
                    17,
                    flags,
                    text.as_ptr(),
                    text.len(),
                    std::ptr::null_mut(),
                    0,
                )
            }
        };
        assert_eq!(call("open the calculator", 0), 1);
        assert_eq!(call("stop the calculator", 0), 0);
        assert_eq!(call("open the calculator", 1), -1);
        assert_eq!(call("open the calculator\0stop", 0), -1);
        assert_eq!(call(&"\u{fdfa}".repeat(4096), 0), -1);
    }

    #[test]
    fn invalid_fields_and_flags_cannot_manufacture_an_answer() {
        let mut out = [0; 128];
        let line = "answer\0yes\0yes\0allow\0";
        let card = (1 << 4) | (3 << 14);
        for (s, f) in [
            ("answer\0yes\0yes", card),
            (line, card | 0x600),
            (line, card | 0x10000),
            (line, 0),
            ("answer\0yes\0yes\0allow\0\0", card),
        ] {
            assert_eq!(dispatch(6, f, s, &mut out), None);
        }
        let n = dispatch(6, card, line, &mut out).unwrap();
        assert_eq!(&out[..n as usize], b"answer\0");
        let n = dispatch(6, card | 256, line, &mut out).unwrap();
        assert_eq!(&out[..n as usize], b"default\0quiet");
        assert_eq!(dispatch(6, card, line, &mut out[..1]), None);
        let n = dispatch(6, card, "answer\0確認\0确认\0allow\0", &mut out).unwrap();
        assert_eq!(&out[..n as usize], b"answer\0");
        let n = dispatch(6, card, "answer\0確認\0不确认\0allow\0", &mut out).unwrap();
        assert_ne!(&out[..n as usize], b"answer\0");
        assert_eq!(dispatch(13, 0, "yes\0no", &mut out), None);
        assert_eq!(dispatch(13, 1, "yes", &mut out), None);
        assert_eq!(dispatch(16, 0, "確認", &mut out[..1]), None);
        assert_eq!(dispatch(16, 0, "確認\0no", &mut out), None);
    }

    #[test]
    fn spoken_words_are_folded_but_tags_and_readback_sources_are_exact() {
        let mut out = [0; 128];
        let card = (1 << 4) | (3 << 14);
        for (kind, answer, allowed) in [
            ("answer", "allow", true),
            ("Answer", "allow", false),
            ("ａｎｓｗｅｒ", "allow", false),
            ("answer", "ＡＬＬＯＷ", false),
            ("answer", "Allow", false),
            ("answer", "ａｌｌｏｗ", false),
        ] {
            let raw = format!("{kind}\0ＹＥＳ\0Yes\0{answer}\0");
            let packed = policy_input(6, &raw).unwrap();
            let n = dispatch(6, card, &packed, &mut out).unwrap();
            assert_eq!(&out[..n as usize] == b"answer\0", allowed);
        }
        assert_eq!(
            policy_input(8, "ＰＡＹ ①").as_deref(),
            Some("ＰＡＹ ①\0pay 1")
        );
        assert_eq!(policy_input(14, "ONE").as_deref(), Some("ONE"));
        assert!(policy_input(8, "a\0b").is_none());
        assert!(policy_input(3, &"a".repeat(LIMIT + 1)).is_none());
        assert!(policy_input(6, &"Ａ".repeat(LIMIT + 1)).is_none());
        let expanded = format!("{}\0{}", "ﬃ".repeat(12000), "ﬃ".repeat(12000));
        assert!(policy_input(3, &expanded).is_none());
        let normalized = format!("{}\0{}", "Ａ".repeat(LIMIT / 2), "Ａ".repeat(LIMIT / 2));
        assert!(policy_input(3, &normalized).is_none());
        assert_eq!(policy_input(11, &"Ａ".repeat(LIMIT)).unwrap().len(), LIMIT);
        let too_many = "Ａ\0".repeat(MAX_FIELDS);
        assert!(policy_input(5, &too_many).is_none());
    }

    #[test]
    fn invalid_buffers_are_rejected_before_use() {
        for (input, size) in [
            (std::ptr::null(), 0),
            (b"yes".as_ptr(), MAX_RAW + 1),
            (b"\xff".as_ptr(), 1),
        ] {
            // SAFETY: no bytes may be read on invalid length or null input.
            assert_eq!(
                unsafe { vayun_voice_query_v3(13, 0, input, size, std::ptr::null_mut(), 0) },
                -1
            );
        }
    }
}
