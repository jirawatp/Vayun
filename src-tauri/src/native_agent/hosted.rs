//! The arguments of a worker whose model runs elsewhere. Only the Core writes
//! them, before the worker starts. A page, an MCP client or a model answer
//! can neither pick a mode here nor change one that was picked.
use crate::{backend::Invocation, language::Language};

/// Guide shows steps and Dry previews them. Neither can send input, and Dry cannot read.
pub(crate) const GUIDE: &str = "--hosted-guide";
pub(crate) const DRY: &str = "--hosted-dry";
/// Each approved read sends a picture of its window. The question about the model says so first.
pub(crate) const PICTURES: &str = "--hosted-pictures";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    /// The person's bar, with a chat model.
    Bar,
    /// The person's bar, with a realtime model.
    Realtime,
    /// An approved MCP task.
    Handoff,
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
        if first == "--no-pause-on-input" && tail.first().is_some_and(|flag| flag == "--cloud-handoff") {
            rest = tail;
        }
    }
    let (marker, mut rest) = rest.split_first()?;
    let origin = match marker.as_str() {
        "--cloud-handoff" => Origin::Handoff,
        "--cloud-bar" if cfg!(all(windows, feature = "native-runtime")) => Origin::Bar,
        "--realtime-bar" if cfg!(all(windows, feature = "native-runtime")) => Origin::Realtime,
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
    if pictures {
        // Dry reads nothing. Only the final build can make the pictures.
        if mode == Mode::Dry || !cfg!(all(windows, feature = "native-runtime")) {
            return None;
        }
        rest = &rest[1..];
    }
    let language = match rest {
        [] => Language::Auto,
        [tag] if origin != Origin::Handoff => super::reply::tagged(tag)?,
        _ => return None,
    };
    Some(Worker {
        origin,
        mode,
        pictures,
        language,
    })
}

/// The worker that Core picked, with pictures as in the bridge, where every task model gets them. What the
/// launcher set can only turn them off. Any other kind of worker is left alone.
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) fn with_pictures(mut launch: Invocation, set: Option<bool>) -> Invocation {
    let plain = super::profile(&launch);
    if set == Some(false) || worker(&plain).is_none_or(|worker| worker.pictures || worker.mode == Mode::Dry) {
        return launch;
    }
    let tail = launch.args.iter().rposition(|arg| arg.starts_with("--reply-language="));
    launch.args.insert(tail.unwrap_or(launch.args.len()), PICTURES.into());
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
            &[base, "--cloud-handoff", DRY, PICTURES],
            &[base, "--cloud-handoff", PICTURES, GUIDE],
            &[base, "--cloud-handoff", PICTURES, PICTURES],
            &[base, "--cloud-bar", "--reply-language=th", PICTURES],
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
        }
        for other in [
            &[base, "--cloud-bar", DRY][..],
            &[base, "--local-visual"],
            &[base, "--private-visual", "Notes"],
            &[base, "--restricted", BAD_ADDRESS],
            &[base, "--fake"],
        ] {
            assert_eq!(with_pictures(launch(other), None).args, other);
        }
    }
}
