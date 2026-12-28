//! What text is at the point of a click, for the warning in its question. A numbered line
//! is judged by its own words. A raw point has none, so look at the lines around it. The
//! answer never decides whether to ask, and never quotes the text.
use super::Desktop;
#[cfg(any(windows, test))]
use crate::native_agent::commitment::label::risky_visual;
use serde_json::Value;

#[cfg(any(windows, test))]
const UNKNOWN: &str = " · no recognized text is known at this point";
#[cfg(windows)]
const EMPTY: &str = " · no control is known at this point";

impl Desktop {
    /// Whether a raw point needs the caution, and what its question says when no text is
    /// known there. Uses the last approved read of the same window only.
    #[cfg(any(windows, test))]
    pub(in crate::native_agent) fn at_point(desktop: Option<&Self>, data: &Value) -> (bool, &'static str) {
        #[cfg(windows)]
        let seen = desktop
            .and_then(|desktop| desktop.seen.as_ref())
            // Without an app the point is on the screen and not in the picture.
            .filter(|seen| seen.app.is_some() && seen.app.as_deref() == data["app"].as_str());
        #[cfg(windows)]
        if let Some((list, seen)) = seen.and_then(|seen| Some((seen.controls.as_ref()?, seen))) {
            let (risky, unknown) = press(data, |point| list.at_pixel(&seen.image, point));
            return (risky, if unknown { EMPTY } else { "" });
        }
        #[cfg(windows)]
        let lines = seen
            .and_then(|seen| seen.lines.as_ref())
            .map_or(&[][..], |index| &index.0);
        #[cfg(not(windows))]
        let lines = desktop.map_or(&[][..], |_| &[]);
        judge(lines, data)
    }

    /// There is no native desktop to send a point to.
    #[cfg(not(any(windows, test)))]
    pub(in crate::native_agent) fn at_point(_: Option<&Self>, _: &Value) -> (bool, &'static str) {
        (false, "")
    }
}

#[cfg(any(windows, test))]
fn judge(lines: &[(String, [u32; 4])], data: &Value) -> (bool, &'static str) {
    let (sensitive, unknown) = press(data, |[x, y]| {
        let mut near = lines
            .iter()
            .filter(|(_, line)| beside(*line, (x.into(), y.into())))
            .peekable();
        (near.peek().is_some(), near.any(|(text, _)| risky_visual(text)))
    });
    (sensitive, if unknown { UNKNOWN } else { "" })
}

/// Whether something risky is at an end of this press, and whether nothing at
/// all is known at one of them. `at` answers for one point: known, risky.
#[cfg(any(windows, test))]
fn press(data: &Value, at: impl Fn([i32; 2]) -> (bool, bool)) -> (bool, bool) {
    let ends: &[[&str; 2]] = match data["kind"].as_str() {
        _ if data.get("element").is_some() => &[],
        Some("click" | "double_click" | "right_click") => &[["x", "y"]],
        // Either end can matter: what is dragged, and what it is dropped on.
        Some("drag") => &[["x", "y"], ["end_x", "end_y"]],
        _ => &[],
    };
    let (mut sensitive, mut unknown) = (false, false);
    for [x, y] in ends {
        let side = |key: &str| data[key].as_i64().and_then(|n| i32::try_from(n).ok());
        let (known, risky) = side(x).zip(side(y)).map_or((false, false), |(x, y)| at([x, y]));
        unknown |= !known;
        sensitive |= risky;
    }
    (sensitive, unknown)
}

/// Whether a point is on a line or on the button around it. A button leaves about the height
/// of its text above and below, and more at the sides.
#[cfg(any(windows, test))]
fn beside([x, y, w, h]: [u32; 4], (px, py): (i64, i64)) -> bool {
    let [x, y, w, h] = [x, y, w, h].map(i64::from);
    let (across, down) = ((h * 3).clamp(8, 64), h.clamp(8, 32));
    (x - across..x + w + across).contains(&px) && (y - down..y + h + down).contains(&py)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lines() -> Vec<(String, [u32; 4])> {
        [
            ("Open", [100, 100, 40, 12]),
            ("Delete", [400, 100, 50, 12]),
            ("ชำระเงิน", [100, 300, 60, 16]),
            ("$5 | Total", [400, 300, 60, 16]),
        ]
        .map(|(text, rect)| (text.to_owned(), rect))
        .into()
    }

    fn click(x: i64, y: i64) -> Value {
        json!({"version":1,"kind":"click","app":"Demo","x":x,"y":y})
    }

    #[test]
    fn a_point_on_or_next_to_a_sensitive_line_is_sensitive() {
        for (x, y, expected) in [
            // On the text.
            (120, 106, (false, "")),
            (425, 106, (true, "")),
            (130, 308, (true, "")),
            (430, 308, (true, "")),
            // On the button around it.
            (370, 106, (true, "")),
            (480, 90, (true, "")),
            (425, 122, (true, "")),
            // Away from every line.
            (425, 130, (false, UNKNOWN)),
            (250, 106, (false, UNKNOWN)),
            (0, 0, (false, UNKNOWN)),
            (i64::MAX, i64::MIN, (false, UNKNOWN)),
        ] {
            for kind in ["click", "double_click", "right_click"] {
                let mut action = click(x, y);
                action["kind"] = kind.into();
                assert_eq!(judge(&lines(), &action), expected, "{kind} {x} {y}");
            }
        }
    }

    #[test]
    fn a_plain_line_does_not_hide_a_sensitive_one_beside_it() {
        let mut lines = lines();
        lines.push(("Rename".into(), [400, 80, 50, 12]));
        assert_eq!(judge(&lines, &click(425, 91)), (true, ""));
        assert_eq!(judge(&lines, &click(425, 70)), (false, ""));
    }

    #[test]
    fn a_drag_is_judged_at_both_ends() {
        let drag = |x: i64, end: i64| json!({"kind":"drag","app":"Demo","x":x,"y":106,"end_x":end,"end_y":106});
        assert_eq!(judge(&lines(), &drag(120, 120)), (false, ""));
        assert_eq!(judge(&lines(), &drag(120, 425)), (true, ""));
        assert_eq!(judge(&lines(), &drag(425, 120)), (true, ""));
        assert_eq!(judge(&lines(), &drag(120, 250)), (false, UNKNOWN));
        assert_eq!(judge(&lines(), &drag(250, 425)), (true, UNKNOWN));
    }

    #[test]
    fn only_a_raw_press_is_judged_and_a_missing_read_is_unknown() {
        for action in [
            json!({"kind":"click","app":"Demo","element":2}),
            json!({"kind":"scroll","app":"Demo","x":425,"y":106,"direction":"down","pages":1}),
            json!({"kind":"point","x":425,"y":106}),
            json!({"kind":"key","app":"Demo","text":"Delete"}),
            json!({"kind":"type","app":"Demo","text":"Delete"}),
            json!({}),
        ] {
            assert_eq!(judge(&lines(), &action), (false, ""));
        }
        assert_eq!(judge(&[], &click(425, 106)), (false, UNKNOWN));
        assert_eq!(Desktop::at_point(None, &click(425, 106)), (false, UNKNOWN));
        assert_eq!(judge(&lines(), &json!({"kind":"click","app":"Demo"})), (false, UNKNOWN));
    }
}
