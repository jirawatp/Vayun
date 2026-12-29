//! One whole display, for a step that names no app. Its question comes first
//! and says that everything visible there is shared, so which display it is
//! gets chosen for the question and stays that one.
//!
//! A click on such a picture goes to whatever window is at that point. The
//! question names its program, which Windows says. Right before the click the
//! same window has to be there and the pixels around the point the same.
//! Everything else needs the window in front, as before.
use super::{
    check_cancel,
    protocol::{Image, Input},
    win32::{self, Foreground, Over, OverGuard},
    Desktop, Readout, Result, SENT, STALE,
};
use serde_json::{json, Value};
use std::{
    sync::{atomic::AtomicBool, Arc},
    time::Instant,
};

/// How a planner names it. No program can have this name. Its points are
/// pixels of the picture, as with every app. A client names nothing, and its
/// points are pixels of the desktop.
pub(in crate::native_agent) const WHOLE: &str = "*whole screen*";

const MOVED: &str = "The screens changed since the question. Read the screen again. No input was sent.";
const OTHER: &str = "The screen changed around this point. Read it again. No input was sent.";
const ONLY_CLICKS: &str = "On a picture of the whole screen only click, double_click and right_click work. Read the app by its name for anything else. No input was sent.";
const OUTSIDE: &str = "The point is outside the picture of the screen. No input was sent.";
const NO_SCREEN: &str = "Windows did not say which screens there are. Nothing was captured.";
const ISOLATED: &str = "This run may see one program only. Name its app. Nothing was captured.";
/// Pixels of the picture around the point that have to be as they were.
const REACH: u32 = 16;

/// Whether this read or click is for the whole screen.
pub(in crate::native_agent) fn whole(action: &Value) -> bool {
    let app = action.get("app").map(Value::as_str);
    matches!(app, None | Some(Some(WHOLE)))
        && action.get("element").is_none()
        && match action["kind"].as_str() {
            Some("read" | "click" | "double_click" | "right_click") => true,
            // Without a name these go to the window in front.
            Some(_) => app.is_some(),
            None => false,
        }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Display {
    name: String,
    /// Left, top, width and height on the desktop, as in `Image`.
    rect: [i32; 4],
    /// For the question and the model: which one, its size and the app in front.
    about: String,
}

struct Shown {
    display: Display,
    image: Image,
    bytes: Vec<u8>,
    captured: Instant,
}

struct Aim {
    action: Value,
    over: Over,
    /// The same point in the picture.
    pixel: [u32; 2],
}

/// What the last question and the last picture were about.
#[derive(Default)]
pub(super) struct Screen {
    asked: Option<Display>,
    seen: Option<Shown>,
    aim: Option<Aim>,
}

impl Screen {
    /// Keeps the choice of a question that is still open.
    pub(super) fn forget(&mut self) {
        self.seen = None;
        self.aim = None;
    }
}

#[cfg(test)]
impl Screen {
    /// Where the last picture was taken: left, top, width and height.
    pub(super) fn shown(&self) -> Option<[i32; 4]> {
        Some(self.seen.as_ref()?.display.rect)
    }
}

/// The display with most of the window in front, or else the main one.
fn pick(displays: &[(String, [i32; 4])], front: Option<([i32; 4], String)>) -> Option<Display> {
    let shared = |[l, t, r, b]: [i32; 4], window: [i32; 4]| {
        let side = |low: i32, high: i32| i64::from(high.saturating_sub(low).max(0));
        side(l.max(window[0]), r.min(window[2])) * side(t.max(window[1]), b.min(window[3]))
    };
    let main = |area: &[i32; 4]| area[..2] == [0, 0];
    let best = front.as_ref().and_then(|(window, app)| {
        let best = displays.iter().max_by_key(|(_, area)| shared(*area, *window))?;
        (shared(best.1, *window) > 0).then_some((best, Some(app)))
    });
    let ((name, area), app) = best.or_else(|| Some((displays.iter().find(|(_, area)| main(area))?, None)))?;
    let [left, top, right, bottom] = *area;
    let (width, height) = (right.checked_sub(left)?, bottom.checked_sub(top)?);
    let which = match displays.len() {
        1 => "the whole screen",
        _ if main(area) => "the whole main screen",
        2 => "the whole second screen",
        _ => "one whole screen, not the main one",
    };
    let front = app.map(|app| format!(", where {app} is in front")).unwrap_or_default();
    Some(Display {
        name: name.clone(),
        rect: [left, top, width, height],
        about: format!("{which} ({width} x {height} pixels){front}"),
    })
}

impl Shown {
    /// The point on the desktop, and in the picture.
    fn place(&self, action: &Value) -> Result<([i32; 2], [u32; 2])> {
        let side = |key: &str| action[key].as_i64().and_then(|n| i32::try_from(n).ok()).ok_or(OUTSIDE);
        let [x, y] = [side("x")?, side("y")?];
        let ([left, top, width, height], size) = (self.image.rect, [self.image.width, self.image.height]);
        if action["app"] == WHOLE {
            let pixel = [u32::try_from(x), u32::try_from(y)];
            let [Ok(px), Ok(py)] = pixel else { return Err(OUTSIDE) };
            let at = self.image.physical([x, y], true).map_err(|_| OUTSIDE)?;
            return Ok((at, [px, py]));
        }
        let scaled = |n: i32, origin: i32, extent: i32, size: u32| {
            let offset = i64::from(n) - i64::from(origin);
            (0..i64::from(extent))
                .contains(&offset)
                .then(|| (offset * i64::from(size) / i64::from(extent)) as u32)
                .ok_or(OUTSIDE)
        };
        Ok((
            [x, y],
            [scaled(x, left, width, size[0])?, scaled(y, top, height, size[1])?],
        ))
    }
}

impl Desktop {
    /// Chooses the display for the question that comes now, and says which.
    pub(in crate::native_agent) fn ask_screen(&mut self) -> Result<String> {
        #[cfg(test)]
        if let Some(script) = &mut self.script {
            return script.screen();
        }
        if std::env::var_os("VAYUN_FOREGROUND_PID").is_some() || self.shared.is_some() {
            return Err(ISOLATED);
        }
        let display = pick(&crate::desktop_driver::displays(), win32::front()).ok_or(NO_SCREEN)?;
        let about = display.about.clone();
        self.screen.asked = Some(display);
        Ok(about)
    }

    /// The program that an input without the name of an app goes to, and the
    /// point on the desktop if it is a click on the picture of a screen.
    pub(in crate::native_agent) fn under(&mut self, action: &Value) -> Result<(String, Option<[i32; 2]>)> {
        #[cfg(test)]
        if let Some(script) = &mut self.script {
            return script.under(action);
        }
        self.screen.aim = None;
        if !whole(action) {
            let front = self.seen.as_ref().filter(|seen| seen.app.is_none()).ok_or(STALE)?;
            return Ok((front.window.app.clone(), None));
        }
        if !matches!(action["kind"].as_str(), Some("click" | "double_click" | "right_click")) {
            return Err(ONLY_CLICKS);
        }
        let seen = self.screen.seen.as_ref().ok_or(STALE)?;
        let (at, pixel) = seen.place(action)?;
        let over = Over::below(at)?;
        let name = over.name();
        self.screen.aim = Some(Aim {
            action: action.clone(),
            over,
            pixel,
        });
        Ok((name, Some(at)))
    }

    /// The picture of the display that the question named.
    pub(super) fn read_screen(&mut self, screen: Screen, action: &Value, cancel: &Arc<AtomicBool>) -> Result<Readout> {
        let display = screen.asked.ok_or(MOVED)?;
        if self.shared.is_some() || !matches!(action.get("view").map(Value::as_str), None | Some(Some("image"))) {
            return Err(STALE);
        }
        let captured = Instant::now();
        let frame = self.connect(cancel)?.capture_display(&display.name, cancel)?;
        if frame.image.rect != display.rect {
            return Err(MOVED);
        }
        let [left, top, width, height] = display.rect;
        let (w, h) = (frame.image.width, frame.image.height);
        let label = if action["app"] == WHOLE {
            format!("Image: {w}x{h} px\nEverything visible on {}.", display.about)
        } else {
            // Keys, text, a scroll and a drag still go to the window in front, which has its own proof. Without one
            // they need a read of the app by its name.
            let read = json!({"kind":"read","view":"image"});
            let front = Foreground::get().and_then(|window| {
                let app = window.app.clone();
                self.read(window, None, &read, None, None, cancel).map(|_| app)
            });
            let keys = match front {
                Ok(app) => format!(" Keys, text, scroll and drag go to {app}, the window in front."),
                Err(_) => " Name an app and read it before keys, text, a scroll or a drag.".into(),
            };
            format!(
                "Everything visible on {}. Image {w} x {h}. Desktop rectangle ({left}, {top}), {width} x {height}. \
                 Click with absolute desktop pixels: x = {left} + image x * {width} / {w}, y = {top} + image y * \
                 {height} / {h}.{keys} Read again after input.",
                display.about
            )
        };
        check_cancel(cancel)?;
        Image::fresh(captured)?;
        self.screen.seen = Some(Shown {
            display,
            image: frame.image,
            bytes: frame.bytes.clone(),
            captured,
        });
        Ok(Readout {
            label,
            png: frame.png,
            bytes: frame.bytes,
        })
    }

    /// The approved click, on the window that its question named.
    pub(super) fn click_screen(
        &mut self,
        screen: Screen,
        action: &Value,
        input: &Input<'_>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<Value>> {
        let Input::Click { button, count, .. } = *input else {
            return Err(ONLY_CLICKS);
        };
        let (Some(seen), Some(aim)) = (screen.seen, screen.aim.filter(|aim| aim.action == *action)) else {
            return Err(STALE);
        };
        if self.shared.is_some() {
            return Err(STALE);
        }
        let guard = OverGuard::arm(aim.over, seen.captured, cancel)?;
        let driver = self.driver.as_mut().ok_or(STALE)?;
        let now = driver.capture_display(&seen.display.name, cancel)?;
        // Not the picture of the question once more: that one would be equal and prove nothing.
        if !now.image.successor_of(&seen.image) {
            return Err(MOVED);
        }
        if !crate::picture::same_around(&seen.bytes, &now.bytes, aim.pixel, REACH) {
            return Err(OTHER);
        }
        crate::native_agent::input_monitor::before_dispatch()?;
        let result = driver.click_over([button, now.image.capture_id()], count, guard, cancel);
        crate::native_agent::input_monitor::after_dispatch(result.is_ok());
        result?;
        Ok(vec![json!({"type":"text","text":SENT})])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: [i32; 4] = [-1280, 0, 0, 1024];
    const MAIN: [i32; 4] = [0, 0, 2560, 1440];

    fn screens(areas: &[[i32; 4]]) -> Vec<(String, [i32; 4])> {
        areas.iter().map(|area| (format!("{area:?}"), *area)).collect()
    }

    #[test]
    fn the_question_names_the_screen_with_the_window_in_front() {
        let about = |areas: &[[i32; 4]], front: Option<[i32; 4]>| {
            let found = pick(&screens(areas), front.map(|area| (area, "notepad".to_owned())));
            found.map(|display| (display.rect, display.about))
        };
        let main = [0, 0, 2560, 1440];
        let on = ", where notepad is in front";
        for (areas, front, rect, expected) in [
            (
                &[MAIN][..],
                None,
                main,
                "the whole screen (2560 x 1440 pixels)".to_owned(),
            ),
            (
                &[MAIN],
                Some([5, 5, 9, 9]),
                main,
                format!("the whole screen (2560 x 1440 pixels){on}"),
            ),
            // Most of it is on the main one, then on the other.
            (
                &[LEFT, MAIN],
                Some([-10, 0, 90, 50]),
                main,
                format!("the whole main screen (2560 x 1440 pixels){on}"),
            ),
            (
                &[LEFT, MAIN],
                Some([-90, 0, 10, 50]),
                [-1280, 0, 1280, 1024],
                format!("the whole second screen (1280 x 1024 pixels){on}"),
            ),
            // It is on none of them, so it is not in front of one either.
            (
                &[LEFT, MAIN],
                Some([0, 9000, 10, 9050]),
                main,
                "the whole main screen (2560 x 1440 pixels)".into(),
            ),
        ] {
            assert_eq!(about(areas, front), Some((rect, expected)));
        }
        assert_eq!(about(&[], None), None);
        assert_eq!(about(&[LEFT], None), None, "no main screen is known");
    }

    #[test]
    fn a_planner_counts_in_the_picture_and_a_client_on_the_desktop() {
        // Half as wide and high as the screen, which is left of the main one.
        let display = pick(&screens(&[LEFT, MAIN]), Some((LEFT, String::new()))).unwrap();
        let shown = Shown {
            image: Image::blank([640, 512], display.rect),
            display,
            bytes: Vec::new(),
            captured: Instant::now(),
        };
        let place = |app: Option<&str>, x: i64, y: i64| {
            let mut action = json!({"kind":"click","x":x,"y":y});
            if let Some(app) = app {
                action["app"] = app.into();
            }
            shown.place(&action).ok()
        };
        assert_eq!(place(Some(WHOLE), 0, 0), Some(([-1280, 0], [0, 0])));
        assert_eq!(place(Some(WHOLE), 639, 511), Some(([-2, 1022], [639, 511])));
        assert_eq!(
            place(None, -1, 1023),
            Some(([-1, 1023], [639, 511])),
            "never moved to another pixel"
        );
        assert_eq!(place(None, -1280, 1), Some(([-1280, 1], [0, 0])));
        for (app, x, y) in [
            (Some(WHOLE), 640, 0),
            (Some(WHOLE), -1, 0),
            (None, 0, 0),
            (None, -1281, 0),
            (None, -5, 1024),
            (None, i64::from(i32::MAX) + 1, 0),
        ] {
            assert_eq!(place(app, x, y), None, "{x} {y}");
        }
    }

    #[test]
    fn only_a_read_or_a_click_without_an_app_is_for_the_screen() {
        for (action, expected) in [
            (json!({"kind":"read"}), true),
            (json!({"kind":"right_click","x":1,"y":1}), true),
            (json!({"kind":"read","app":WHOLE}), true),
            // Refused with a reason later on.
            (json!({"kind":"type","app":WHOLE,"text":"a"}), true),
            (json!({"kind":"type","text":"a"}), false),
            (json!({"kind":"click","element":1}), false),
            (json!({"kind":"read","app":"Notes"}), false),
            (json!({"kind":"read","app":5}), false),
            (json!({}), false),
        ] {
            assert_eq!(whole(&action), expected, "{action}");
        }
        assert!(
            !crate::native_agent::desktop::activate::app_name(WHOLE),
            "no program can be called that"
        );
    }
}
