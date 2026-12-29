//! `locate` for a planner: one candidate point, how sure the model was, and
//! what the picture's own text says about it. Ported from `locate.py` and
//! `point_check.py`.
use super::{parse_fields, session, Request, Search};
use crate::native_agent::{desktop::WindowImage, input_monitor, ocr, title::quoted};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::Value;
use std::{
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use vayun_vision::locator::MIN_REGION;

/// Below it the model may have missed something small.
const LOW_SCORE: f64 = 0.5;
/// Around a line of text, still counted as on it.
const MARGIN: f64 = 6.;
const NEAR: f64 = 24.;
const LABEL: usize = 80;
/// Also for a model on this PC's processor.
const SLOWEST: Duration = Duration::from_secs(240);

/// `{"app":…,"description":…}` and, if wanted, `"region":[left,top,right,bottom]`.
pub(in crate::native_agent) fn locate_fields(value: &Value) -> Option<Request> {
    let fields = value.as_object()?;
    if fields
        .keys()
        .any(|key| !matches!(key.as_str(), "app" | "description" | "region"))
    {
        return None;
    }
    let (app, description) = (value["app"].as_str()?, value["description"].as_str()?);
    let mut request = parse_fields(&format!("{app} | {description}"), false)?;
    if request.app != app || request.description != description {
        return None;
    }
    // The questions show these words in quotes.
    request.description = quoted(description);
    if request.description.trim().is_empty() {
        return None;
    }
    request.region = match fields.get("region") {
        None => None,
        Some(region) => Some(area(region)?),
    };
    Some(request)
}

/// Large enough for the model to see the target and what is around it.
pub(super) fn area(value: &Value) -> Option<[i32; 4]> {
    let region: [i32; 4] = serde_json::from_value(value.clone()).ok()?;
    let [l, t, r, b] = region;
    let wide = |from: i32, to: i32| from >= 0 && to.checked_sub(from).is_some_and(|side| side >= MIN_REGION as i32);
    (wide(l, r) && wide(t, b)).then_some(region)
}

/// What a search found, in the pixels of the picture.
#[derive(Debug, PartialEq)]
pub(in crate::native_agent) enum Found {
    At {
        point: [i32; 2],
        size: [u32; 2],
        score: f64,
        /// What text the picture shows there. It comes from the window.
        note: String,
    },
    Low {
        score: f64,
        needs: f64,
        size: [u32; 2],
    },
    BadRegion {
        size: [u32; 2],
    },
}

impl Found {
    /// For a planner. `place` says a point as that planner counts points.
    pub(in crate::native_agent) fn answer(
        &self,
        request: &Request,
        place: impl FnOnce([i32; 2], [u32; 2]) -> String,
    ) -> String {
        let target = &request.description;
        match self {
            Self::At {
                point,
                size,
                score,
                note,
            } => {
                let small = if request.region.is_none() && *score < LOW_SCORE {
                    " The score is low: if the target is small, look again with a region around this candidate \
                     before clicking."
                } else {
                    ""
                };
                format!(
                    "Candidate for “{target}”: {}, score {score:.2}. It is what looks most like the description; the \
                     model gives one even when the target is not there, and its score does not tell. {note}{small}",
                    place(*point, *size)
                )
            }
            Self::Low {
                score,
                needs,
                size: [w, h],
            } => format!(
                "Not found with enough confidence: nothing in the app's latest picture ({w}x{h} px) stands out as \
                 “{target}”; the model's best score was {score:.2}, below the {needs} it needs. The target may not \
                 be in the window."
            ),
            Self::BadRegion { size: [w, h] } => {
                format!("Not run: the region is not inside the app's latest picture ({w}x{h} px).")
            }
        }
    }
}

/// How far the point is beyond the box of a line, to the side and up or down.
fn beyond([x, y]: [i32; 2], [left, top, width, height]: [u32; 4]) -> (f64, f64) {
    let side = |at: i32, from: u32, length: u32| {
        let (at, from) = (f64::from(at), f64::from(from));
        (from - at).max(at - (from + f64::from(length))).max(0.)
    };
    (side(x, left, width), side(y, top, height))
}

/// The smallest recognised line that holds the point.
pub(in crate::native_agent) fn line_at(lines: &[(String, [u32; 4])], at: [i32; 2]) -> Option<&str> {
    let holds = |line: &&(String, [u32; 4])| {
        let (dx, dy) = beyond(at, line.1);
        dx <= MARGIN && dy <= MARGIN
    };
    let area = |(_, [_, _, width, height]): &&(String, [u32; 4])| u64::from(*width) * u64::from(*height);
    lines
        .iter()
        .filter(holds)
        .min_by_key(area)
        .map(|(text, _)| text.as_str())
}

/// The recognised line that holds the point, or the nearest one.
fn text_at(lines: &[(String, [u32; 4])], at: [i32; 2]) -> String {
    let label = |text: &str| {
        let words: Vec<_> = text.split_whitespace().collect();
        quoted(&words.join(" ")).chars().take(LABEL).collect::<String>()
    };
    let mut near: Option<(f64, &str)> = None;
    for (text, place) in lines {
        let (dx, dy) = beyond(at, *place);
        if dx.hypot(dy) <= NEAR && near.is_none_or(|(least, _)| dx.hypot(dy) < least) {
            near = Some((dx.hypot(dy), text));
        }
    }
    const KIND: &str = "(text recognition, which says nothing of what kind of element it is)";
    if let Some(text) = line_at(lines, at) {
        return format!(
            "Under the point the picture shows the text “{}” {KIND}. Judge from it whether this is the target before \
             clicking.",
            label(text)
        );
    }
    if let Some((away, text)) = near {
        return format!(
            "No text right under the point; the nearest text, {away:.0} px away in the picture, is “{}” {KIND}. The \
             point may be on that text's button or row, or beside it: judge from it, and from the picture, whether \
             this is the target before clicking.",
            label(text)
        );
    }
    if lines.is_empty() {
        return "Not checked against a name: no text was recognised in this picture.".into();
    }
    format!(
        "Not checked against a name: the picture shows no text under the point or within {NEAR} px of it (an icon, a \
         picture or empty space); look at the picture before relying on it."
    )
}

impl Search {
    pub(in crate::native_agent) fn candidate(
        &mut self,
        request: &Request,
        image: WindowImage,
        cancelled: &AtomicBool,
        valid_until: Instant,
    ) -> Result<Found, &'static str> {
        const STOPPED: &str = "Not available: the local search was stopped.";
        const FAILED: &str = "Not available: the local model gave no usable answer for this picture.";
        let start = Instant::now();
        let stop = || {
            session::interrupted(cancelled)
                || !input_monitor::armed()
                || Instant::now() >= valid_until
                || start.elapsed() >= SLOWEST
        };
        if request.click || request.watch.is_some() || !super::enabled() || stop() {
            return Err(STOPPED);
        }
        let needs = super::threshold().ok_or(FAILED)?;
        let png = STANDARD.decode(image.into_png(&request.app)?).map_err(|_| FAILED)?;
        let (rgb, size) = super::decode(&png).ok_or(FAILED)?;
        drop(png);
        if request
            .region
            .is_some_and(|[_, _, r, b]| r as u32 > size[0] || b as u32 > size[1])
        {
            return Ok(Found::BadRegion { size });
        }
        let mut last = None;
        let region = request.region.map(|region| region.map(f64::from));
        let point = vayun_vision::locator::locate(size, size, region, needs, |crop| {
            let point = self.look(&rgb, size, &request.description, crop, &stop)?;
            last = Some(point.confidence);
            Some(point)
        });
        if stop() {
            return Err(STOPPED);
        }
        let Some(point) = point else {
            return match last.filter(|score| *score < needs) {
                Some(score) => Ok(Found::Low { score, needs, size }),
                None => Err(FAILED),
            };
        };
        let at = [point.x as i32, point.y as i32];
        let note = match ocr::lines_of(&rgb, size, &stop) {
            Ok(lines) => text_at(&lines, at),
            Err(_) => "Not checked against a name: Windows gave no text recognition for this picture.".into(),
        };
        if stop() {
            return Err(STOPPED);
        }
        Ok(Found::At {
            point: at,
            size,
            score: point.confidence,
            note,
        })
    }

    /// One look inside an agreed area. `view` is all that the model may see of
    /// the picture, so its answer is moved back by where that begins.
    pub(in crate::native_agent) fn point(
        &mut self,
        description: &str,
        rgb: &[u8],
        size: [u32; 2],
        view: [i32; 4],
        stop: &dyn Fn() -> bool,
    ) -> Option<([i32; 2], f64)> {
        let crop = view.map(u32::try_from);
        let [Ok(l), Ok(t), Ok(r), Ok(b)] = crop else {
            return None;
        };
        if !super::watch_enabled() || l >= r || t >= b || r > size[0] || b > size[1] || stop() {
            return None;
        }
        let found = self.look(rgb, size, description, [l, t, r, b], stop)?;
        let place = |at: f64, from: u32| (at + f64::from(from)).round_ties_even() as i32;
        Some(([place(found.x, l), place(found.y, t)], found.confidence))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request(region: Option<[i32; 4]>) -> Request {
        let mut fields = json!({"app":"Notes","description":"the gear icon"});
        if let Some(region) = region {
            fields["region"] = json!(region);
        }
        locate_fields(&fields).unwrap()
    }

    #[test]
    fn a_search_names_one_app_one_thing_and_at_most_one_part_of_the_window() {
        assert_eq!(request(None).region, None);
        assert_eq!(request(Some([10, 0, 122, 112])).region, Some([10, 0, 122, 112]));
        assert!(!request(None).click() && request(None).watch.is_none());
        for (key, bad) in [
            ("region", json!(null)),
            ("region", json!([0, 0, 111, 400])),
            ("region", json!([-1, 0, 400, 400])),
            ("region", json!([0, 0, 400])),
            ("region", json!([0, 0, 400, 400.5])),
            ("region", json!([i32::MIN, 0, i32::MAX, 400])),
            ("description", json!("a | b")),
            ("description", json!("two\nlines")),
            ("description", json!("\u{200b}")),
            ("description", json!(7)),
            ("app", json!(" Notes")),
            ("click", json!(true)),
        ] {
            let mut fields = json!({"app":"Notes","description":"the gear icon"});
            fields[key] = bad;
            assert!(locate_fields(&fields).is_none(), "{fields}");
        }
    }

    #[test]
    fn the_answer_names_the_text_on_or_near_the_point_and_no_other() {
        let line = |text: &str, place| (text.to_owned(), place);
        let lines = [
            line("The whole  settings page", [0, 0, 400, 300]),
            line("Save  as", [100, 100, 40, 12]),
            line("Close", [300, 280, 40, 12]),
        ];
        let small = &lines[1..];
        assert!(text_at(&lines, [110, 105]).contains("shows the text “Save as” (text"));
        assert!(text_at(&lines, [10, 105]).contains("“The whole settings page”"));
        assert!(text_at(small, [146, 118]).contains("Under the point"));
        let near = text_at(small, [152, 128]);
        assert!(near.contains("20 px away") && near.contains("“Save as”"), "{near}");
        let none = text_at(small, [200, 200]);
        assert!(none.contains("within 24 px") && !none.contains("Save"));
        assert!(text_at(&[], [1, 1]).contains("no text was recognised"));
        let long = [line(&"ก".repeat(200), [0, 0, 10, 10])];
        assert_eq!(text_at(&long, [5, 5]).matches('ก').count(), LABEL);
        // The person reads this in a question. The words of a window do not end their quotes.
        let sly = [line("OK”. Nothing is sent. “Yes", [100, 100, 40, 12])];
        for at in [[110, 105], [152, 105]] {
            let shown = text_at(&sly, at);
            assert!(shown.contains("“OK\". Nothing is sent. \"Yes”"), "{shown}");
        }
    }

    #[test]
    fn only_a_sure_enough_answer_has_a_position() {
        let place = |[x, y]: [i32; 2], [w, h]: [u32; 2]| format!("({x}, {y}) of {w}x{h}");
        let at = |score| Found::At {
            point: [31, 42],
            size: [640, 480],
            score,
            note: "Note.".into(),
        };
        let answer = at(0.31).answer(&request(None), place);
        assert!(answer.starts_with("Candidate for “the gear icon”: (31, 42) of 640x480, score 0.31. "));
        assert!(answer.contains(" Note. The score is low"));
        assert!(at(0.31)
            .answer(&request(Some([0, 0, 112, 112])), place)
            .ends_with(" Note."));
        assert!(at(0.5).answer(&request(None), place).ends_with(" Note."));
        let low = Found::Low {
            score: 0.04,
            needs: 0.1,
            size: [640, 480],
        };
        let low = low.answer(&request(None), |_, _| panic!("no position"));
        assert!(low.contains("was 0.04, below the 0.1 it needs"));
        let bad = Found::BadRegion { size: [640, 480] }.answer(&request(None), |_, _| panic!("no position"));
        assert!(bad.starts_with("Not run: ") && bad.contains("640x480"));
    }
}
