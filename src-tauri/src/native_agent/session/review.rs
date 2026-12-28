//! A service may require the user to intervene. A pause revokes every
//! previous target and approval. Time passing alone never resumes a task.
use super::super::drive_notice::{inspect_notice, Notice};
use super::*;
use crate::mcp_native::{CONTROLS, PIXELS, RECOGNIZED};

pub(super) const LOOK: &str =
    "Observe the same application again after the user resumes. Do not repeat the previous action.";
const VERIFY: &str = "Verification required. Complete it yourself, then press Resume.";
const LIMIT_REACHED: &str = "Rate limit reached. Wait until the service allows requests, then press Resume.";
const INCOMPLETE: &str = "No complete observation. Check the app with the user before continuing.";

pub(super) struct Review {
    // The target was supplied by the caller, never inferred from OCR.
    app: String,
    retry_at: Instant,
}

fn wait_message(seconds: u64) -> String {
    let unit = if seconds == 1 { "second" } else { "seconds" };
    format!("Rate limit reached. Wait {seconds} {unit}, then press Resume.")
}

impl Review {
    fn new(app: &str, notice: Notice, now: Instant) -> (Box<Self>, String) {
        let (seconds, reason) = match notice {
            Notice::Verification => (0, VERIFY.into()),
            Notice::RateLimit(Some(wait)) if wait > 0 => (wait, wait_message(wait)),
            _ => (0, LIMIT_REACHED.into()),
        };
        // The parser only accepts up to eight decimal digits.
        (
            Box::new(Self {
                app: app.to_owned(),
                retry_at: now + Duration::from_secs(seconds),
            }),
            reason,
        )
    }

    pub(super) fn blocked(&self, now: Instant) -> Option<String> {
        let remaining = self.retry_at.saturating_duration_since(now);
        (!remaining.is_zero()).then(|| wait_message(remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0)))
    }

    pub(super) fn covers(&self, data: &Value) -> bool {
        data["kind"] == READ
            && data.get("element").is_none()
            && data["app"].as_str() == Some(&self.app)
            && data["full"] != false
            && (data.get("view").is_none()
                || data["view"] == "both"
                || (data["view"] == "tree" && data["full"] == true))
    }
}

// Require the native header of a list of controls or of recognized text, and
// at least one visible row, for a fresh review. An image-only fallback, empty
// or partial tree or error caption is insufficient.
fn complete(content: &[Value]) -> bool {
    content.iter().any(|block| {
        if block["type"] != "text" {
            return false;
        }
        let Some(mut lines) = block["text"].as_str().map(str::lines) else {
            return false;
        };
        let Some(header) = lines.next().filter(|line| line.starts_with("Window ")) else {
            return false;
        };
        let mut next = lines.next();
        if next.is_some_and(|line| line.starts_with(CONTROLS)) {
            // The window itself is a row and shows nothing of what is in it.
            return lines
                .skip_while(|line| *line != "Tree: full")
                .any(|line| line.starts_with('\t'));
        }
        if next.is_some_and(|line| line == RECOGNIZED || line == PIXELS) {
            next = lines.next();
        }
        header.contains("; Visual: ")
            && next == Some("Tree: full")
            && lines.next().and_then(|s| s.split_once(' ')).is_some_and(|(n, row)| {
                n.parse::<usize>().is_ok_and(|n| n > 0)
                    && ["visual ", "status "]
                        .iter()
                        .any(|role| row.strip_prefix(role).is_some_and(|text| !text.trim().is_empty()))
            })
    })
}

impl<F: Fn(String)> Engine<F> {
    // Called only with already approved, scrubbed text blocks from a real
    // named-app read. Never take another capture or forward OCR to a model.
    pub(super) fn review_read(&mut self, task: &mut Task, app: &str, content: &[Value]) -> Option<String> {
        if let Some(notice) = inspect_notice(content) {
            let (review, reason) = Review::new(app, notice, Instant::now());
            task.review = Some(review);
            self.pause(task, &reason);
            return Some(format!("{reason} {LOOK}"));
        }
        if task.review.is_some() {
            if !complete(content) {
                self.invalidate(task);
                self.simple(task, "thinking");
                return Some(INCOMPLETE.into());
            }
            task.review = None;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_review_ends_only_with_all_that_the_window_shows() {
        let text = |text: &str| [json!({"type":"text","text":text})];
        let controls = format!("Window 1, App: \"Notes\"\n{CONTROLS} More.\nTree: full\n0 window Notes\n\t1 button Go");
        let lines = format!("Window 1, App: \"Notes\"; Visual: 00\n{RECOGNIZED}\nTree: full\n1 visual Go");
        for whole in [
            &controls,
            &lines,
            &lines.replace(RECOGNIZED, PIXELS),
            &lines.replace(&format!("{RECOGNIZED}\n"), ""),
        ] {
            assert!(complete(&text(whole)), "{whole}");
        }
        for part in [
            controls.replace("Tree: full", "Tree: partial, some controls were left out"),
            controls.replace("\n\t1 button Go", ""),
            controls.replace(CONTROLS, "Source: something else."),
            lines.replace("\n1 visual Go", ""),
            lines.replace("; Visual: 00", ""),
        ] {
            assert!(!complete(&text(&part)), "{part}");
        }
    }

    #[test]
    fn retry_after_rounds_up_without_sleep_or_an_automatic_resume() {
        let start = Instant::now();
        let (review, _) = Review::new("Notes", Notice::RateLimit(Some(2)), start);
        assert_eq!(
            review.blocked(start + Duration::from_millis(999)),
            Some(wait_message(2))
        );
        assert_eq!(
            review.blocked(start + Duration::from_millis(1999)),
            Some(wait_message(1))
        );
        assert!(review.blocked(start + Duration::from_secs(2)).is_none());
        for notice in [
            Notice::Verification,
            Notice::RateLimit(None),
            Notice::RateLimit(Some(0)),
        ] {
            let (review, reason) = Review::new("Notes", notice, start);
            assert!(review.blocked(start).is_none());
            assert!(reason.contains("press Resume"));
        }
    }
}
