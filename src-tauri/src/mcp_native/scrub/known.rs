//! The keys this process has really looked up. One from the system keychain is in no
//! environment variable, so without this list only its shape could give it away.
//! Nothing here looks a key up, and nothing can print the list: it has no Debug.

use super::HIDDEN;
use std::borrow::Cow;
use std::sync::RwLock;

// MIN_SECRET_LENGTH in redact.py: a one-letter key must not blank every such letter.
pub(super) const SHORTEST: usize = 8;
// No caller sends a longer key, and every text is searched for each one.
const LONGEST: usize = 4096;
// A replaced key stays hidden. Far more keys than one run of the app meets.
const MOST: usize = 64;

struct Key {
    text: String,
    looked_up: u64,
}

pub(super) struct Known(RwLock<(u64, Vec<Key>)>);

fn overwrite(key: String) {
    let mut bytes = key.into_bytes();
    bytes.fill(0);
    std::hint::black_box(&bytes);
}

impl Known {
    const fn new() -> Self {
        Self(RwLock::new((0, Vec::new())))
    }

    fn add(&self, key: &str) {
        let key = key.trim();
        if key.len() > LONGEST || key.chars().count() < SHORTEST {
            return;
        }
        let mut known = self.0.write().unwrap_or_else(|e| e.into_inner());
        let (clock, keys) = &mut *known;
        *clock += 1;
        if let Some(known) = keys.iter_mut().find(|k| k.text == key) {
            known.looked_up = *clock;
            return;
        }
        if keys.len() == MOST {
            // The one looked up longest ago.
            let oldest = (0..keys.len()).min_by_key(|&i| keys[i].looked_up).unwrap_or(0);
            overwrite(keys.remove(oldest).text);
        }
        // Longest first, so that a key which starts with another goes whole.
        let at = keys.partition_point(|k| k.text.len() >= key.len());
        keys.insert(
            at,
            Key {
                text: key.to_owned(),
                looked_up: *clock,
            },
        );
    }

    /// Replaces these keys and `own`, itself longest first, as one list.
    fn hide(&self, own: &[String], text: &mut Cow<'_, str>) {
        let known = self.0.read().unwrap_or_else(|e| e.into_inner());
        let mut own = own.iter().map(String::as_str).peekable();
        let mut looked_up = known.1.iter().map(|k| k.text.as_str()).peekable();
        loop {
            let longer = match (own.peek(), looked_up.peek()) {
                (Some(a), Some(b)) => a.len() >= b.len(),
                (a, _) => a.is_some(),
            };
            let Some(key) = (if longer { own.next() } else { looked_up.next() }) else {
                return;
            };
            if text.contains(key) {
                *text = Cow::Owned(text.replace(key, HIDDEN));
            }
        }
    }
}

#[cfg(not(test))]
fn with<T>(run: impl FnOnce(&Known) -> T) -> T {
    static KNOWN: Known = Known::new();
    run(&KNOWN)
}

// Tests share one process. A made-up key of one must not blank the text of another.
#[cfg(test)]
fn with<T>(run: impl FnOnce(&Known) -> T) -> T {
    thread_local!(static KNOWN: Known = const { Known::new() });
    KNOWN.with(run)
}

/// Hides this key in all text from now on, also after it is changed or removed.
pub(crate) fn remember(key: &str) {
    with(|known| known.add(key));
}

pub(super) fn hide(own: &[String], text: &mut Cow<'_, str>) {
    with(|known| known.hide(own, text));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_native::scrub::Scrubber;

    fn hidden(known: &Known, own: &[String], text: &str) -> String {
        let mut text = Cow::Borrowed(text);
        known.hide(own, &mut text);
        text.into_owned()
    }

    #[test]
    fn a_scrubber_made_earlier_hides_a_key_looked_up_later() {
        let scrub = Scrubber::fixture();
        let text = "sent made up phrase to the server";
        assert_eq!(scrub.text(text), text);
        remember("  made up phrase\n");
        assert_eq!(scrub.text(text), "sent [redacted] to the server");
        // Another key in its place does not bring the first one back.
        remember("second made up phrase");
        assert_eq!(scrub.text(text), "sent [redacted] to the server");
        assert_eq!(scrub.text("second made up phrase"), "[redacted]");
    }

    #[test]
    fn every_thread_sees_the_same_list() {
        let known = Known::new();
        std::thread::scope(|scope| {
            scope.spawn(|| known.add("made up phrase"));
        });
        assert_eq!(hidden(&known, &[], "a made up phrase"), "a [redacted]");
        // A thread that failed while it held the list leaves it usable.
        std::thread::scope(|scope| {
            let failed = scope.spawn(|| {
                let _held = known.0.write().unwrap();
                std::panic::resume_unwind(Box::new(()));
            });
            assert!(failed.join().is_err());
        });
        known.add("another phrase");
        assert_eq!(
            hidden(&known, &[], "made up phrase, another phrase"),
            "[redacted], [redacted]"
        );
    }

    #[test]
    fn a_key_that_starts_with_another_goes_whole_from_either_list() {
        let (short, long) = ("made up phrase", "made up phrase and more");
        for (own, later) in [(short, long), (long, short)] {
            let known = Known::new();
            known.add(later);
            assert_eq!(hidden(&known, &[own.to_owned()], long), "[redacted]");
        }
        let known = Known::new();
        known.add(short);
        known.add(long);
        assert_eq!(
            hidden(&known, &[], &format!("{long}, {short}")),
            "[redacted], [redacted]"
        );
    }

    #[test]
    fn short_and_oversized_values_are_left_out() {
        let known = Known::new();
        for value in ["", " ", "seven77", " seven77 ", "เจ็ดตัว", &"y".repeat(LONGEST + 1)] {
            known.add(value);
        }
        assert!(known.0.read().unwrap().1.is_empty());
        known.add("eight888");
        known.add(&"y".repeat(LONGEST));
        assert_eq!(known.0.read().unwrap().1.len(), 2);
    }

    #[test]
    fn a_full_list_lets_go_of_the_key_looked_up_longest_ago() {
        let known = Known::new();
        let key = |n: usize| format!("made up phrase {n:03}");
        for n in 0..MOST {
            known.add(&key(n));
        }
        known.add(&key(0));
        known.add(&key(MOST));
        assert_eq!(known.0.read().unwrap().1.len(), MOST);
        assert_eq!(hidden(&known, &[], &key(0)), HIDDEN);
        assert_eq!(hidden(&known, &[], &key(1)), key(1));
        assert_eq!(hidden(&known, &[], &key(MOST)), HIDDEN);
    }

    #[test]
    fn neither_the_list_nor_a_scrubber_can_be_printed() {
        // Ambiguous, and so no longer compiles, once the type has a Debug.
        trait Unprintable<A> {
            fn check() {}
        }
        impl<T> Unprintable<()> for T {}
        impl<T: std::fmt::Debug> Unprintable<u8> for T {}
        <Known as Unprintable<_>>::check();
        <Key as Unprintable<_>>::check();
        <Scrubber as Unprintable<_>>::check();
    }
}
