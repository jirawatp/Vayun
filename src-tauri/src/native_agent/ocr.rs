//! Local OCR of an already approved, bounded window image. Only Windows' installed
//! recognizers are used. This module opens no windows, files or provider connections.
use super::locator;
use std::cell::{Cell, RefCell};
use std::marker::PhantomData;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};
use vayun_vision::picture::opaque;
use windows_future_ocr::{AsyncOperationCompletedHandler, AsyncStatus, IAsyncOperation};
use windows_ocr::{
    Foundation::Rect,
    Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::{OcrEngine, OcrResult},
    Storage::Streams::DataWriter,
    Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
};

const UNAVAILABLE: &str = "Local Windows OCR is unavailable for this window or language.";
const INVALID: &str = "The window image or OCR results could not be verified.";
const TIMEOUT: &str = "Local Windows OCR timed out. Observe the window again.";
const STOPPED: &str = "Local Windows OCR was stopped.";
/// For one picture, from its file to its text.
const LIMIT: Duration = Duration::from_secs(2);
/// How soon a stop is noticed.
const LOOK: Duration = Duration::from_millis(10);
const MAX_EDGE: u32 = 1280;
const MAX_LINES: u32 = 256;
const MAX_WORDS: u32 = 2048;
const MAX_TEXT: usize = 32 * 1024;

type Result<T> = std::result::Result<T, &'static str>;
type Line = (String, [u32; 4]);

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: paired with one successful RoInitialize on this same worker,
        // after all WinRT objects in the call have been released.
        unsafe { RoUninitialize() }
    }
}

#[track_caller]
fn native<T>(result: windows_ocr::core::Result<T>) -> Result<T> {
    // Never include a system message, path, or text from the frame in a diagnostic.
    #[cfg(test)]
    if let Err(e) = &result {
        eprintln!(
            "Windows OCR HRESULT {:08X} at line {}",
            e.code().0,
            std::panic::Location::caller().line()
        );
    }
    result.map_err(|_| UNAVAILABLE)
}

thread_local! {
    static KEEPS: Cell<bool> = const { Cell::new(false) };
    static KEPT: RefCell<Option<Recognizer>> = const { RefCell::new(None) };
}

/// Fields go in this order, so the engine is gone before its apartment is left.
struct Recognizer {
    engine: OcrEngine,
    _apartment: Apartment,
}

impl Recognizer {
    fn open() -> Result<Self> {
        // SAFETY: runs on the native agent's worker. If it is already in a
        // conflicting apartment, refuse the call without changing that apartment.
        native(unsafe { RoInitialize(RO_INIT_MULTITHREADED) })?;
        let apartment = Apartment;
        let engine = native(OcrEngine::TryCreateFromUserProfileLanguages())?;
        Ok(Self {
            engine,
            _apartment: apartment,
        })
    }
}

/// While this lives, its thread keeps the recognizer from one picture to the
/// next. A thread must not end with one: Windows would then release it while
/// it takes the thread apart, when COM may not be used any more.
pub(super) struct Keep(PhantomData<*const ()>);

pub(super) fn keep() -> Keep {
    KEEPS.set(true);
    Keep(PhantomData)
}

impl Keep {
    /// Gives its memory back until the next picture.
    pub(super) fn rest(&self) {
        drop(KEPT.take());
    }
}

impl Drop for Keep {
    fn drop(&mut self) {
        KEEPS.set(false);
        self.rest();
    }
}

fn finish(op: &IAsyncOperation<OcrResult>, until: Instant, stop: &dyn Fn() -> bool) -> Result<OcrResult> {
    if native(op.Status())? == AsyncStatus::Started {
        let (tx, rx) = mpsc::sync_channel(1);
        // Only signal completion here. Fetch results on the original MTA.
        native(op.SetCompleted(&AsyncOperationCompletedHandler::new(move |_, _| {
            let _ = tx.try_send(());
            Ok(())
        })))?;
        if let Err(reason) = wait(&rx, until, stop) {
            let _ = op.Cancel();
            return Err(reason);
        }
    }
    let result = op.GetResults();
    let _ = op.Close();
    native(result)
}

fn wait(done: &Receiver<()>, until: Instant, stop: &dyn Fn() -> bool) -> Result<()> {
    loop {
        if stop() {
            return Err(STOPPED);
        }
        let left = until.saturating_duration_since(Instant::now());
        match done.recv_timeout(left.min(LOOK)) {
            Ok(()) => return Ok(()),
            Err(RecvTimeoutError::Timeout) if left > LOOK => {}
            Err(_) => return Err(TIMEOUT),
        }
    }
}

fn validate(png: &[u8], [w, h]: [u32; 2]) -> Result<()> {
    if !(1..=MAX_EDGE).contains(&w)
        || !(1..=MAX_EDGE).contains(&h)
        || !(45..=8 * 1024 * 1024).contains(&png.len())
        || !png.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
        || png[16..20] != w.to_be_bytes()
        || png[20..24] != h.to_be_bytes()
        || !png.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82")
    {
        return Err(INVALID);
    }
    Ok(())
}

/// The pixels of a picture of this size and no other.
fn pixels(png: &[u8], size: [u32; 2]) -> Result<Vec<u8>> {
    validate(png, size)?;
    let decoded = locator::decode(png).filter(|(_, found)| *found == size);
    decoded.map(|(rgb, _)| rgb).ok_or(INVALID)
}

fn bitmap(rgb: &[u8], [w, h]: [u32; 2]) -> Result<SoftwareBitmap> {
    let mut bgra = Vec::with_capacity(rgb.len() / 3 * 4);
    opaque(rgb, &mut bgra);
    let writer = native(DataWriter::new())?;
    native(writer.WriteBytes(&bgra))?;
    let buffer = native(writer.DetachBuffer())?;
    // The layout that recognition has had so far. At most 6.25 MiB.
    native(SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        w as i32,
        h as i32,
        BitmapAlphaMode::Premultiplied,
    ))
}

fn bounds(words: impl Iterator<Item = Result<Rect>>, [w, h]: [u32; 2]) -> Result<[u32; 4]> {
    let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
    for word in words {
        let rect = word?;
        let x2 = rect.X + rect.Width;
        let y2 = rect.Y + rect.Height;
        // Positive comparisons also reject NaN, infinities, inverted and empty boxes.
        if !(rect.X >= 0.0 && rect.Y >= 0.0 && rect.X < x2 && rect.Y < y2 && x2 <= w as f32 && y2 <= h as f32) {
            return Err(INVALID);
        }
        left = left.min(rect.X.floor() as u32);
        top = top.min(rect.Y.floor() as u32);
        right = right.max(x2.ceil() as u32);
        bottom = bottom.max(y2.ceil() as u32);
    }
    if left >= right || top >= bottom {
        return Err(INVALID);
    }
    Ok([left, top, right - left, bottom - top])
}

fn label(text: &[u16], remaining: &mut usize) -> Result<String> {
    if text.len() > 1000 {
        return Err(INVALID);
    }
    let value = String::from_utf16(text).map_err(|_| INVALID)?;
    if value.trim().is_empty()
        || value.chars().count() > 500
        || value
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    {
        return Err(INVALID);
    }
    *remaining = remaining.checked_sub(value.len()).ok_or(INVALID)?;
    Ok(value)
}

/// Text and [left, top, width, height] in source image pixels. Do not
/// silently truncate a frame. An incomplete set could hide a duplicate.
///
/// Given up at a stop that the caller knows of. Not every caller may ask the
/// input monitor here: the counter can move once more after a click of our
/// own, and only the caller can tell that from a touch.
pub(super) fn lines(png: &[u8], size: [u32; 2], stop: &dyn Fn() -> bool) -> Result<Vec<Line>> {
    let until = Instant::now() + LIMIT;
    flat(&pixels(png, size)?, size, until, stop)
}

/// The same from pixels in the order red, green and blue.
pub(super) fn lines_of(rgb: &[u8], size: [u32; 2], stop: &dyn Fn() -> bool) -> Result<Vec<Line>> {
    flat(rgb, size, Instant::now() + LIMIT, stop)
}

fn flat(rgb: &[u8], size: [u32; 2], until: Instant, stop: &dyn Fn() -> bool) -> Result<Vec<Line>> {
    #[cfg(test)]
    if let Some(lines) = painted::lines(rgb) {
        return Ok(lines);
    }
    Ok(scan(rgb, size, false, until, stop)?.into_iter().flatten().collect())
}

/// The same reading with a place for each word. A menu bar is one line.
pub(super) fn words(png: &[u8], size: [u32; 2], stop: &dyn Fn() -> bool) -> Result<Vec<Vec<Line>>> {
    let until = Instant::now() + LIMIT;
    scan(&pixels(png, size)?, size, true, until, stop)
}

fn scan(rgb: &[u8], size: [u32; 2], split: bool, until: Instant, stop: &dyn Fn() -> bool) -> Result<Vec<Vec<Line>>> {
    if size.iter().any(|side| !(1..=MAX_EDGE).contains(side)) || rgb.len() != (size[0] * size[1] * 3) as usize {
        return Err(INVALID);
    }
    let recognizer = KEPT.take().map_or_else(Recognizer::open, Ok)?;
    let found = recognize(&recognizer.engine, rgb, size, split, until, stop)?;
    // Only after a success. One that failed or was given up may still be busy.
    if KEEPS.get() {
        KEPT.set(Some(recognizer));
    }
    Ok(found)
}

fn recognize(
    engine: &OcrEngine,
    rgb: &[u8],
    size: [u32; 2],
    split: bool,
    until: Instant,
    stop: &dyn Fn() -> bool,
) -> Result<Vec<Vec<Line>>> {
    let max = native(OcrEngine::MaxImageDimension())?;
    if size.into_iter().any(|n| n > max) {
        return Err(INVALID);
    }
    let bitmap = bitmap(rgb, size)?;
    if Instant::now() >= until {
        return Err(TIMEOUT);
    }
    let result = finish(&native(engine.RecognizeAsync(&bitmap))?, until, stop)?;
    native(bitmap.Close())?;
    let rows = native(result.Lines())?;
    let count = native(rows.Size())?;
    if count > MAX_LINES {
        return Err(INVALID);
    }
    let mut remaining = MAX_TEXT;
    let mut budget = MAX_WORDS;
    let mut output = Vec::with_capacity(count as usize);
    for row in 0..count {
        if Instant::now() >= until {
            return Err(TIMEOUT);
        }
        let line = native(rows.GetAt(row))?;
        let raw = native(line.Text())?;
        let text = label(&raw, &mut remaining)?;
        let words = native(line.Words())?;
        let len = native(words.Size())?;
        budget = budget.checked_sub(len).ok_or(INVALID)?;
        let rect = |i: u32| native(native(words.GetAt(i))?.BoundingRect());
        if !split {
            output.push(vec![(text, bounds((0..len).map(rect), size)?)]);
            continue;
        }
        // The line above was counted. Its words are the same text again.
        let mut again = raw.len().saturating_mul(3);
        let mut row = Vec::with_capacity(len as usize);
        for i in 0..len {
            let word = native(native(words.GetAt(i))?.Text())?;
            row.push((label(&word, &mut again)?, bounds(std::iter::once(rect(i)), size)?));
        }
        output.push(row);
    }
    if Instant::now() >= until {
        return Err(TIMEOUT);
    }
    Ok(output)
}

/// Wine recognizes no text. Some painted pictures of a test window
/// (`desktop_driver/capture/painted.rs`) stand for a form, and their lines
/// come from the pixels and from nothing else.
#[cfg(test)]
pub(crate) mod painted {
    use super::Line;

    /// The form, and what the picture after it has in addition.
    pub(crate) const FORM: u32 = 101;
    pub(crate) const OPENED: u32 = 102;
    pub(crate) const SENT: u32 = 103;
    /// Another picture of the same text.
    pub(crate) const SPINS: u32 = 104;
    /// The only text in the game of `desktop_driver/testbed.rs`, over its area.
    pub(crate) const SCORE: &str = "Score 12";

    pub(super) fn lines(pixels: &[u8]) -> Option<Vec<Line>> {
        let line = |(text, place): (&str, [u32; 4])| (text.to_owned(), place);
        let seed = match pixels {
            [0, 0, seed, 1, 0, again, ..] if seed == again => u32::from(*seed),
            _ if crate::desktop_driver::testbed::is_game(pixels) => return Some(vec![line((SCORE, [20, 8, 80, 16]))]),
            _ => return None,
        };
        let more = match seed {
            FORM | SPINS => None,
            OPENED => Some("Notes opened"),
            SENT => Some("Message sent"),
            _ => return None,
        };
        let form = [
            ("My notes", [20, 20, 80, 16]),
            ("Open", [20, 60, 60, 20]),
            ("Send message", [20, 100, 120, 20]),
        ];
        Some(
            form.into_iter()
                .chain(more.map(|text| (text, [20, 260, 120, 16])))
                .map(line)
                .collect(),
        )
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};

    // Synthetic 182 x 68 PNG of the word OPEN, black on white.
    pub(crate) const SAMPLE: &str = concat!(
        "iVBORw0KGgoAAAANSUhEUgAAALYAAABECAIAAACjyFhBAAAAAXNSR0IArs4c6QAAAARnQU1BAACxjwv8YQUAAAAJcEhZcwAA",
        "DsMAAA7DAcdvqGQAAAOzSURBVHhe7dTBruQgDETR/v+fnpGIEpFrg8Eh4S3qLEO5Gkuof/9Eun78IHKnJyIBPREJ6IlIQE9E",
        "AnoiEtATkYCeiAT0RCSgJyIBPREJ6IlIQE9EAnoiEtATkYCeiATefSK/Nka7ODyGLQYHUljarmXOkxh52yuXwJ4dnGzg2Ax2",
        "VRhNYWm7ljlPYuRt6y+BJUewwuDAJNadmEthabeWUWM2/4HFl8CG41h0x/Q8NhYMpbC0W8uoMZv/wMpLYL1ZrKswmsLSTbVM",
        "302Fv7HsEtjtwlzB0Im5E3PtpBs+MOclmUhh6R3Td1Phb6y5BBa7MHfHdMFQwVAjVuNAEWYQyGGpwYHKePIzay6BxcZ341hj",
        "kKFGDDhjpnhsAjksNThQGU9+ZsElsNWBoQaOFQx5MSY8nDFTPDaBHNuJL50fGox9acElsNXsYhz2xpnwMhZnzBSPTSDH7XQ/",
        "WoOxLy24BLaaXYzD3jgTXsbijJnisQnkuJ342PqtkczHnl4CK+W2YoUp4bEJuDhjpnhsAjmtztb32kjmY08vgZVyW7HClPDY",
        "BCwOFCOZKSg8tDL47o6Hge89vQRWym3FClPCYxOoMXpirp0cx8aik+kcDQa+9/QSWCm3FStMCY9T0Lmklo1FJ4Mj29A/3eLp",
        "JbBSbitWmBIez0PhgaF5bCz6mSenWzy9BFbKbcUKU8LjSWi7MDePjUU/g9P+30x9tMvTS2Cl3FasMCU8noGqGqPd8LiwsxPo",
        "HO3y9BJYKbcVK0wJjwegwcWZsalQ2IlAnWl93+jpJbBSbitWmBIem0AOS9+p5XHRyrS+b7TgEthqdjEOe+NMeJkElr5Ty+MC",
        "mSvmftxrwSWw1exiHPbGmfAyCSx9p5bHJzfmftxrwSWw1YGhBo4VDHkxJlJY+k4tj0+IHUn7Zbs1l8BiB4YMDhQMFQw1YrNY",
        "+k4tjys2ab9st+YSWOzCXIXRE3MFQ43YLJa+U8vjCpIWB3ZYdgkuV0knL8y1k1NY+k4tj+8QBqZ3WHkJ7jeJdRVGu+FxLM3q",
        "1+IUEAamd1h8Ca44jEV3TEf5QSzN6tfi1EK+xugO6y/BLQewwuDAwMgIlmb1a3FqIV9jdIdXLsFFuzjs4czYVIilWf1anLow",
        "cmFuh3cvwY0rjHZxeHK8haVZ/VqcujByYW6HP3EJ+cv0RCSgJyIBPREJ6IlIQE9EAnoiEtATkYCeiAT0RCSgJyIBPREJ6IlI",
        "QE9EAnoiEtATkYCeiAT0RCSgJyIBPREJ/AfyK0CPNcLWAAAAAABJRU5ErkJggg==",
    );

    fn lines(png: &[u8], size: [u32; 2]) -> Result<Vec<Line>> {
        super::lines(png, size, &|| false)
    }

    #[test]
    fn rejects_wrong_image_size_before_starting_windows_ocr() {
        let png = STANDARD.decode(SAMPLE).unwrap();
        assert!(validate(&png, [182, 68]).is_ok());
        for size in [[0, 68], [182, 0], [181, 68], [182, 69], [1281, 68]] {
            assert_eq!(lines(&png, size), Err(INVALID));
        }
        assert_eq!(lines(&png[..24], [182, 68]), Err(INVALID));
        assert_eq!(lines(&png[..png.len() - 1], [182, 68]), Err(INVALID));
        // Whole at both ends, but its pixels do not match their checksum.
        let mut wrong = png.clone();
        wrong[200] ^= 1;
        assert!(validate(&wrong, [182, 68]).is_ok());
        assert_eq!(lines(&wrong, [182, 68]), Err(INVALID));
        let rgb = pixels(&png, [182, 68]).unwrap();
        assert_eq!(rgb.len(), 182 * 68 * 3);
        for size in [[0, 0], [182, 67], [68, 91], [1281, 1]] {
            assert_eq!(lines_of(&rgb, size, &|| false), Err(INVALID));
        }
    }

    #[test]
    fn a_wait_ends_with_the_answer_a_stop_or_the_limit() {
        let far = Instant::now() + Duration::from_secs(60);
        let (tx, rx) = mpsc::sync_channel(1);
        let asked = Cell::new(0);
        let third = || {
            asked.set(asked.get() + 1);
            asked.get() == 3
        };
        assert_eq!(wait(&rx, far, &third), Err(STOPPED));
        assert_eq!(asked.get(), 3);
        assert_eq!(wait(&rx, Instant::now(), &|| false), Err(TIMEOUT));
        let soon = Instant::now() + 3 * LOOK;
        assert_eq!(wait(&rx, soon, &|| false), Err(TIMEOUT));
        assert!(Instant::now() >= soon);
        tx.send(()).unwrap();
        assert_eq!(wait(&rx, far, &|| false), Ok(()));
        // Windows dropped the handler without a call.
        drop(tx);
        assert_eq!(wait(&rx, far, &|| false), Err(TIMEOUT));
    }

    #[test]
    fn a_recognizer_is_kept_only_while_its_thread_asked_for_it() {
        let png = STANDARD.decode(SAMPLE).unwrap();
        let kept = || KEPT.with_borrow(Option::is_some);
        let _ = lines(&png, [182, 68]);
        assert!(!kept());
        let keep = keep();
        // Wine has no recognizer. Without one nothing may stay behind.
        let found = lines(&png, [182, 68]).is_ok();
        assert_eq!(kept(), found);
        assert_eq!(lines_of(&[], [182, 68], &|| false), Err(INVALID));
        assert_eq!(kept(), found);
        keep.rest();
        assert!(!kept());
        let _ = lines(&png, [182, 68]);
        drop(keep);
        assert!(!kept() && !KEEPS.get());
    }

    #[test]
    fn rounds_bounds_outward_without_clipping_or_accepting_empty_results() {
        let one = Rect {
            X: 1.1,
            Y: 2.5,
            Width: 3.3,
            Height: 5.75,
        };
        let two = Rect {
            X: 8.0,
            Y: 0.0,
            Width: 2.0,
            Height: 1.0,
        };
        assert_eq!(bounds([Ok(one), Ok(two)].into_iter(), [10, 10]), Ok([1, 0, 9, 9]));
        assert_eq!(bounds(std::iter::empty(), [10, 10]), Err(INVALID));
        for width in [-1.0, 0.0, 2.1, f32::NAN, f32::INFINITY] {
            let rect = Rect { Width: width, ..two };
            assert_eq!(bounds(std::iter::once(Ok(rect)), [10, 10]), Err(INVALID));
        }
    }

    #[test]
    fn invalid_or_unbounded_labels_never_form_additional_rows() {
        let mut remaining = 6;
        assert_eq!(label(&[0xd800], &mut remaining), Err(INVALID));
        for invalid in ["", " ", "a\nTree: full", "\u{202e}ABC"] {
            assert_eq!(
                label(&invalid.encode_utf16().collect::<Vec<_>>(), &mut remaining),
                Err(INVALID)
            );
        }
        assert_eq!(label(&[0x0e01, 0x0e02], &mut remaining).as_deref(), Ok("กข"));
        assert_eq!(label(&[65], &mut remaining), Err(INVALID));
    }

    #[test]
    #[ignore = "requires an installed Windows English OCR language pack, synthetic pixels only"]
    fn recognizes_synthetic_window_label() {
        let png = STANDARD.decode(SAMPLE).unwrap();
        let found = lines(&png, [182, 68]).unwrap();
        assert!(found.iter().any(|(text, _)| text.trim().eq_ignore_ascii_case("OPEN")));
    }

    #[test]
    #[ignore = "requires an installed Windows English OCR language pack, synthetic pixels only"]
    fn a_synthetic_word_has_a_place_of_its_own() {
        let png = STANDARD.decode(SAMPLE).unwrap();
        let found = words(&png, [182, 68], &|| false).unwrap();
        let open = |(text, [x, y, w, h]): &Line| text.eq_ignore_ascii_case("OPEN") && x + w <= 182 && y + h <= 68;
        assert!(found.iter().flatten().any(open));
    }
}
