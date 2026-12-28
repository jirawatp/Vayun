//! The command line of the stream mode, both ways.
use super::{writer, Rect, MODE};
use crate::native_agent::region::Target;
use std::ffi::OsString;

pub(super) struct Options {
    /// The name of the shared memory, chosen by the app.
    pub(super) name: String,
    /// `helper_pid` is this process.
    pub(super) target: Target,
    pub(super) fps: u32,
}

/// Everything the app puts behind the program's own name. `name` is a
/// `LocalName`. `region` is the whole window as the compositor draws it. Its
/// `helper_pid` is not known before the start and is not used here.
#[allow(dead_code, reason = "for the area mode of watch_and_click")]
pub(crate) fn arguments(name: &str, region: &Target, fps: u32) -> [String; 11] {
    let Target {
        x, y, width, height, ..
    } = region;
    [
        MODE.into(),
        "--shm".into(),
        name.into(),
        "--rect".into(),
        format!("{x},{y},{width},{height}"),
        "--track-window".into(),
        region.hwnd.to_string(),
        "--fps".into(),
        fps.to_string(),
        "--slots".into(),
        region.slots.to_string(),
    ]
}

/// A decimal number exactly as we would write it: no plus sign, no space and
/// no leading zero.
fn number<T: std::str::FromStr + ToString>(text: &str) -> Option<T> {
    text.parse().ok().filter(|value: &T| value.to_string() == text)
}

/// Exactly the names the app makes, see `LocalName`. A name without `Local\`
/// would be visible to other sessions, and any other could be a file mapping
/// that has nothing to do with us.
fn ours(name: &str) -> bool {
    let parts = name.strip_prefix(r"Local\osss").and_then(|rest| rest.split_once('_'));
    parts.is_some_and(|(pid, nonce)| {
        number::<u32>(pid).is_some()
            && nonce.len() == 32
            && nonce.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

impl Options {
    /// Every option at most once, and nothing that is not known. `None` is a
    /// wrong command line.
    pub(super) fn parse(arguments: &[OsString], own_pid: u32) -> Option<Self> {
        let (pairs, []) = arguments.as_chunks::<2>() else {
            return None;
        };
        let (mut name, mut rect, mut window, mut fps, mut slots) = (None, None, None, None, None);
        for [option, value] in pairs {
            let place = match option.to_str()? {
                "--shm" => &mut name,
                "--rect" => &mut rect,
                "--track-window" => &mut window,
                "--fps" => &mut fps,
                "--slots" => &mut slots,
                _ => return None,
            };
            if place.replace(value.to_str()?).is_some() {
                return None;
            }
        }
        let mut sides = rect?.split(',');
        let target = Target {
            helper_pid: own_pid,
            hwnd: number(window?)?,
            x: number(sides.next()?)?,
            y: number(sides.next()?)?,
            width: number(sides.next()?)?,
            height: number(sides.next()?)?,
            slots: slots.map_or(Some(3), number)?,
        };
        let fps = fps.map_or(Some(60), number)?;
        // The reader's own limits: more than that it would refuse later.
        let fits = target.bounds().is_ok() && (1..=240).contains(&fps);
        let name = name.filter(|name| ours(name))?.to_owned();
        (fits && sides.next().is_none()).then_some(Self { name, target, fps })
    }

    pub(super) fn area(&self) -> Rect {
        writer::area(&self.target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAME: &str = r"Local\osss4711_0123456789abcdef0123456789abcdef";
    const TARGET: Target = Target {
        helper_pid: 9,
        hwnd: 41,
        x: -1024,
        y: 32,
        width: 91,
        height: 51,
        slots: 4,
    };

    /// As the program sees it: without the mode.
    fn line() -> [String; 10] {
        let [mode, rest @ ..] = arguments(NAME, &TARGET, 30);
        assert_eq!(mode, MODE);
        rest
    }

    fn parse(arguments: &[&str]) -> Option<Options> {
        let arguments: Vec<OsString> = arguments.iter().map(OsString::from).collect();
        Options::parse(&arguments, 9)
    }

    /// The complete command line with one value replaced.
    fn with(option: &str, value: &str) -> Option<Options> {
        let mut line = line();
        let at = line.iter().position(|word| word == option).unwrap();
        line[at + 1] = value.into();
        parse(&line.each_ref().map(String::as_str))
    }

    #[test]
    fn what_the_app_writes_is_what_the_stream_reads() {
        let line = line();
        let options = parse(&line.each_ref().map(String::as_str)).unwrap();
        assert_eq!((options.name.as_str(), options.fps), (NAME, 30));
        assert_eq!(options.target, TARGET);
        assert_eq!(options.area().size(), Some([91, 51]));

        let short = parse(&line[..6].iter().map(String::as_str).collect::<Vec<_>>()).unwrap();
        assert_eq!(
            (short.fps, short.target.slots),
            (60, 3),
            "the defaults of the C# program"
        );
    }

    #[test]
    fn a_missing_doubled_or_unknown_option_is_refused() {
        let line = line();
        let line = line.each_ref().map(String::as_str);
        assert!(parse(&[]).is_none());
        for needed in 0..3 {
            let mut part = line.to_vec();
            part.drain(needed * 2..needed * 2 + 2);
            assert!(parse(&part).is_none(), "{part:?}");
        }
        for extra in [
            &["--fps", "30"][..],
            &["--fps"],
            &["--cursor"],
            // Options of the C# program this one does not have.
            &["--scale", "1"],
            &["--window", "41"],
            &["--synthetic", "9x9"],
            &["--front-own", "1"],
            &["--list-windows"],
            &["extra", "1"],
            &["--SHM", NAME],
        ] {
            assert!(parse(&[&line[..], extra].concat()).is_none(), "{extra:?}");
        }
    }

    #[test]
    fn every_value_has_one_spelling_and_a_limit() {
        for rect in [
            "",
            "1,2,3",
            "1,2,3,4,5",
            "1,2,3,4,",
            " 1,2,3,4",
            "1.0,2,3,4",
            "+1,2,3,4",
            "01,2,3,4",
            "-0,2,3,4",
            "1,2,0,4",
            "1,2,3,-4",
            "1,2,8193,4",
            "1,2,8192,8192",
            "2147483647,2,3,4",
            "2147483648,2,3,4",
            "a,2,3,4",
        ] {
            assert!(with("--rect", rect).is_none(), "{rect}");
        }
        assert!(with("--rect", "-2147483648,0,8192,1023").is_some_and(|options| options.target.x == i32::MIN));
        for (option, bad) in [
            ("--track-window", &["0", "-1", "4294967296", "0x29", "041", ""][..]),
            ("--fps", &["0", "241", "-1", "30.0", ""]),
            ("--slots", &["1", "9", "0", ""]),
        ] {
            for value in bad {
                assert!(with(option, value).is_none(), "{option} {value}");
            }
        }
        for (option, good) in [("--fps", ["1", "240"]), ("--slots", ["2", "8"])] {
            assert!(good.iter().all(|value| with(option, value).is_some()), "{option}");
        }
    }

    #[test]
    fn only_the_names_the_app_makes_are_used() {
        let nonce = "0123456789abcdef0123456789abcdef";
        for name in [
            String::new(),
            format!("Global\\osss1_{nonce}"),
            format!("osss1_{nonce}"),
            format!("local\\osss1_{nonce}"),
            format!("Local\\osss_{nonce}"),
            format!("Local\\osss01_{nonce}"),
            format!("Local\\osss4294967296_{nonce}"),
            format!("Local\\osss1_{}", &nonce[1..]),
            format!("Local\\osss1_{nonce}0"),
            format!("Local\\osss1_{}", nonce.to_uppercase()),
            format!("Local\\osss1_{}\\", &nonce[1..]),
            format!("Local\\osss1_1_{}", &nonce[2..]),
        ] {
            assert!(with("--shm", &name).is_none(), "{name}");
        }
        assert!(with("--shm", &format!("Local\\osss1_{nonce}")).is_some());
    }
}
