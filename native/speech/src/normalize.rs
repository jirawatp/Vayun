//! Unicode 15 normalization for spoken comparisons. The reference
//! computes NFKC first and then folds case, with no second normalization.
//! Preserve the original text and exact intent and answer tags elsewhere.

#[path = "../unicode/tables.rs"]
mod tables;

use tables::{CLASSES, DECOMP, DECOMP_VALUES, FOLD, FOLD_VALUES, PAIRS};

const FIELD_LIMIT: usize = 65_536;
const MAX_INPUT_BYTES: usize = 4 * FIELD_LIMIT;
const MAX_OUTPUT_BYTES: usize = FIELD_LIMIT;

// Unicode Hangul syllable decomposition and composition constants.
const S_BASE: u32 = 0xAC00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11A7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = V_COUNT * T_COUNT;
const S_COUNT: u32 = L_COUNT * N_COUNT;

fn mapping(key: char, index: &[(char, u16, u8)], data: &'static [char]) -> Option<&'static [char]> {
    let i = index.binary_search_by_key(&key, |&(ch, _, _)| ch).ok()?;
    let (_, offset, len) = index[i];
    let start = usize::from(offset);
    Some(&data[start..start + usize::from(len)])
}

fn combining_class(ch: char) -> u8 {
    if ch < '\u{300}' {
        return 0;
    }
    CLASSES
        .binary_search_by_key(&ch, |&(key, _)| key)
        .map_or(0, |i| CLASSES[i].1)
}

fn compose(first: char, second: char) -> Option<char> {
    let l = (first as u32).wrapping_sub(L_BASE);
    let v = (second as u32).wrapping_sub(V_BASE);
    if l < L_COUNT && v < V_COUNT {
        return char::from_u32(S_BASE + (l * V_COUNT + v) * T_COUNT);
    }
    let s = (first as u32).wrapping_sub(S_BASE);
    let t = (second as u32).wrapping_sub(T_BASE);
    if s < S_COUNT && s.is_multiple_of(T_COUNT) && (1..T_COUNT).contains(&t) {
        return char::from_u32(first as u32 + t);
    }
    let i = PAIRS
        .binary_search_by_key(&(first, second), |&(key, _)| key)
        .ok()?;
    Some(PAIRS[i].1)
}

fn fold_into(out: &mut String, ch: char) -> Option<()> {
    if ch.is_ascii() {
        out.push(ch.to_ascii_lowercase());
    } else if let Some(sequence) = mapping(ch, FOLD, FOLD_VALUES) {
        out.extend(sequence);
    } else {
        out.push(ch);
    }
    (out.len() <= MAX_OUTPUT_BYTES).then_some(())
}

struct Segment<F> {
    observe: F,
    starter: Option<char>,
    marks: Vec<(u8, char)>,
    output: String,
}

impl<F: FnMut(char)> Segment<F> {
    fn accept(&mut self, ch: char) -> Option<()> {
        let class = combining_class(ch);
        if class == 0 {
            return self.boundary(Some(ch));
        }
        if self.marks.len() >= MAX_INPUT_BYTES {
            return None;
        }
        self.marks.push((class, ch));
        Some(())
    }

    fn decompose(&mut self, ch: char) -> Option<()> {
        let syllable = (ch as u32).wrapping_sub(S_BASE);
        if syllable < S_COUNT {
            self.accept(char::from_u32(L_BASE + syllable / N_COUNT)?)?;
            self.accept(char::from_u32(V_BASE + (syllable % N_COUNT) / T_COUNT)?)?;
            if !syllable.is_multiple_of(T_COUNT) {
                self.accept(char::from_u32(T_BASE + syllable % T_COUNT)?)?;
            }
            return Some(());
        }
        if !ch.is_ascii() {
            if let Some(parts) = mapping(ch, DECOMP, DECOMP_VALUES) {
                for &part in parts {
                    self.accept(part)?;
                }
                return Some(());
            }
        }
        self.accept(ch)
    }

    fn boundary(&mut self, next: Option<char>) -> Option<()> {
        // Stable ordering preserves equal classes, including a leading
        // run without a starter. Avoid repeated insertion of late marks.
        self.marks.sort_by_key(|&(class, _)| class);
        if let Some(mut starter) = self.starter.take() {
            let mut blocked = 0;
            self.marks.retain(|&(class, ch)| {
                if class > blocked {
                    if let Some(composite) = compose(starter, ch) {
                        starter = composite;
                        return false;
                    }
                }
                blocked = class;
                true
            });
            // Adjacent starters can compose too, including Hangul L+V and LV+T.
            if self.marks.is_empty() {
                if let Some(composite) = next.and_then(|ch| compose(starter, ch)) {
                    self.starter = Some(composite);
                    return Some(());
                }
            }
            fold_into(&mut self.output, starter)?;
            (self.observe)(starter);
        }
        for (_, mark) in self.marks.drain(..) {
            fold_into(&mut self.output, mark)?;
            (self.observe)(mark);
        }
        self.starter = next;
        Some(())
    }
}

/// Normalize one voice field, never truncating the result. The session
/// allows 65,536 input scalars but limits the packed query to 65,536 bytes.
pub fn nfkc_casefold(text: &str) -> Option<String> {
    if text.is_ascii() {
        return (text.len() <= MAX_OUTPUT_BYTES && !text.contains('\0'))
            .then(|| text.to_ascii_lowercase());
    }
    nfkc_with_observer(text, |_| {})
}

// The early-start word count needs the original NFKC scalars before case
// folding. Its observer is local to the call and can only be used when
// the complete folded result also fits the voice field budget.
pub(crate) fn nfkc_with_observer(text: &str, observe: impl FnMut(char)) -> Option<String> {
    if text.len() > MAX_INPUT_BYTES || text.contains('\0') {
        return None;
    }
    let mut segment = Segment {
        observe,
        starter: None,
        marks: Vec::new(),
        output: String::with_capacity(text.len().min(MAX_OUTPUT_BYTES)),
    };
    for (index, ch) in text.chars().enumerate() {
        if index == FIELD_LIMIT {
            return None;
        }
        segment.decompose(ch)?;
    }
    segment.boundary(None)?;
    Some(segment.output)
}

// SAFETY: callers provide readable input and writable output buffers of
// the stated sizes. Copy only after the entire normalized field succeeds.
#[cfg(any(windows, test))]
#[no_mangle]
unsafe extern "C" fn vayun_voice_normalize(
    data: *const u8,
    size: usize,
    out: *mut u8,
    capacity: usize,
) -> i32 {
    std::panic::catch_unwind(|| {
        if size > MAX_INPUT_BYTES || data.is_null() || capacity > MAX_OUTPUT_BYTES || out.is_null()
        {
            return None;
        }
        // SAFETY: the caller guarantees a readable buffer for this call.
        let content =
            std::str::from_utf8(unsafe { std::slice::from_raw_parts(data, size) }).ok()?;
        let result = nfkc_casefold(content)?;
        if result.len() > capacity {
            return None;
        }
        // SAFETY: bounded by the caller's capacity, independent local String.
        unsafe { std::ptr::copy_nonoverlapping(result.as_ptr(), out, result.len()) };
        i32::try_from(result.len()).ok()
    })
    .ok()
    .flatten()
    .unwrap_or(-1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compatibility_composition_then_full_casefold() {
        for (input, expected) in [
            ("", ""),
            ("ALLOW", "allow"),
            ("ＡﬃＲＭ", "affirm"),
            ("Straße İΣς", "strasse i\u{307}σσ"),
            ("๑๒๓", "๑๒๓"),
            ("น้ำ", "น\u{e49}\u{e4d}\u{e32}"),
            ("K①", "k1"),
            ("A\u{30a}\u{301}", "ǻ"),
            ("\u{390}", "ι\u{308}\u{301}"),
            ("\u{315}\u{300}E", "\u{300}\u{315}e"),
            ("A\u{305}\u{30a}", "a\u{305}\u{30a}"),
            ("A\u{315}\u{30a}", "å\u{315}"),
            ("\u{9c7}\u{9be}", "\u{9cb}"),
            ("\u{1100}\u{1161}\u{11a8}", "각"),
            ("가\u{11a8}", "각"),
        ] {
            assert_eq!(nfkc_casefold(input).as_deref(), Some(expected), "{input:?}");
        }
    }

    #[test]
    fn tables_are_sorted_unique_and_all_expansions_are_bounded() {
        assert_eq!(
            (CLASSES.len(), PAIRS.len(), DECOMP.len(), FOLD.len()),
            (922, 941, 5857, 1530)
        );
        for (index, data) in [(DECOMP, DECOMP_VALUES), (FOLD, FOLD_VALUES)] {
            assert!(index.windows(2).all(|w| w[0].0 < w[1].0));
            let mut offset = 0;
            for &(key, start, size) in index {
                assert_eq!(offset, usize::from(start));
                assert!((1..=18).contains(&size));
                assert_eq!(mapping(key, index, data).unwrap().len(), usize::from(size));
                offset += usize::from(size);
            }
            assert_eq!(offset, data.len());
        }
        assert!(CLASSES.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(PAIRS.windows(2).all(|w| w[0].0 < w[1].0));
        for &((left, right), result) in PAIRS {
            assert_eq!(compose(left, right), Some(result));
        }
    }

    #[test]
    fn byte_and_scalar_limits_never_return_partial_text() {
        assert_eq!(nfkc_casefold("yes\0no"), None);
        assert_eq!(nfkc_casefold(&"A".repeat(FIELD_LIMIT + 1)), None);
        assert_eq!(
            nfkc_casefold(&"Ａ".repeat(FIELD_LIMIT)).unwrap(),
            "a".repeat(FIELD_LIMIT)
        );
        assert_eq!(nfkc_casefold(&"Ａ".repeat(FIELD_LIMIT + 1)), None);
        assert_eq!(nfkc_casefold(&"\u{fdfa}".repeat(4096)), None);
        let marks = "\u{315}\u{300}".repeat(16000);
        let ordered = "\u{300}".repeat(16000) + &"\u{315}".repeat(16000);
        assert_eq!(nfkc_casefold(&marks), Some(ordered));
    }

    #[test]
    fn invalid_buffers_never_modify_the_destination() {
        let mut bytes = [0x55; 8];
        for (data, size, capacity) in [
            (std::ptr::null(), 0, 8),
            (b"x".as_ptr(), MAX_INPUT_BYTES + 1, 8),
            (b"\xff".as_ptr(), 1, 8),
            (b"yes".as_ptr(), 3, 2),
            (b"yes".as_ptr(), 3, MAX_OUTPUT_BYTES + 1),
        ] {
            // SAFETY: invalid lengths must be rejected before dereferencing.
            let code = unsafe { vayun_voice_normalize(data, size, bytes.as_mut_ptr(), capacity) };
            assert_eq!((code, bytes), (-1, [0x55; 8]));
        }
    }
}
