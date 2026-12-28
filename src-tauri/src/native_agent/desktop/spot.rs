//! Where a named control is in one approved look of a guide. The picture and
//! its text end with the look. Only the place leaves this file, for a circle
//! on this screen, and it never becomes the target of an input.
#[cfg(any(windows, test))]
use super::Result;
#[cfg(windows)]
use super::{protocol, win32, Arc, AtomicBool, Desktop, Foreground, STALE};
use std::time::Instant;

#[cfg(any(windows, test))]
type Word = (String, [u32; 4]);

pub(in crate::native_agent) struct Spot {
    /// Pixels of the main screen: left, top, width, height.
    pub(in crate::native_agent) rect: [i32; 4],
    pub(in crate::native_agent) seen: Instant,
    /// Whether the window still stands there as it did in the look.
    pub(in crate::native_agent) stands: Box<dyn Fn() -> bool + Send>,
}

impl Spot {
    pub(in crate::native_agent) fn contains(&self, at: [i32; 2]) -> bool {
        let [left, top, width, height] = self.rect;
        let inside = |n: i32, from: i32, size: i32| n.checked_sub(from).is_some_and(|d| (0..size).contains(&d));
        inside(at[0], left, width) && inside(at[1], top, height)
    }
}

/// Letters only. A menu entry that opens a dialog ends with dots, and Windows
/// splits Thai names into parts.
#[cfg(any(windows, test))]
fn plain(text: &str) -> String {
    let text: String = text.split_whitespace().collect();
    text.trim_end_matches(['.', '…', '›', '>', '▸', '▾', '⌄'])
        .to_lowercase()
}

/// The one place that shows `name` as a label of its own. A word in a sentence
/// or a second such text means that the place is not known.
#[cfg(any(windows, test))]
fn place(lines: &[Vec<Word>], name: &str) -> Option<[u32; 4]> {
    let name = plain(name);
    if name.is_empty() {
        return None;
    }
    let mut found = None;
    for line in lines {
        for first in 0..line.len() {
            let mut text = String::new();
            let end = (first..line.len()).find(|&at| {
                text.push_str(&line[at].0);
                plain(&text).len() >= name.len()
            });
            let Some(last) = end.filter(|_| plain(&text) == name) else {
                continue;
            };
            // Also when the first is no label: which of the two is meant?
            if found.replace(label(line, first, last)).is_some() {
                return None;
            }
        }
    }
    found.flatten()
}

/// The words between `first` and `last` stand apart from the rest of the line,
/// as the names of a menu bar do and the words of a sentence do not.
#[cfg(any(windows, test))]
fn label(line: &[Word], first: usize, last: usize) -> Option<[u32; 4]> {
    let words = &line[first..=last];
    let left = words.iter().map(|(_, [x, ..])| *x).min()?;
    let top = words.iter().map(|(_, [_, y, ..])| *y).min()?;
    let right = words.iter().map(|(_, [x, _, w, _])| x + w).max()?;
    let bottom = words.iter().map(|(_, [_, y, _, h])| y + h).max()?;
    let gap = (bottom - top) * 3 / 4;
    let before = first.checked_sub(1).map(|at| line[at].1);
    let after = line.get(last + 1).map(|(_, rect)| *rect);
    let apart = before.is_none_or(|[x, _, w, _]| x + w + gap <= left) && after.is_none_or(|[x, ..]| right + gap <= x);
    apart.then_some([left, top, right - left, bottom - top])
}

/// Room for the circle around the text. None unless all of the text is on the
/// main screen, which is the one that the overlay draws on.
#[cfg(any(windows, test))]
fn around([left, top, right, bottom]: [i32; 4], screen: [i32; 2]) -> Result<[i32; 4]> {
    const OUTSIDE: &str = "The control is not on the main screen.";
    if left < 0 || top < 0 || right <= left || bottom <= top || right > screen[0] || bottom > screen[1] {
        return Err(OUTSIDE);
    }
    let room = (bottom - top + 4).min(64);
    let (x, y) = ((left - room).max(0), (top - room).max(0));
    let (end, foot) = ((right + room).min(screen[0]), (bottom + room).min(screen[1]));
    Ok([x, y, end - x, foot - y])
}

#[cfg(windows)]
impl Desktop {
    /// The approved read that the guide was made from is of this app.
    pub(in crate::native_agent) fn has_read(&self, app: &str) -> bool {
        self.shared.is_none() && self.seen.as_ref().is_some_and(|seen| seen.app.as_deref() == Some(app))
    }

    /// One more look at the app in front, for one control. It leaves no
    /// observation, so nothing it saw can allow an input.
    pub(in crate::native_agent) fn find_control(
        &mut self,
        app: &str,
        name: &str,
        cancelled: &Arc<AtomicBool>,
    ) -> Result<Option<Spot>> {
        self.seen = None;
        if self.shared.is_some() || !super::super::input_monitor::armed() {
            return Err(STALE);
        }
        let read = super::json!({"version":1,"kind":"read","app":app,"view":"image"});
        let protocol::Action::Read(Some(app)) = protocol::Action::parse(&read)? else {
            return Err(STALE);
        };
        let result = self.read(Foreground::get()?, Some(app), &read, None, None, cancelled);
        let seen = self.seen.take();
        let bytes = self.finish_request(result, cancelled)?.bytes;
        let seen = seen.ok_or(STALE)?;
        let words = super::super::ocr::words(&bytes, [seen.image.width, seen.image.height])?;
        drop(bytes);
        super::check_cancel(cancelled)?;
        seen.window.check()?;
        let Some([x, y, w, h]) = place(&words, name) else {
            return Ok(None);
        };
        let pixel = |n: u32| i32::try_from(n).map_err(|_| STALE);
        let [left, top] = seen.image.physical([pixel(x)?, pixel(y)?], true)?;
        let [right, bottom] = seen.image.physical([pixel(x + w - 1)?, pixel(y + h - 1)?], true)?;
        let rect = around([left, top, right + 1, bottom + 1], win32::main_screen())?;
        let (window, at) = (seen.window, [(left + right) / 2, (top + bottom) / 2]);
        Ok(Some(Spot {
            rect,
            seen: seen.captured,
            stands: Box::new(move || window.stands(at)),
        }))
    }
}

#[cfg(not(windows))]
impl super::Desktop {
    pub(in crate::native_agent) fn has_read(&self, _: &str) -> bool {
        false
    }

    pub(in crate::native_agent) fn find_control(
        &mut self,
        _: &str,
        _: &str,
        _: &super::Arc<super::AtomicBool>,
    ) -> super::Result<Option<Spot>> {
        Err("The native desktop driver is unavailable.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(words: &[(&str, u32)]) -> Vec<Word> {
        // Ten pixels high and six wide for each letter.
        let word = |(text, x): &(&str, u32)| (text.to_string(), [*x, 20, text.chars().count() as u32 * 6, 10]);
        words.iter().map(word).collect()
    }

    #[test]
    fn a_control_is_found_only_as_one_label_of_its_own() {
        let menu = line(&[
            ("File", 10),
            ("Edit", 50),
            ("View", 90),
            ("More", 130),
            ("options", 157),
        ]);
        for (name, place_of) in [
            ("File", Some([10, 20, 24, 10])),
            ("Edit", Some([50, 20, 24, 10])),
            ("More options", Some([130, 20, 69, 10])),
            ("Export", None),
            ("Options", None),
            ("", None),
        ] {
            assert_eq!(place(std::slice::from_ref(&menu), name), place_of, "{name}");
        }
        let one = |words: &[(&str, u32)], name: &str| place(&[line(words)], name).is_some();
        assert!(one(&[("Export…", 10)], "Export") && one(&[("EXPORT", 10)], "Export"));
        assert!(one(&[("Save", 10), ("As...", 37)], "Save As"));
        assert!(one(&[("ตัวเลือก", 10), ("เพิ่มเติม", 60)], "ตัวเลือกเพิ่มเติม"));
        for sentence in [
            &[("Open", 10), ("the", 37), ("file", 58)][..],
            &[("Then", 10), ("open", 37)],
            &[("Open", 10), ("it", 37)],
        ] {
            assert!(!one(sentence, "Open"), "a word in a sentence is no control");
        }
        for other in [&[("File", 300)][..], &[("a", 10), ("file", 19), ("name", 46)]] {
            assert_eq!(place(&[menu.clone(), line(other)], "File"), None, "which one is meant?");
        }
        assert!(!one(&[("Files", 10)], "File") && !one(&[("File:", 10)], "File"));
    }

    #[test]
    fn only_text_on_the_main_screen_gets_a_circle_and_the_circle_stays_on_it() {
        let screen = [1920, 1080];
        assert_eq!(around([100, 200, 130, 210], screen), Ok([86, 186, 58, 38]));
        assert_eq!(around([2, 3, 30, 13], screen), Ok([0, 0, 44, 27]));
        assert_eq!(around([1900, 1070, 1920, 1080], screen), Ok([1886, 1056, 34, 24]));
        for outside in [
            [-5, 10, 20, 20],
            [10, -5, 20, 20],
            [1910, 10, 1930, 20],
            [10, 1075, 20, 1085],
            [1930, 10, 1950, 20],
            [20, 10, 20, 20],
        ] {
            assert!(around(outside, screen).is_err());
        }
    }

    #[test]
    fn a_click_counts_only_inside_the_circle() {
        let spot = Spot {
            rect: [10, 20, 30, 40],
            seen: Instant::now(),
            stands: Box::new(|| true),
        };
        for (at, inside) in [
            ([10, 20], true),
            ([39, 59], true),
            ([40, 30], false),
            ([20, 60], false),
            ([9, 30], false),
            ([i32::MIN, i32::MAX], false),
        ] {
            assert_eq!(spot.contains(at), inside);
        }
        assert!((spot.stands)());
    }
}
