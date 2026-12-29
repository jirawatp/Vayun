//! Every worker starts with the pause on input switched off, and the marker
//! never makes one out of arguments that would not be a worker without it.
use super::super::{background_drive, locator, private_drive, HANDOFF_PLAN, KEEP_ON, PIXELS, TAKE_OVER, TEXT_HANDOFF};
use super::*;

pub(super) fn launch(model: Option<&str>, args: &[&str]) -> Invocation {
    Invocation {
        program: Default::default(),
        cwd: Default::default(),
        args: std::iter::once("--native-agent")
            .chain(args.iter().copied())
            .map(str::to_owned)
            .collect(),
        env: model.map_or_else(Vec::new, |model| {
            crate::model_ref::ModelRef::parse(model).unwrap().env().into()
        }),
    }
}

fn starts(kind: &str, launch: &Invocation) -> bool {
    let emit = |_: String| panic!("no event before a command");
    match kind {
        "bar" => Backend::start_scoped(launch, emit, || {}, None, Some(Arc::new(|_| false))),
        "dry" => Backend::start_dry_handoff(launch, emit, || {}),
        "text" => Backend::start_text_handoff(launch, emit, || {}),
        "visual" => Backend::start_visual_handoff(launch, emit, || {}),
        _ => Backend::start(launch, emit, || {}),
    }
    .is_ok()
}

#[test]
fn every_profile_starts_the_same_with_the_marker_in_its_one_place() {
    const LOCAL: Option<&str> = Some("ollama/offline-check");
    let mut started = 0;
    for (kind, model, args) in [
        ("bar", LOCAL, &["--local-visual"][..]),
        ("bar", LOCAL, &["--local-visual", "--reply-language=th"]),
        ("bar", LOCAL, &["--local-visual", "--classic-bar"]),
        ("bar", LOCAL, &["--local-visual", locator::PLANNER]),
        ("bar", LOCAL, &["--local-act"]),
        ("bar", LOCAL, &["--local-preview"]),
        ("bar", LOCAL, &["--local-dry"]),
        ("bar", LOCAL, &["--private-visual", "Notes"]),
        ("bar", LOCAL, &["--private-guide", "Notes"]),
        ("bar", LOCAL, &["--private-text", "Notes"]),
        ("bar", LOCAL, &["--private-text", "Notes", "--reply-language=th"]),
        ("bar", LOCAL, &[background_drive::BAR]),
        ("bar", LOCAL, &[background_drive::GESTURE_BAR]),
        ("bar", LOCAL, &[background_drive::EDITOR_BAR]),
        ("bar", LOCAL, &[background_drive::MULTI_EDITOR_BAR]),
        ("bar", Some("openai/offline-check"), &["--cloud-bar"]),
        ("bar", Some("openai/offline-check"), &["--cloud-bar", "--hosted-guide"]),
        (
            "bar",
            Some("openai/offline-check"),
            &["--cloud-bar", "--hosted-pictures", locator::PLANNER],
        ),
        ("dry", LOCAL, &["--local-dry"]),
        ("text", LOCAL, &[TEXT_HANDOFF]),
        ("text", LOCAL, &[TEXT_HANDOFF, "Notes"]),
        ("visual", LOCAL, &["--local-visual", HANDOFF_PLAN]),
        ("visual", LOCAL, &[background_drive::HANDOFF]),
        ("visual", LOCAL, &[background_drive::HANDOFF_EDITOR]),
        ("visual", LOCAL, &[background_drive::HANDOFF_MULTI_EDITOR]),
        ("drive", None, &["--private-drive", "Notes"]),
        ("drive", None, &["--background-read"]),
        ("drive", None, &["--background-directed"]),
        ("drive", None, &["--background-directed-editor"]),
        ("drive", None, &["--unknown", "--private-drive", "Notes"]),
        ("drive", None, &["--private-drive", ""]),
        ("bar", Some("openai/offline-check"), &["--local-visual"]),
    ] {
        let plain = launch(model, args);
        let expected = starts(kind, &plain);
        started += usize::from(expected);
        let at = |place: usize| {
            let mut other = plain.clone();
            other.args.insert(place, KEEP_ON.into());
            other
        };
        let marked = at(1);
        assert_eq!(super::super::profile(&marked).as_ref(), &plain);
        assert_eq!(starts(kind, &marked), expected, "{kind} {args:?}");
        // The same for pixels only, which takes covered windows away and
        // nothing else.
        let covered = background_drive::requested(&plain) || background_drive::planner(&plain);
        for before in [&plain, &marked] {
            let narrow = super::super::with_pixels(before.clone());
            assert_eq!(
                narrow.args.iter().position(|arg| arg == PIXELS),
                Some(before.args.len() - plain.args.len() + 1)
            );
            assert_eq!(super::super::profile(&narrow).as_ref(), &plain);
            assert_eq!(super::super::with_pixels(narrow.clone()), narrow);
            assert_eq!(starts(kind, &narrow), expected && !covered, "{kind} {args:?}");
            let mut twice = narrow;
            twice.args.push(PIXELS.into());
            assert!(!starts(kind, &twice), "{kind} {:?}", twice.args);
        }
        // Only the bar's worker for a covered window may ask to take over.
        let mut asks = marked.clone();
        asks.args.insert(2, TAKE_OVER.into());
        assert_eq!(super::super::profile(&asks).as_ref(), &plain);
        let behind = expected && background_drive::bar(&plain);
        assert_eq!(starts(kind, &asks), behind, "{kind} {args:?}");
        assert_eq!(
            super::super::with_takeover(marked.clone()) == asks,
            behind,
            "{kind} {args:?}"
        );
        assert!(!starts(kind, &super::super::with_pixels(asks.clone())));
        asks.args.push(TAKE_OVER.into());
        assert!(!starts(kind, &asks), "{kind} {:?}", asks.args);

        let mut twice = marked.clone();
        twice.args.push(KEEP_ON.into());
        for unknown in [at(plain.args.len()), twice] {
            assert_eq!(super::super::profile(&unknown).as_ref(), &unknown);
            // The worker or its first command refuses it. It has no model.
            assert!(
                !starts(kind, &unknown) || super::super::follow_up_model(&unknown).is_none(),
                "{kind} {:?}",
                unknown.args
            );
        }
    }
    assert!(started >= 25, "only {started} profiles started");
    // The marker is no permission: these need the origin that Core gives.
    for args in [&["--local-dry"][..], &[TEXT_HANDOFF], &["--local-visual", HANDOFF_PLAN]] {
        let mut marked = launch(LOCAL, args);
        marked.args.insert(1, KEEP_ON.into());
        assert!(!starts("drive", &marked));
    }
    assert!(private_drive::requested(&launch(None, &["--private-drive", "Notes"])));
}
