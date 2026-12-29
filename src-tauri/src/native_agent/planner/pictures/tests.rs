use super::*;
use crate::{
    model_ref::ModelRef,
    native_agent::{
        fake_model::{busy, window},
        planner::{RULES, UNSAFE_TEXT},
    },
};

fn launch(marker: &str, provider: &str, model: &str) -> Invocation {
    Invocation {
        program: Default::default(),
        cwd: Default::default(),
        args: ["--native-agent", marker, hosted::PICTURES].map(Into::into).into(),
        env: vec![
            ("VAYUN_PROVIDER".into(), provider.into()),
            ("VAYUN_MODEL".into(), model.into()),
        ],
    }
}

pub(in crate::native_agent::planner) fn realtime_planner(brain: crate::brain::Brain) -> Planner {
    let model = hosted::brain_model(brain);
    Planner::new(&launch("--realtime-bar", brain.id(), model), "Save the note").unwrap()
}

/// The request that follows an approved read of Notes, as a realtime worker gets it.
pub(in crate::native_agent::planner) fn after_read(planner: &mut Planner, png: String) -> Request {
    let read = Turn::Action(json!({"version":1,"kind":"read","app":"Notes","view":"image"}));
    planner.conversation.check(&read, planner.remaining).unwrap();
    let model = planner.model.clone();
    let body = planner
        .conversation
        .request(&model, Some("Notes, short caption"))
        .unwrap();
    let image = WindowImage::fixture("Notes", png).unwrap();
    planner.show(Request::Json(body), Some(image), 20, None).unwrap()
}

#[test]
fn a_point_of_the_grid_is_the_pixel_that_python_takes() {
    // From `_pixel` of live_brain.py, ties included.
    for (side, points) in [
        (1280, [(1, 1), (2, 3), (250, 320), (333, 426), (500, 640), (999, 1278)]),
        (800, [(1, 1), (2, 2), (250, 200), (333, 266), (500, 400), (999, 798)]),
        (2, [(1, 0), (2, 0), (250, 0), (500, 0), (501, 1), (999, 1)]),
        (4, [(1, 0), (166, 0), (167, 1), (500, 2), (833, 2), (834, 3)]),
        (6, [(100, 0), (300, 2), (500, 2), (700, 4), (900, 4), (901, 5)]),
    ] {
        for (at, expected) in points {
            assert_eq!(pixel(at, side), expected, "{at} of {side}");
        }
        assert_eq!((pixel(0, side), pixel(1000, side)), (0, u64::from(side) - 1));
    }
    // What the history says about a step points at the same pixel again.
    for side in [1, 2, 3, 97, 640, 1000, 1001, 1280] {
        for at in 0..=1000 {
            let there = pixel(at, side);
            assert!(there < u64::from(side));
            assert!(grid(there, side) <= 1000);
            assert_eq!(pixel(grid(there, side), side), there, "{at} of {side}");
        }
    }
}

#[test]
fn a_picture_has_the_size_that_a_scaling_server_would_make_it() {
    // The examples of the provider's guide to coordinates. Its rounding ends one pixel lower at 2000x1500, and
    // 1270x952 has as many patches.
    for (window, sent) in [
        ([1075, 1520], [924, 1307]),
        ([1920, 1080], [1456, 819]),
        ([2000, 1500], [1270, 952]),
        ([3840, 2160], [1456, 819]),
        ([1092, 1092], [1092, 1092]),
        ([1280, 720], [1280, 720]),
        ([1, 1], [1, 1]),
    ] {
        assert_eq!(unscaled(window), sent);
    }
    // Every size that the driver can give, and each of them fits.
    for longer in [1000, 1137, 1279, 1280] {
        for other in (1..=1280).step_by(13) {
            for window in [[longer, other], [other, longer]] {
                let sent @ [width, height] = unscaled(window);
                assert!(width.div_ceil(28) * height.div_ceil(28) <= 1568, "{window:?}");
                let points = Points::Scaled(Map { source: window, sent });
                for axis in [0, 1] {
                    let end = u64::from(sent[axis]) - 1;
                    for at in [0, 1.min(end), end / 3, end] {
                        let there = points.there(at, axis).unwrap();
                        assert!(there < u64::from(window[axis]));
                        assert_eq!(points.back(there, axis), Some(at), "{at} in {window:?}");
                    }
                    assert_eq!(points.there(end + 1, axis), None);
                }
            }
        }
    }
}

#[test]
fn a_realtime_answer_is_moved_to_the_window_and_never_clamped() {
    let mut planner = realtime_planner(crate::brain::Brain::QwenOmni);
    let request = after_read(&mut planner, window([1280, 800]));
    let Request::Picture(shown) = request else {
        panic!("expected a picture")
    };
    let answer = |action: Value| {
        shown
            .expect
            .read(&json!({"action":action}).to_string())
            .and_then(|turn| match turn {
                Turn::Action(action) => Some(action),
                _ => None,
            })
    };
    let click = |x: Value, y: Value| json!({"version":1,"kind":"click","app":"Notes","x":x,"y":y});
    assert_eq!(
        answer(click(json!(500), json!(1000))),
        Some(click(json!(640), json!(799)))
    );
    let drag = |points: [u32; 4]| {
        let [x, y, end_x, end_y] = points;
        json!({"version":1,"kind":"drag","app":"Notes","x":x,"y":y,"end_x":end_x,"end_y":end_y})
    };
    assert_eq!(answer(drag([0, 0, 1000, 1000])), Some(drag([0, 0, 1279, 799])));
    for bad in [
        click(json!(1001), json!(1)),
        click(json!(-1), json!(1)),
        click(json!("5"), json!(1)),
        // Two points of the grid that are one pixel are no drag.
        drag([1, 1, 1, 1]),
    ] {
        assert!(answer(bad.clone()).is_none(), "{bad}");
    }
}

#[test]
fn the_history_keeps_no_picture_and_repeats_the_points_as_the_model_gave_them() {
    let mut planner = realtime_planner(crate::brain::Brain::GeminiLive);
    let Request::Picture(shown) = after_read(&mut planner, window([1280, 800])) else {
        panic!("expected a picture")
    };
    let said = r#"{"action":{"version":1,"kind":"click","app":"Notes","x":500,"y":250}}"#;
    let turn = shown.expect.read(said).unwrap();
    planner.conversation.check(&turn, 20).unwrap();
    planner.keep_grid();
    let last = planner.conversation.history.back().unwrap();
    assert_eq!((&last["action"]["x"], &last["action"]["y"]), (&json!(640), &json!(200)));
    let body = planner.conversation.request("m", Some("Clicked")).unwrap();
    let input: Value = serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(
        input["recent_steps"][1],
        json!({"action":{"version":1,"kind":"click","app":"Notes","x":500,"y":250},"feedback":"Clicked"})
    );
    assert!(!body.to_string().contains("iVBOR"));
}

#[test]
fn the_rules_fit_what_the_request_brings() {
    let (pixels, points) = (rules(None, false), rules(None, true));
    assert!(pixels.contains(PIXELS) && !pixels.contains(GRID));
    assert!(points.contains(GRID) && !points.contains(PIXELS));
    assert_eq!(points.len() - GRID.len(), pixels.len() - PIXELS.len());
    let first = rules(Some(false), false);
    assert!(first.contains("propose a read with") && first != guide::START);
    for (scaled, how) in [(false, PIXELS), (true, GRID)] {
        assert_eq!(rules(Some(true), scaled), guide::rules(guide::Evidence::Picture(how)));
    }
    assert!(!pixels.contains(RULES));
}

#[test]
fn a_picture_is_put_into_its_request_with_one_copy() {
    let png = "iVBORw0KGgo=".repeat(60_000);
    let body = |url: &str| {
        json!({"model":"m","messages":[
            {"role":"system","content":"Rules"},
            {"role":"user","content":[
                // The person's words can look like the empty field.
                {"type":"text","text":r#"{"url":""} "url":"" \"url\":\"\""#},
                {"type":"image_url","image_url":{"url":url}}]}
        ]})
    };
    let wire = with_png(&body(""), &png).unwrap();
    assert_eq!(
        wire,
        serde_json::to_string(&body(&format!("data:image/png;base64,{png}"))).unwrap()
    );
    assert_eq!(wire.capacity(), wire.len(), "one buffer of the right size");
    // No empty field, or a second one.
    assert!(with_png(&body("taken"), &png).is_none());
    assert!(with_png(&json!([{"url":""},{"url":""}]), &png).is_none());
}

#[test]
fn a_realtime_picture_stays_under_the_limit_of_its_server() {
    let go = AtomicBool::new(false);
    let mut planner = realtime_planner(crate::brain::Brain::QwenOmni);
    let small = window([1280, 800]);
    assert!(small.len() <= REALTIME);
    let large = busy([1280, 800]);
    let mut wire = |png: &str, longest: u32| {
        planner.conversation.history.clear();
        let Request::Picture(mut shown) = after_read(&mut planner, png.to_owned()) else {
            panic!("expected a picture")
        };
        let own = shown.png.as_ptr();
        let sent = shown.realtime(longest, &go).unwrap();
        // One that goes as it is is moved, not copied.
        assert_eq!(sent.as_ptr() == own, sent == png);
        sent
    };
    assert_eq!(wire(&small, 0), small, "a small one goes as it is");
    for (png, longest) in [(&large, 0), (&small, 640), (&large, 640)] {
        let sent = wire(png, longest);
        assert!(sent.starts_with("/9j/") && sent.len() <= REALTIME, "{}", sent.len());
    }
    // As in live_brain.py, anything but a number leaves the size alone.
    for (set, expected) in [
        (None, 0),
        (Some(""), 0),
        (Some("large"), 0),
        (Some("-1"), 0),
        (Some(" 960 "), 960),
    ] {
        assert_eq!(longest(set), expected);
    }
    let stop = AtomicBool::new(true);
    let request = after_read(&mut realtime_planner(crate::brain::Brain::QwenOmni), large);
    assert_eq!(realtime(request, &stop).err(), Some(STOPPED));
}

#[test]
fn only_a_marked_worker_shows_pictures() {
    for provider in ["openai", "openrouter", "google", "deepseek", "anthropic"] {
        for marker in ["--cloud-bar", "--cloud-handoff"] {
            let mut spec = launch(marker, provider, "sees-all");
            assert!(takes(&spec) && Planner::new(&spec, "Save the note").unwrap().sees());
            spec.args.pop();
            assert!(!takes(&spec) && !Planner::new(&spec, "Save the note").unwrap().sees());
        }
    }
    let dry = Invocation {
        args: ["--native-agent", "--cloud-bar", hosted::DRY, hosted::PICTURES]
            .map(Into::into)
            .into(),
        ..launch("--cloud-bar", "openai", "sees-all")
    };
    assert!(takes(&dry) && Planner::new(&dry, "Save the note").unwrap().sees());
    let env = ModelRef::parse("ollama/llama3.2-vision").unwrap().env().into();
    let local = Invocation {
        env,
        ..launch("--cloud-bar", "openai", "sees-all")
    };
    assert!(Planner::new(&local, "Save the note").is_err());
}

fn step(kind: &str, app: &str) -> Value {
    json!({"version":1,"kind":kind,"app":app,"x":3,"y":4})
}

fn look(app: &str) -> Value {
    json!({"version":1,"kind":"read","app":app,"view":"image"})
}

fn system(body: &Value) -> &str {
    body["messages"][0]["content"].as_str().unwrap()
}

/// One turn of a hosted worker. The caller answers for the model, and nothing is sent.
fn turn(
    planner: &mut Planner,
    app: Option<&str>,
    answer: Value,
    check: impl Fn(&Value, Option<&Expect>),
) -> Result<Turn, &'static str> {
    let image = app.map(|app| WindowImage::fixture(app, window([90, 60])).unwrap());
    let go = AtomicBool::new(false);
    planner.next_with(app.map(|_| "Untitled - Notes"), image, &go, async |_, _, request, _| {
        if let Request::Picture(shown) = request {
            check(&shown.body, Some(&shown.expect));
            return shown.expect.read(&json!({"action":answer}).to_string()).ok_or(INVALID);
        }
        let (body, expect) = request.text()?;
        check(&body, None);
        expect.read(&json!({"action":answer}).to_string()).ok_or(INVALID)
    })
}

#[test]
fn a_private_task_shows_its_one_app_and_takes_no_step_in_another() {
    let spec = launch("--cloud-bar", "openai", "sees-all");
    let start = |goal: &str| {
        let mut planner = Planner::new(&spec, goal).unwrap();
        planner.confine("Notes");
        // The session asks for no plan here. The planner does not rely on it.
        planner.enable_bar_plans();
        planner
    };
    let private = |body: &Value, _: Option<&Expect>| {
        let rules = system(body);
        assert!(rules.contains(PIXELS) && rules.contains(super::super::PRIVATE) && !rules.contains("run_plan"));
        let data = &body["messages"][1]["content"];
        let data: Value = serde_json::from_str(data.as_str().unwrap()).unwrap();
        assert_eq!(data["private_app"], "Notes");
    };
    let mut planner = start("Save it");
    assert_eq!(
        turn(&mut planner, None, look("Notes"), private).ok().map(action),
        Some(look("Notes"))
    );
    let click = turn(&mut planner, Some("Notes"), step("click", "Notes"), private);
    assert_eq!(click.ok().map(action), Some(step("click", "Notes")));
    for (first, bad) in [
        (true, look("Mail")),
        (true, json!({"version":1,"kind":"list_apps"})),
        (true, json!({"version":1,"kind":"activate","app":"Mail"})),
        (false, step("click", "Mail")),
        (false, look("Mail")),
    ] {
        let mut planner = start("Save it");
        if !first {
            turn(&mut planner, None, look("Notes"), private).unwrap();
        }
        let answer = turn(&mut planner, (!first).then_some("Notes"), bad.clone(), private);
        assert!(answer.is_err(), "{bad}");
    }
    // A request that names the app looks there first, as with a local model. The person still approves the read.
    let mut planner = start("Read Notes");
    let quiet = |_: &Value, _: Option<&Expect>| panic!("a request before the first look");
    assert_eq!(
        turn(&mut planner, None, Value::Null, quiet).ok().map(action),
        Some(look("Notes"))
    );
}

fn action(turn: Turn) -> Value {
    let Turn::Action(action) = turn else {
        panic!("expected a step")
    };
    action
}

#[test]
fn a_background_task_gets_its_own_rules_in_the_points_its_model_gives() {
    use crate::native_agent::background_drive::{
        planner_editor, BAR, EDITOR_BAR, GESTURE_BAR, HANDOFF, HANDOFF_EDITOR, HANDOFF_MULTI_EDITOR, MULTI_EDITOR_BAR,
    };
    let brain = crate::brain::Brain::QwenOmni;
    for (marker, provider, model, profiles) in [
        (
            "--cloud-bar",
            "openai",
            "sees-all",
            [BAR, GESTURE_BAR, EDITOR_BAR, MULTI_EDITOR_BAR],
        ),
        (
            "--cloud-handoff",
            "openai",
            "sees-all",
            [HANDOFF, HANDOFF, HANDOFF_EDITOR, HANDOFF_MULTI_EDITOR],
        ),
        (
            "--realtime-bar",
            brain.id(),
            hosted::brain_model(brain),
            [BAR, GESTURE_BAR, EDITOR_BAR, MULTI_EDITOR_BAR],
        ),
        (
            hosted::REALTIME_HANDOFF,
            brain.id(),
            hosted::brain_model(brain),
            [HANDOFF, HANDOFF, HANDOFF_EDITOR, HANDOFF_MULTI_EDITOR],
        ),
    ] {
        let points = brain.id() == provider;
        for flag in profiles {
            let mut spec = launch(marker, provider, model);
            spec.args.push(flag.into());
            let mut planner = Planner::new(&spec, "Save the note").unwrap();
            planner.enable_bar_plans();
            assert!(
                planner.sees() && !planner.visual && planner.batch_capacity(20) == 0,
                "{flag}"
            );
            planner.conversation.check(&Turn::Action(look("Notes")), 20).unwrap();
            let body = planner.conversation.request("m", Some("Untitled")).unwrap();
            let image = WindowImage::fixture("Notes", window([90, 60])).unwrap();
            let Ok(Request::Picture(shown)) = planner.show(Request::Json(body), Some(image), 20, None) else {
                panic!("expected a picture")
            };
            let rules = system(&shown.body);
            assert!(rules.contains("background app") && !rules.contains("run_plan") && !rules.contains("Private mode"));
            assert_eq!(rules.contains(GRID), points, "{flag}");
            // An editor's caption is dropped, so nothing else tells its model the size.
            assert_eq!(rules.contains("The image is 90x60 pixels."), !points, "{flag}");
            assert_eq!(
                rules.contains("pixels inside") || rules.contains("integer window pixels"),
                !points
            );
            assert_eq!(rules.contains("edit"), planner_editor(&spec), "{flag}");
            assert!(shown.captions.is_none(), "no captions instead of a covered window");
        }
    }
    for (pixels, _) in BACKGROUND {
        let rules = [
            visual::background_rules(false, &visual::Editor::Off),
            visual::background_rules(true, &visual::Editor::Off),
            visual::background_rules(true, &visual::Editor::Available),
        ];
        assert_eq!(
            rules
                .iter()
                .filter(|rules| rules.as_ref().unwrap().contains(pixels))
                .count(),
            1
        );
    }
}

#[test]
fn a_background_step_needs_the_window_just_shown_and_a_look_after_it() {
    use crate::native_agent::background_drive::{BAR, MULTI_EDITOR_BAR};
    let free = |_: &Value, _: Option<&Expect>| {};
    let ready = |flag: &str| {
        let mut spec = launch("--cloud-bar", "openai", "sees-all");
        spec.args.push(flag.into());
        let mut planner = Planner::new(&spec, "Type draft").unwrap();
        turn(&mut planner, None, look("Notes"), free).unwrap();
        planner
    };
    let edit = json!({"version":1,"kind":"type","app":"Notes","text":"draft"});
    for (flag, proposal, allowed) in [
        (BAR, step("click", "Notes"), true),
        (BAR, step("right_click", "Notes"), false),
        (BAR, edit.clone(), false),
        (BAR, step("click", "Mail"), false),
        (
            BAR,
            json!({"version":1,"kind":"click","app":"Notes","x":90,"y":4}),
            false,
        ),
        (MULTI_EDITOR_BAR, step("right_click", "Notes"), true),
        (MULTI_EDITOR_BAR, edit.clone(), true),
        (
            MULTI_EDITOR_BAR,
            json!({"version":1,"kind":"paste","app":"Notes","text":"draft"}),
            false,
        ),
        (
            MULTI_EDITOR_BAR,
            json!({"version":1,"kind":"activate","app":"Notes"}),
            false,
        ),
        (
            MULTI_EDITOR_BAR,
            json!({"version":1,"kind":"key","app":"Notes","text":"ctrl+s"}),
            false,
        ),
    ] {
        let mut planner = ready(flag);
        let answer = turn(&mut planner, Some("Notes"), proposal.clone(), free);
        assert_eq!(answer.is_ok(), allowed, "{flag} {proposal}");
        if !allowed {
            continue;
        }
        // Without the look that the session offers next, nothing more is sent.
        let quiet = |_: &Value, _: Option<&Expect>| panic!("sent without a new picture");
        let mut blind = ready(flag);
        turn(&mut blind, Some("Notes"), proposal, free).unwrap();
        let refused = turn(&mut blind, None, look("Notes"), quiet).err();
        assert!(matches!(refused, Some(UNSAFE_TEXT | READ_FIRST)), "{refused:?}");
        let go = AtomicBool::new(false);
        assert_eq!(
            planner.verification("Untitled", &go).ok().map(action),
            Some(look("Notes"))
        );
    }
    // The editor's model hears neither the title nor what it typed.
    let mut planner = ready(MULTI_EDITOR_BAR);
    turn(&mut planner, Some("Notes"), edit, free).unwrap();
    planner
        .verification("Sent draft to Untitled", &AtomicBool::new(false))
        .unwrap();
    turn(&mut planner, Some("Notes"), step("click", "Notes"), |body, _| {
        let data = body["messages"][1]["content"].as_str().unwrap();
        assert!(!data.contains("Untitled"), "{data}");
        let data: Value = serde_json::from_str(data).unwrap();
        let typed = &data["recent_steps"][1]["action"];
        assert_eq!(*typed, json!({"version":1,"kind":"type","app":"Notes"}));
    })
    .unwrap();
}

#[test]
fn a_model_that_refused_pictures_is_never_forgotten() {
    let mut list = Vec::new();
    for at in 0..MOST_BLIND + 2 {
        remember(&mut list, &format!("model {at}"));
        remember(&mut list, "model 0");
    }
    assert_eq!(list.len(), MOST_BLIND);
    assert_eq!(list.iter().filter(|name| *name == "model 0").count(), 1);
    assert!(!list.contains(&format!("model {MOST_BLIND}")));
}

#[test]
fn an_answer_names_the_point_as_this_model_counts_it() {
    let sight = |provider| Sight::new(&launch("--cloud-bar", provider, "sees-all"));
    let same = "(1920, 1000) in the app's latest picture (3840x2000 px)";
    assert_eq!(sight("openai").place([1920, 1000], [3840, 2000]), same);
    let small = sight("anthropic");
    let [w, h] = unscaled([3840, 2000]);
    assert!(w < 3840 && h < 2000);
    let told = small.place([1920, 1000], [3840, 2000]);
    assert!(told.ends_with(&format!("({w}x{h} px)")), "{told}");
    // The same words as a click come back to the point, give or take one pixel of the smaller picture.
    let (points, _) = small.points([3840, 2000]);
    let (x, y) = told
        .trim_start_matches('(')
        .split_once(')')
        .unwrap()
        .0
        .split_once(", ")
        .unwrap();
    let there = [(x, 0), (y, 1)].map(|(at, axis)| points.there(at.parse().unwrap(), axis).unwrap());
    assert!(
        there[0].abs_diff(1920) <= 3 && there[1].abs_diff(1000) <= 3,
        "{there:?}"
    );
    assert_eq!(small.place([-1, 4], [3840, 2000]), "a point that cannot be told");
}
