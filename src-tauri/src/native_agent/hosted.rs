//! The arguments of a worker whose model runs elsewhere. Only the Core writes
//! them, before the worker starts. A page, an MCP client or a model answer
//! can neither pick a mode here nor change one that was picked.
use super::background_drive;
use crate::{backend::Invocation, language::Language};

/// Guide shows steps and Dry previews them. Neither can send input, and Dry reads once at most.
pub(crate) const GUIDE: &str = "--hosted-guide";
pub(crate) const DRY: &str = "--hosted-dry";
/// Each approved read sends a picture of its window. The question about the model says so first.
pub(crate) const PICTURES: &str = "--hosted-pictures";
/// The model may propose the local search and repeated clicks of `locator`.
/// Always the last one, and only for the person's own task in front.
pub(crate) const TOOLS: &str = "--bar-locator";
/// In its place for a model that takes none: each approved read sends the names, values and places of the window's
/// controls. The same question says so.
pub(crate) const CONTROLS: &str = "--hosted-controls";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    /// The person's bar, with a chat model.
    Bar,
    /// The person's bar, with a realtime model.
    Realtime,
    /// An approved MCP task, with a chat model.
    Handoff,
    /// An approved MCP task, with a realtime model.
    RealtimeHandoff,
}

/// An approved MCP task for a realtime model. The bar's realtime worker never runs one.
pub(crate) const REALTIME_HANDOFF: &str = "--realtime-handoff";

impl Origin {
    /// Another agent asked for the task. Nothing typed or saved at the bar goes with it.
    pub(crate) fn remote(self) -> bool {
        matches!(self, Self::Handoff | Self::RealtimeHandoff)
    }

    pub(crate) fn realtime(self) -> bool {
        matches!(self, Self::Realtime | Self::RealtimeHandoff)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Act,
    Guide,
    Dry,
}

impl Mode {
    pub(crate) fn parse(mode: &str) -> Option<Self> {
        match mode {
            "act" => Some(Self::Act),
            "guide" => Some(Self::Guide),
            "dry" => Some(Self::Dry),
            _ => None,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Act => "act",
            Self::Guide => "guide",
            Self::Dry => "dry",
        }
    }

    pub(crate) fn flag(self) -> Option<&'static str> {
        match self {
            Self::Act => None,
            Self::Guide => Some(GUIDE),
            Self::Dry => Some(DRY),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Worker {
    pub(crate) origin: Origin,
    pub(crate) mode: Mode,
    pub(crate) pictures: bool,
    /// Never together with pictures.
    pub(crate) controls: bool,
    /// The planner's profile in one background window, if it works in one.
    pub(crate) background: Option<&'static str>,
    pub(crate) tools: bool,
    /// The person's saved language. An MCP task never carries it.
    pub(crate) language: Language,
}

/// The one reader of these arguments. An extra, repeated or misplaced one is no worker at all.
pub(crate) fn worker(launch: &Invocation) -> Option<Worker> {
    let (base, mut rest) = launch.args.split_first()?;
    if !launch.program.as_os_str().is_empty() || base != "--native-agent" {
        return None;
    }
    if let Some((first, tail)) = rest.split_first() {
        // Only the remote route ran without input pauses.
        if first == "--no-pause-on-input"
            && tail
                .first()
                .is_some_and(|flag| flag == "--cloud-handoff" || flag == REALTIME_HANDOFF)
        {
            rest = tail;
        }
    }
    let (marker, mut rest) = rest.split_first()?;
    let origin = match marker.as_str() {
        "--cloud-handoff" => Origin::Handoff,
        "--cloud-bar" if cfg!(all(windows, feature = "native-runtime")) => Origin::Bar,
        "--realtime-bar" if cfg!(all(windows, feature = "native-runtime")) => Origin::Realtime,
        REALTIME_HANDOFF if cfg!(all(windows, feature = "native-runtime")) => Origin::RealtimeHandoff,
        _ => return None,
    };
    let mode = match rest.split_first() {
        Some((flag, tail)) if flag == GUIDE || flag == DRY => {
            rest = tail;
            if flag == GUIDE {
                Mode::Guide
            } else {
                Mode::Dry
            }
        }
        _ => Mode::Act,
    };
    let pictures = rest.first().is_some_and(|flag| flag == PICTURES);
    let controls = rest.first().is_some_and(|flag| flag == CONTROLS);
    if pictures || controls {
        // Only the final build can make the pictures and the lists.
        if !cfg!(all(windows, feature = "native-runtime")) {
            return None;
        }
        rest = &rest[1..];
    }
    let background = rest
        .first()
        .and_then(|flag| background_drive::hosted(flag, origin.remote()));
    if background.is_some() {
        // A covered window has no caption that says enough. Without a picture or a list there is nothing to act on.
        if mode != Mode::Act || !(pictures || controls) {
            return None;
        }
        rest = &rest[1..];
    }
    let tools = rest.last().is_some_and(|flag| flag == TOOLS);
    if tools {
        if origin.remote() || mode != Mode::Act || !pictures || background.is_some() {
            return None;
        }
        rest = &rest[..rest.len() - 1];
    }
    let language = match rest {
        [] => Language::Auto,
        [tag] if !origin.remote() => super::reply::tagged(tag)?,
        _ => return None,
    };
    Some(Worker {
        origin,
        mode,
        pictures,
        controls,
        background,
        tools,
        language,
    })
}

/// Marks a worker that may use them, and leaves every other one alone.
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) fn with_tools(mut launch: Invocation) -> Invocation {
    launch.args.push(TOOLS.into());
    // In Private mode the picked app is still among the arguments, and that is no such worker.
    if worker(&super::profile(&launch)).is_none() {
        launch.args.pop();
    }
    launch
}

/// The worker that Core picked, with pictures as in the bridge, where every task model gets them. What the
/// launcher set can only turn them off. Any other kind of worker is left alone.
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) fn with_pictures(launch: Invocation, set: Option<bool>) -> Invocation {
    if set == Some(false) {
        return launch;
    }
    with(launch, PICTURES)
}

/// The same worker with the window's controls as text, for a model that gets no pictures.
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) fn with_controls(launch: Invocation) -> Invocation {
    with(launch, CONTROLS)
}

/// The first of the two counts.
#[cfg(all(windows, feature = "native-runtime"))]
fn with(mut launch: Invocation, flag: &str) -> Invocation {
    let plain = super::kind_of(&launch);
    if worker(&plain).is_none_or(|worker| worker.pictures || worker.controls) {
        return launch;
    }
    let tail = launch.args.iter().rposition(|arg| arg.starts_with("--reply-language="));
    launch.args.insert(tail.unwrap_or(launch.args.len()), flag.into());
    launch
}

const BAD_ADDRESS: &str = "--refuse=address";

/// A server of the person's own whose address cannot be used. This worker only says so and ends.
pub(crate) fn bad_address() -> Invocation {
    let mut launch = super::unavailable();
    launch.args.push(BAD_ADDRESS.into());
    launch
}

pub(crate) fn refused(launch: &Invocation) -> Option<&'static str> {
    (launch.args.len() == 3 && launch.args[1] == "--restricted" && launch.args[2] == BAD_ADDRESS)
        .then_some("Enter a working server address in Settings → Models, or set VAYUN_API_BASE. No action was sent.")
}

/// Whether the worker's own arguments, not a command, make it a Dry worker.
pub(crate) fn dry(launch: &Invocation) -> bool {
    worker(launch).is_some_and(|worker| worker.mode == Mode::Dry)
}

/// The same hosted worker in one background window, with pictures unless it already has the controls. None for a
/// worker that cannot act.
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) fn in_background(launch: Invocation, flag: &'static str) -> Option<Invocation> {
    let mut launch = with_pictures(launch, None);
    let at = launch.args.iter().position(|arg| arg == PICTURES || arg == CONTROLS)?;
    launch.args.insert(at + 1, flag.into());
    worker(&super::profile(&launch))?.background?;
    Some(launch)
}

/// The one model of each realtime brain. Any other name in a worker's arguments is refused.
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) fn brain_model(brain: crate::brain::Brain) -> &'static str {
    match brain {
        crate::brain::Brain::QwenOmni => crate::realtime::brain::QWEN_MODEL,
        crate::brain::Brain::GeminiLive => crate::realtime::voice::gemini::MODEL,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str]) -> Option<Worker> {
        worker(&Invocation {
            program: Default::default(),
            cwd: Default::default(),
            env: Vec::new(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        })
    }

    #[test]
    fn only_the_exact_order_of_core_arguments_names_a_worker() {
        let base = "--native-agent";
        let remote = |mode| {
            Some(Worker {
                origin: Origin::Handoff,
                mode,
                pictures: false,
                controls: false,
                background: None,
                tools: false,
                language: Language::Auto,
            })
        };
        assert_eq!(read(&[base, "--cloud-handoff"]), remote(Mode::Act));
        assert_eq!(read(&[base, "--cloud-handoff", GUIDE]), remote(Mode::Guide));
        assert_eq!(
            read(&[base, "--no-pause-on-input", "--cloud-handoff", DRY]),
            remote(Mode::Dry)
        );
        let bar = read(&[base, "--cloud-bar", DRY, "--reply-language=th"]);
        assert_eq!(bar.is_some(), cfg!(all(windows, feature = "native-runtime")));
        assert!(bar.is_none_or(|w| w.mode == Mode::Dry && w.language == Language::Thai));
        for bad in [
            &[][..],
            &[base],
            &["--cloud-handoff", base],
            &[base, GUIDE],
            &[base, GUIDE, "--cloud-handoff"],
            &[base, "--cloud-handoff", GUIDE, DRY],
            &[base, "--cloud-handoff", GUIDE, GUIDE],
            &[base, "--cloud-handoff", "--reply-language=th"],
            &[base, "--cloud-handoff", "--fake"],
            &[base, "--no-pause-on-input", "--cloud-bar"],
            &[base, "--cloud-bar", "--reply-language=th", GUIDE],
            &[base, "--cloud-bar", "--reply-language=auto"],
            &[base, "--cloud-bar", "--cloud-handoff"],
            &[base, "--local-dry"],
            &[base, PICTURES],
            &[base, "--cloud-handoff", PICTURES, DRY],
            &[base, "--cloud-handoff", PICTURES, GUIDE],
            &[base, "--cloud-handoff", PICTURES, PICTURES],
            &[base, "--cloud-bar", "--reply-language=th", PICTURES],
            &[base, "--cloud-bar", TOOLS],
            &[base, "--cloud-bar", TOOLS, PICTURES],
            &[base, "--cloud-bar", PICTURES, TOOLS, TOOLS],
            &[base, "--cloud-bar", PICTURES, TOOLS, "--reply-language=th"],
            &[base, "--cloud-bar", GUIDE, PICTURES, TOOLS],
            &[base, "--cloud-bar", DRY, TOOLS],
            &[base, "--cloud-bar", PICTURES, background_drive::BAR, TOOLS],
            &[base, "--cloud-handoff", PICTURES, TOOLS],
            &[base, REALTIME_HANDOFF, PICTURES, TOOLS],
            &[base, CONTROLS],
            &[base, "--cloud-handoff", CONTROLS, DRY],
            &[base, "--cloud-handoff", CONTROLS, GUIDE],
            &[base, "--cloud-handoff", CONTROLS, CONTROLS],
            &[base, "--cloud-handoff", CONTROLS, PICTURES],
            &[base, "--cloud-handoff", PICTURES, CONTROLS],
        ] {
            assert_eq!(read(bad), None, "{bad:?}");
        }
        let mut spawned = Invocation {
            program: "python".into(),
            cwd: Default::default(),
            env: Vec::new(),
            args: vec![base.into(), "--cloud-handoff".into()],
        };
        assert!(worker(&spawned).is_none());
        spawned.program = Default::default();
        assert!(worker(&spawned).is_some() && !dry(&spawned));
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn a_window_profile_comes_with_act_pictures_and_the_origin_it_is_for() {
        use background_drive::{BAR, EDITOR_BAR, GESTURE_BAR, HANDOFF, HANDOFF_EDITOR, HANDOFF_MULTI_EDITOR};
        let base = "--native-agent";
        for (marker, origin, own, other) in [
            ("--cloud-bar", Origin::Bar, [BAR, GESTURE_BAR, EDITOR_BAR], HANDOFF),
            (
                "--realtime-bar",
                Origin::Realtime,
                [BAR, GESTURE_BAR, EDITOR_BAR],
                HANDOFF,
            ),
            (
                "--cloud-handoff",
                Origin::Handoff,
                [HANDOFF, HANDOFF_EDITOR, HANDOFF_MULTI_EDITOR],
                BAR,
            ),
            (
                REALTIME_HANDOFF,
                Origin::RealtimeHandoff,
                [HANDOFF, HANDOFF_EDITOR, HANDOFF_MULTI_EDITOR],
                BAR,
            ),
        ] {
            let kept = [base, "--no-pause-on-input", marker, PICTURES];
            assert_eq!(read(&kept).is_some(), origin.remote());
            for flag in own {
                let found = read(&[base, marker, PICTURES, flag]).unwrap();
                assert_eq!(
                    (found.origin, found.mode, found.background),
                    (origin, Mode::Act, Some(flag))
                );
                let worded = read(&[base, marker, PICTURES, flag, "--reply-language=th"]);
                assert_eq!(worded.is_some(), !origin.remote());
                for bad in [
                    &[base, marker, flag][..],
                    &[base, marker, flag, PICTURES],
                    &[base, marker, GUIDE, PICTURES, flag],
                    &[base, marker, DRY, flag],
                    &[base, marker, PICTURES, flag, flag],
                    &[base, marker, PICTURES, other],
                    &[base, marker, PICTURES, "--background-read"],
                    &[base, flag, marker, PICTURES],
                    &[base, marker, "--cloud-handoff", PICTURES, flag],
                ] {
                    assert_eq!(read(bad), None, "{bad:?}");
                }
                let launch = |args: &[&str]| Invocation {
                    program: Default::default(),
                    cwd: Default::default(),
                    env: Vec::new(),
                    args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                };
                // Put there once, behind the pictures, and only for a worker that can act.
                let picked = in_background(launch(&[base, marker]), flag).unwrap();
                assert_eq!(picked.args, [base, marker, PICTURES, flag]);
                assert_eq!(in_background(launch(&[base, marker]), other), None);
                assert_eq!(in_background(picked, flag), None);
                // A model that takes no pictures works from the controls, and never gets both.
                let picked = in_background(with_controls(launch(&[base, marker])), flag).unwrap();
                assert_eq!(picked.args, [base, marker, CONTROLS, flag]);
                let found = worker(&picked).unwrap();
                assert!(found.controls && !found.pictures && found.background == Some(flag));
                for mode in [GUIDE, DRY] {
                    assert_eq!(in_background(launch(&[base, marker, mode]), flag), None);
                }
            }
        }
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn only_the_persons_own_task_in_front_gets_the_local_tools() {
        let base = "--native-agent";
        let launch = |args: &[&str]| Invocation {
            program: Default::default(),
            cwd: Default::default(),
            env: Vec::new(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        };
        for marker in ["--cloud-bar", "--realtime-bar"] {
            for args in [
                &[base, marker, PICTURES][..],
                &[base, marker, PICTURES, "--reply-language=th"],
                &[base, super::super::KEEP_ON, marker, PICTURES],
            ] {
                let marked = with_tools(launch(args));
                assert_eq!(
                    marked.args.split_last(),
                    Some((&TOOLS.to_owned(), launch(args).args.as_slice()))
                );
                let found = worker(&super::super::profile(&marked)).unwrap();
                assert!(found.tools && found.pictures && found.mode == Mode::Act);
                assert_eq!(with_tools(marked.clone()).args, marked.args, "once is enough");
            }
        }
        for args in [
            &[base, "--cloud-bar"][..],
            &[base, "--cloud-bar", GUIDE, PICTURES],
            &[base, "--cloud-bar", DRY],
            &[base, "--cloud-bar", PICTURES, background_drive::GESTURE_BAR],
            &[base, "--cloud-bar", super::super::private_bar::APP, "Notes", PICTURES],
            &[base, "--cloud-handoff", PICTURES],
            &[base, REALTIME_HANDOFF, PICTURES],
            &[base, "--local-act"],
            &[base, "--fake"],
        ] {
            assert_eq!(with_tools(launch(args)).args, args);
        }
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn pictures_are_on_for_a_worker_that_reads_and_the_launcher_can_only_turn_them_off() {
        let launch = |args: &[&str]| Invocation {
            program: Default::default(),
            cwd: Default::default(),
            env: Vec::new(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        };
        let base = "--native-agent";
        for (args, shown) in [
            (&[base, "--cloud-bar"][..], &[base, "--cloud-bar", PICTURES][..]),
            (
                &[base, "--realtime-bar", GUIDE, "--reply-language=th"],
                &[base, "--realtime-bar", GUIDE, PICTURES, "--reply-language=th"],
            ),
            (
                &[base, "--cloud-handoff", GUIDE],
                &[base, "--cloud-handoff", GUIDE, PICTURES],
            ),
            (&[base, "--cloud-bar", DRY], &[base, "--cloud-bar", DRY, PICTURES]),
            (
                &[base, "--cloud-handoff", DRY],
                &[base, "--cloud-handoff", DRY, PICTURES],
            ),
        ] {
            assert!(!read(args).unwrap().pictures);
            for set in [None, Some(true)] {
                let picked = with_pictures(launch(args), set);
                assert_eq!(picked.args, shown);
                assert_eq!(
                    read(shown),
                    Some(Worker {
                        pictures: true,
                        ..read(args).unwrap()
                    })
                );
                assert_eq!(with_pictures(picked, set).args, shown, "once is enough");
            }
            assert_eq!(with_pictures(launch(args), Some(false)).args, args);
            let listed = with_controls(launch(args));
            assert_eq!(
                worker(&listed),
                Some(Worker {
                    controls: true,
                    ..read(args).unwrap()
                })
            );
            for set in [None, Some(true)] {
                assert_eq!(with_pictures(listed.clone(), set), listed);
            }
            assert_eq!(with_controls(launch(shown)).args, shown);
        }
        for other in [
            &[base, "--local-visual"][..],
            &[base, "--local-dry"],
            &[base, "--private-visual", "Notes"],
            &[base, "--restricted", BAD_ADDRESS],
            &[base, "--fake"],
        ] {
            assert_eq!(with_pictures(launch(other), None).args, other);
            assert_eq!(with_controls(launch(other)).args, other);
        }
    }
}
