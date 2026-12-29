//! Optional Windows GUI-Actor. Never search other profiles or download a model.
mod checkpoint;
#[cfg(test)]
pub(crate) mod eye;
mod inference;
mod language;
mod math;
mod preprocess;
mod tokenizer;
mod tool;
mod visual;
mod watch;
mod weights;
pub(super) use inference::{decode, Search};
pub(super) use tool::{line_at, locate_fields, Found};
pub(super) use watch::{parse_watch, watch_fields, WatchLimits};
use weights::Failure;

use super::{input_monitor, private_drive, session};
use std::{
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

/// Worker tag attached by the bar selector only. It is not an action,
/// an environment variable or a message field.
pub(crate) const PLANNER: &str = super::hosted::TOOLS;
pub(crate) const WATCH: &str = "--bar-watch-and-click";
pub(crate) const CLICK: &str = "--bar-locate-click";

/// The model of this worker sees pictures and may propose a search in them, as each task model of the bridge could.
/// Any other worker is left alone.
pub(crate) fn bind(mut launch: super::Invocation, on: bool) -> super::Invocation {
    if !on {
        return launch;
    }
    if on_this_pc(&launch) {
        launch.args.push(PLANNER.into());
        return launch;
    }
    super::hosted::with_tools(launch)
}

/// A local model that sees the window in front, or only the app picked in Private mode.
fn on_this_pc(launch: &super::Invocation) -> bool {
    let plain = super::profile(launch);
    plain.args.get(1).is_some_and(|flag| flag == "--local-visual") && super::visual_model(&plain).is_some()
        || super::private_bar::scope(&plain).is_some()
}

pub(super) fn unpack(launch: &super::Invocation, local_only: bool) -> std::io::Result<Option<super::Invocation>> {
    if launch.args.iter().any(|s| s.starts_with(CLICK) || s.starts_with(WATCH)) {
        let allowed = (launch.args == ["--native-agent", "--local-visual", CLICK] && click_enabled())
            || (launch.args == ["--native-agent", "--local-visual", WATCH] && watch_enabled());
        if !local_only || !allowed {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        let mut plain = launch.clone();
        plain.args.pop();
        if super::visual_model(&plain).is_none() {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        return Ok(Some(plain));
    }
    if !launch.args.iter().any(|s| s.starts_with(PLANNER)) {
        return Ok(None);
    }
    let mut plain = launch.clone();
    // The session checks the rest of a hosted worker like that of any other.
    let hosted = super::hosted::worker(launch).is_some_and(|worker| worker.tools);
    if !local_only || plain.args.pop().as_deref() != Some(PLANNER) || !hosted && !on_this_pc(&plain) {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    Ok(Some(plain))
}

pub(super) struct Request {
    pub(super) app: String,
    pub(super) description: String,
    click: bool,
    pub(super) watch: Option<WatchLimits>,
    /// Only for a search: the part of the picture to look at.
    pub(super) region: Option<[i32; 4]>,
}

impl Request {
    pub(super) fn click(&self) -> bool {
        self.click
    }
}

/// Reserve malformed forms as well. A mis-typed local query cannot fall
/// through to the main planner, a remote provider or an input proposal.
pub(crate) fn reserved(goal: &str) -> bool {
    let goal = goal.trim_start();
    ["/locate", "/watch"]
        .iter()
        .any(|prefix| goal.get(..prefix.len()).is_some_and(|v| v.eq_ignore_ascii_case(prefix)))
}

pub(crate) fn marked(command: &serde_json::Value) -> bool {
    matches!(command["type"].as_str(), Some("start" | "follow_up" | "drive"))
        && ["text", "previous_request"]
            .iter()
            .any(|k| command[*k].as_str().is_some_and(reserved))
}

pub(super) fn parse(goal: &str) -> Option<Request> {
    parse_fields(goal.strip_prefix("/locate ")?, false)
}

// Only the exact typed command can construct a click request. The planner
// decoder calls parse() above, which can only construct read-only requests.
pub(super) fn typed(goal: &str, click_enabled: bool) -> Option<Request> {
    if click_enabled {
        if let Some(fields) = goal.strip_prefix("/locate-click ") {
            return parse_fields(fields, true);
        }
    }
    parse(goal)
}

fn parse_fields(goal: &str, click: bool) -> Option<Request> {
    let (app, description) = goal.split_once(" | ")?;
    if !super::preview_goal(goal)
        || !private_drive::valid_name(app)
        || app.contains(['|', '/', '\\'])
        || !private_drive::valid_name(description)
        || description.contains('|')
        || goal.contains("<|")
        || (click
            && (app.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("vayun"))
                || app.starts_with("วายุน")
                || goal.chars().any(|c| {
                    matches!(c, '"' | '“' | '”' | '\u{061c}' | '\u{200b}'..='\u{200f}'
                        | '\u{2060}'..='\u{206f}' | '\u{feff}')
                })))
    {
        return None;
    }
    Some(Request {
        app: app.into(),
        description: description.into(),
        click,
        watch: None,
        region: None,
    })
}

pub(crate) fn enabled() -> bool {
    #[cfg(test)]
    if eye::open() {
        return true;
    }
    switched_on(|name| std::env::var_os(name))
}

/// One of the further switches, which count only together with the first.
fn also(name: &str) -> bool {
    #[cfg(test)]
    if eye::open() {
        return true;
    }
    enabled() && std::env::var_os(name).is_some_and(|value| value == "1")
}

/// On unless the launcher says otherwise. The files decide whether a task hears of it.
pub(crate) fn switched_on(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    var("VAYUN_NATIVE_LOCATOR").is_none_or(|x| x == "1")
        && var("VAYUN_LOCATE").is_none_or(|s| s.to_str().is_some_and(|s| !disabled(s)))
}

/// Whether a local model may also ask for a search before it saw any window. That takes the place of the first look
/// at the app, which the bridge always had, so the launcher has to ask for it.
pub(super) fn before_the_first_look() -> bool {
    enabled() && std::env::var_os("VAYUN_NATIVE_LOCATOR").is_some()
}

pub(super) fn request(goal: &str) -> Option<Request> {
    if watch_enabled() && goal.starts_with("/watch") {
        return parse_watch(goal);
    }
    enabled().then(|| typed(goal, click_enabled()))?
}

pub(super) fn watch_enabled() -> bool {
    also("VAYUN_NATIVE_WATCH_AND_CLICK")
}

pub(crate) fn watch_requested(command: &serde_json::Value) -> bool {
    super::visual_start(command)
        && command["text"]
            .as_str()
            .and_then(request)
            .is_some_and(|r| r.watch.is_some())
}

pub(super) fn click_enabled() -> bool {
    also("VAYUN_NATIVE_LOCATOR_CLICK")
}

/// What the launcher switched on: the search, its one click, repeated clicks.
pub(crate) fn switches() -> [bool; 3] {
    [enabled(), click_enabled(), watch_enabled()]
}

pub(crate) fn requested(command: &serde_json::Value) -> bool {
    super::visual_start(command) && command["text"].as_str().and_then(request).is_some()
}

pub(crate) fn click_requested(command: &serde_json::Value) -> bool {
    super::visual_start(command) && command["text"].as_str().and_then(request).is_some_and(|r| r.click)
}

pub(super) fn find(
    query: &Request,
    image: super::desktop::WindowImage,
    cancelled: &AtomicBool,
    valid_until: Instant,
) -> Result<String, &'static str> {
    if query.click || query.watch.is_some() {
        return Err("A click cannot use the read-only search.");
    }
    let [x, y] = position(query, image, cancelled, valid_until)?;
    Ok(format!(
        "Possible match in the approved image at ({x}, {y}) pixels from the top left. No input was sent."
    ))
}

pub(super) fn position(
    query: &Request,
    image: super::desktop::WindowImage,
    cancelled: &AtomicBool,
    valid_until: Instant,
) -> Result<[i32; 2], &'static str> {
    if query.watch.is_some() {
        return Err("A watch requires its own search.");
    }
    Search::default().position(query, image, cancelled, valid_until)
}

impl Search {
    pub(super) fn position(
        &mut self,
        query: &Request,
        image: super::desktop::WindowImage,
        cancelled: &AtomicBool,
        valid_until: Instant,
    ) -> Result<[i32; 2], &'static str> {
        let start = Instant::now();
        let stop = || {
            session::interrupted(cancelled)
                || !input_monitor::armed()
                || Instant::now() >= valid_until
                || start.elapsed() >= Duration::from_secs(240)
        };
        let unavailable = "Local search stopped or could not verify the image, model or target. No input was sent.";
        // An agreed area has its own search, one pass at a time.
        if query.watch.is_some_and(|w| w.region.is_some())
            || !enabled()
            || (query.click && !click_enabled())
            || (query.watch.is_some() && !watch_enabled())
            || stop()
        {
            return Err(unavailable);
        }
        let threshold = threshold().ok_or(unavailable)?;
        let png = image.into_png(&query.app)?;
        let candidate = self
            .infer(&png, &query.description, threshold, &stop)
            .ok_or(unavailable)?;
        if stop()
            || ![candidate.x, candidate.y]
                .iter()
                .all(|v| (0.0..=f64::from(i32::MAX)).contains(v) && v.fract() == 0.0)
        {
            return Err(unavailable);
        }
        Ok([candidate.x as i32, candidate.y as i32])
    }
}

fn threshold() -> Option<f64> {
    match std::env::var_os("VAYUN_LOCATE_MIN_SCORE") {
        None => Some(vayun_vision::locator::MIN_SCORE),
        Some(value) => {
            let set = value.to_str()?.trim().parse::<f64>().ok()?;
            (vayun_vision::locator::MIN_SCORE..=1.).contains(&set).then_some(set)
        }
    }
}

/// Whether the pinned files are there, by name and size. A planner that hears
/// of a tool without them would only ask the person in vain. Asked once for a
/// task, after the person agreed to its model.
pub(super) fn ready() -> bool {
    #[cfg(test)]
    if eye::open() {
        return true;
    }
    enabled() && weights::check(false).is_ok()
}

/// Only the explicit CLI diagnostic can request these checks. Opening Settings
/// and displaying the bar do not look for the files.
pub(crate) fn diagnostic() -> Option<&'static str> {
    let level = std::env::var("VAYUN_VERIFY_LOCATOR").ok()?;
    let mode = std::env::var_os("VAYUN_LOCATE").unwrap_or_default();
    report(&level, mode.to_str()?, weights::check)
}

fn disabled(mode: &str) -> bool {
    matches!(mode.trim().to_ascii_lowercase().as_str(), "off" | "0" | "false" | "no")
}

fn report(level: &str, mode: &str, check: impl FnOnce(bool) -> Result<(), Failure>) -> Option<&'static str> {
    let full = match level {
        "metadata" => false,
        "sha256" => true,
        _ => return None,
    };
    if disabled(mode) {
        return Some("GUI-Actor is disabled. No files checked.");
    }
    Some(match check(full) {
        Ok(()) if full => "GUI-Actor file sizes and SHA-256 verified. Inference was not tested.",
        Ok(()) => "GUI-Actor file sizes match. Contents and inference were not tested.",
        Err(Failure::Missing) => "The pinned GUI-Actor files are incomplete or missing.",
        Err(Failure::UnsafePath) => "Use a local GUI-Actor folder on a fixed disk without links or placeholders.",
        Err(Failure::Mismatch) => "The GUI-Actor files do not match the pinned revision.",
        Err(Failure::Unreadable) => "The GUI-Actor files could not be read.",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_exact_opted_in_typed_click_can_select_input() {
        let command = "/locate-click Notes | Save as";
        assert!(reserved(command));
        assert!(parse(command).is_none() && typed(command, false).is_none());
        assert!(typed(command, true).unwrap().click());
        assert!(!typed("/locate Notes | Save as", true).unwrap().click());
        for malformed in [
            "/locate-click Notes | Save as | again",
            "/LOCATE-CLICK Notes | Save",
            "/locate-click Vayun | Allow",
            "/locate-click Notes | “Allow”",
            "/locate-click Notes | Save\u{200b}as",
            " /locate-click Notes | Save",
            "/locate-click Notes | ",
        ] {
            assert!(reserved(malformed) && typed(malformed, true).is_none());
        }
    }

    #[test]
    fn reserved_forms_never_silently_fall_through_to_another_provider() {
        let good = "/locate Notes | บันทึกไฟล์";
        let req = parse(good).unwrap();
        assert_eq!((&*req.app, &*req.description), ("Notes", "บันทึกไฟล์"));
        for goal in [
            "/locate",
            " /locate X | Y",
            "/LOCATE X | Y",
            "/locate A | ",
            "/locate A | x|y",
            "/locate A | <|image_pad|>",
            "/locate Path\\A | open",
            "/locate A | a\nb",
        ] {
            assert!(reserved(goal));
            assert!(parse(goal).is_none());
        }
        assert!(marked(
            &serde_json::json!({"type":"follow_up","text":"again","previous_request":good})
        ));
        let drive = serde_json::json!({"dir":"command","type":"drive","mode":"act",
            "text":good,"task":"test","ui":["confirm_picture"]});
        assert!(marked(&drive));
        assert!(!requested(&drive));
        assert!(!reserved("Please locate File"));
    }

    #[test]
    fn file_evidence_is_explicit_and_never_claims_inference() {
        for level in ["", "yes", "1", "SHA256", " metadata"] {
            assert_eq!(report(level, "", |_| panic!()), None);
        }
        for mode in ["0", " OFF ", "False", "no"] {
            assert!(report("sha256", mode, |_| panic!()).unwrap().contains("disabled"));
        }
        for (level, expected) in [("metadata", false), ("sha256", true)] {
            let message = report(level, "", |full| {
                assert_eq!(full, expected);
                Ok(())
            })
            .unwrap();
            assert_eq!(message.contains("SHA-256 verified"), expected);
            assert!(message.contains("not tested"));
        }
    }
}
