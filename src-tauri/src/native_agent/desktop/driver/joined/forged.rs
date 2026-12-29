//! The same with a driver that answers a `capture` wrongly, as if it had a mistake: the real answers, changed on their
//! way to the app. The window, the input and every check around the picture stay real.
use super::*;
use std::{cell::RefCell, sync::Mutex};

/// Gets the real answers so far, the last of them for the present question, and the line that the app will read.
type Change = Arc<dyn Fn(&[Value], &mut Value) + Send + Sync>;

thread_local! {
    static HERE: RefCell<Option<Change>> = const { RefCell::new(None) };
}

/// The answers of one driver. They pass as they are unless a test on this thread changes them.
pub(in super::super) struct Forged<R> {
    from: BufReader<R>,
    change: Option<Change>,
    answers: Vec<Value>,
    line: Vec<u8>,
    at: usize,
}

impl<R: Read> Forged<R> {
    pub(in super::super) fn new(from: R) -> Self {
        Self {
            from: BufReader::new(from),
            change: HERE.with_borrow(Clone::clone),
            answers: Vec::new(),
            line: Vec::new(),
            at: 0,
        }
    }
}

impl<R: Read> Read for Forged<R> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        let Some(change) = &self.change else {
            return self.from.read(into);
        };
        if self.at == self.line.len() {
            self.at = 0;
            self.line.clear();
            self.from.read_until(b'\n', &mut self.line)?;
            if let Ok(mut line) = serde_json::from_slice::<Value>(&self.line) {
                if ["capture", "displayCapture"]
                    .iter()
                    .any(|kind| line["result"]["kind"] == *kind)
                {
                    self.answers.push(line["result"].clone());
                    change(&self.answers, &mut line);
                    self.line = line.to_string().into_bytes();
                    self.line.push(b'\n');
                }
            }
        }
        let count = into.len().min(self.line.len() - self.at);
        into[..count].copy_from_slice(&self.line[self.at..][..count]);
        self.at += count;
        Ok(count)
    }
}

/// Changes the answers of the next driver of this thread, and says how many there were.
fn forge(change: impl Fn(&[Value], &mut Value) + Send + Sync + 'static) -> Arc<Mutex<usize>> {
    let seen = Arc::new(Mutex::new(0));
    let count = seen.clone();
    HERE.set(Some(Arc::new(move |answers: &[Value], line: &mut Value| {
        *count.lock().unwrap() = answers.len();
        change(answers, line);
    })));
    seen
}

fn drop_from(line: &mut Value, key: &str) {
    line["result"]["image"].as_object_mut().unwrap().remove(key);
}

/// An answer of before once more, in the form that was asked for.
fn again(line: &mut Value, old: &Value) {
    line["result"] = old.clone();
    drop_from(line, "png");
}

struct Case {
    what: &'static str,
    /// The window shows something else than in the approved picture.
    changed: bool,
    /// The answer with the approved picture, and the one right before the input.
    read: fn(&mut Value),
    check: fn(&[Value], &mut Value),
    sent: bool,
}

const fn wrong(what: &'static str, changed: bool, check: fn(&[Value], &mut Value)) -> Case {
    Case {
        what,
        changed,
        read: |_| {},
        check,
        sent: false,
    }
}

const fn without(what: &'static str, changed: bool, read: fn(&mut Value)) -> Case {
    Case {
        what,
        changed,
        read,
        check: |_, _| {},
        sent: !changed,
    }
}

const CASES: [Case; 18] = [
    Case {
        sent: true,
        ..wrong("nothing is wrong", false, |_, _| {})
    },
    wrong("the approved picture again", true, |all, line| {
        line["result"] = all[0].clone();
    }),
    wrong("the approved digest again", true, |all, line| again(line, &all[0])),
    wrong("no digest", false, |_, line| drop_from(line, "digest")),
    wrong("half a digest", false, |_, line| {
        let digest = line["result"]["image"]["digest"].as_str().unwrap();
        line["result"]["image"]["digest"] = digest[..digest.len() / 2].into();
    }),
    wrong("the approved picture in place of a digest", true, |all, line| {
        drop_from(line, "digest");
        line["result"]["image"]["png"] = all[0]["image"]["png"].clone();
    }),
    wrong("the approved picture beside another digest", true, |all, line| {
        line["result"]["image"]["png"] = all[0]["image"]["png"].clone();
    }),
    wrong("a picture nobody asked for", false, |all, line| {
        line["result"]["image"]["png"] = all[0]["image"]["png"].clone();
    }),
    wrong("another window", false, |_, line| {
        line["result"]["binding"]["surface"] = "other".into();
        line["result"]["image"]["scope"] = "other".into();
    }),
    wrong("another size", false, |_, line| {
        line["result"]["image"]["width"] = 399.into();
    }),
    wrong("another place", false, |_, line| {
        line["result"]["coordinates"]["toNative"][4] = 199.into();
    }),
    wrong("not complete", false, |_, line| {
        line["result"]["image"]["stopReasons"] = json!([]);
    }),
    wrong("for the request before it", false, |_, line| {
        line["id"] = (line["id"].as_u64().unwrap() - 1).into();
    }),
    // Without a digest of the approved picture its PNG is compared, and as strictly.
    without("approved without a digest", false, |line| drop_from(line, "digest")),
    without("approved without a digest, then changed", true, |line| {
        drop_from(line, "digest")
    }),
    without("approved with a broken digest, then changed", true, |line| {
        line["result"]["image"]["digest"] = "vayun-pixels-1:00".into();
    }),
    Case {
        read: |line| drop_from(line, "digest"),
        ..wrong(
            "approved without a digest, and that picture again",
            true,
            |all, line| {
                line["result"] = all[0].clone();
            },
        )
    },
    wrong("the digest of something else", false, |_, line| {
        let digest = line["result"]["image"]["digest"].as_str().unwrap();
        let other = if digest.ends_with('0') { "1" } else { "0" };
        line["result"]["image"]["digest"] = format!("{}{other}", &digest[..digest.len() - 1]).into();
    }),
];

#[test]
fn a_wrong_answer_about_the_window_lets_no_input_out() {
    let mut leaks = Vec::new();
    for covered in [false, true] {
        let Some(mut scene) = Scene::open(covered) else { return };
        let picture = scene.picture();
        let click = scene.action("click", json!({"x": 50, "y": 60}));
        // A key names no picture. In front it goes the same way as a click.
        let key = scene.action("key", json!({"text": "f24"}));
        let keys = CASES.iter().filter(|case| case.changed && !covered);
        let clicks = CASES.iter().map(|case| (&click, case));
        for (input, case) in clicks.chain(keys.map(|case| (&key, case))) {
            let what = format!("{}, {covered}, {}", input["kind"], case.what);
            scene.reset();
            scene.again(|scene| {
                let count = forge(|answers, line| match answers.len() {
                    1 => (case.read)(line),
                    2 => (case.check)(answers, line),
                    _ => {}
                });
                let result = scene.perform(&picture).and_then(|_| {
                    scene.settled();
                    if case.changed {
                        scene.app.ask("picture 8");
                    }
                    scene.perform(input)
                });
                HERE.set(None);
                let got = scene.settled();
                scene.app.ask("picture 7");
                if *count.lock().unwrap() < 2 {
                    return Err(result.err().unwrap_or("the window was not looked at again"));
                }
                if case.sent {
                    return result.map(|_| assert!(!got.is_empty(), "{what}"));
                }
                if result.is_ok() || !got.is_empty() {
                    leaks.push(what.clone());
                }
                Ok(())
            });
        }
    }
    assert!(leaks.is_empty(), "{leaks:#?}");
}

/// The locator looks once for the question and once more after the yes. None of these may be an earlier look.
#[test]
fn a_locator_takes_no_look_twice() {
    let Some(mut scene) = Scene::open(false) else { return };
    let app = scene.app.app.clone();
    let soon = || Instant::now() + Duration::from_secs(20);
    for (now, old) in [(2, 0), (3, 0), (3, 1)] {
        scene.reset();
        scene.again(|scene| {
            let count = forge(move |answers, line| {
                if answers.len() == now {
                    again(line, &answers[old]);
                }
            });
            let desktop = std::mem::replace(&mut scene.desktop, Desktop::new());
            let found = desktop.locator_candidate(&app, &scene.cancel, soon(), |_| Ok([50, 60]));
            HERE.set(None);
            let result = found.and_then(|found| {
                if now == 2 {
                    scene.app.ask("picture 8");
                }
                let verified = found.verify(&scene.cancel, soon())?;
                scene.app.ask("picture 8");
                verified.send(&scene.cancel, soon())
            });
            let got = scene.settled();
            scene.app.ask("picture 7");
            if *count.lock().unwrap() < now {
                return Err(result.err().unwrap_or("the window was not looked at again"));
            }
            assert!(result.is_err() && got.is_empty(), "{old} as {now}: {got:?}");
            Ok(())
        });
    }
}

/// The click on a picture of a whole display has a comparison of its own.
#[test]
fn a_click_on_the_whole_screen_needs_a_new_look() {
    let Some(mut scene) = Scene::open(false) else { return };
    for repeated in [false, true] {
        scene.reset();
        scene.again(|scene| {
            let count = forge(move |answers, line| {
                if repeated && answers.len() == 2 {
                    line["result"] = answers[0].clone();
                }
            });
            let click = screen::click(scene, [60, 50]);
            HERE.set(None);
            let result = click.and_then(|click| {
                scene.desktop.under(&click)?;
                scene.settled();
                if repeated {
                    scene.app.ask("picture 8");
                }
                scene.desktop.perform(&click, None, &scene.cancel)
            });
            let got = scene.settled();
            scene.app.ask("picture 7");
            if *count.lock().unwrap() < 2 {
                return Err(result.err().unwrap_or("the screen was not looked at again"));
            }
            if repeated {
                assert!(result.is_err() && got.is_empty(), "{got:?}");
                return Ok(());
            }
            result.map(|_| assert!(!got.is_empty()))
        });
    }
}
