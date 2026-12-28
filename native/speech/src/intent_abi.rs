//! Windows live session adapter. UTF-8 fields are NUL separated, with no
//! terminator. A reply is either a scalar or the number of bytes written.
//! No pointers or text survive the call.
use crate::{numbers, policy, t2s, uppercase};
use std::panic::{catch_unwind, AssertUnwindSafe};

const LIMIT: usize = 64 * 1024;
const MAX_REPLY: usize = 16 * LIMIT;
const MAX_FIELDS: usize = 512;

#[no_mangle]
extern "C" fn vayun_voice_policy_abi() -> u32 {
    2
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
unsafe extern "C" fn vayun_voice_query_v2(
    op: u32,
    flags: u32,
    data: *const u8,
    size: usize,
    out: *mut u8,
    cap: usize,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        if size > LIMIT || cap > MAX_REPLY || data.is_null() || (cap != 0 && out.is_null()) {
            return None;
        }
        // SAFETY: bounded by the caller's independent buffer lengths.
        let input = std::str::from_utf8(unsafe { std::slice::from_raw_parts(data, size) }).ok()?;
        let output = if cap == 0 {
            &mut []
        } else {
            // SAFETY: exclusive for the duration of this call.
            unsafe { std::slice::from_raw_parts_mut(out, cap) }
        };
        dispatch(op, flags, input, output)
    }))
    .ok()
    .flatten()
    .unwrap_or(-1)
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn invalid_buffers_are_rejected_before_use() {
        for (input, size) in [
            (std::ptr::null(), 0),
            (b"yes".as_ptr(), LIMIT + 1),
            (b"\xff".as_ptr(), 1),
        ] {
            // SAFETY: no bytes may be read on invalid length or null input.
            assert_eq!(
                unsafe { vayun_voice_query_v2(13, 0, input, size, std::ptr::null_mut(), 0) },
                -1
            );
        }
    }
}
