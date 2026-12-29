//! Pictures of a window that exists only in values. What a real compositor
//! does is not tested here: that needs Windows.
use super::{
    fake::Glass,
    worker::{Make, Pixels, Source},
    *,
};
use crate::desktop_driver::{
    directory::{self, identity::Window, system::fake::Fake},
    request::{fake::Manual, Cancel, System as RealTime},
    screen::fake::Fake as Screen,
    wire::Effect,
};
use base64::Engine as _;
use std::{
    collections::HashSet,
    rc::Rc,
    sync::{mpsc, Mutex, PoisonError},
    time::{Duration, Instant},
};

pub(super) const AREA: Rect = Rect {
    left: 100,
    top: 50,
    right: 400,
    bottom: 250,
};

type Step = Box<dyn FnMut(&Glass, &Request) -> Result<Pixels> + Send>;

/// Where the pixels of these tests come from.
#[derive(Clone)]
struct Lens {
    glass: Glass,
    /// What happens when pixels are asked for.
    step: Arc<Mutex<Step>>,
}

impl Source for Lens {
    fn grab(&mut self, _: &Window, request: &Request) -> Result<Pixels> {
        self.glass.note("grab");
        self.step.lock().unwrap_or_else(PoisonError::into_inner)(&self.glass, request)
    }

    fn grab_display(&mut self, _: Rect, request: &Request) -> Result<Pixels> {
        self.glass.note("grab display");
        self.step.lock().unwrap_or_else(PoisonError::into_inner)(&self.glass, request)
    }
}

impl Drop for Lens {
    fn drop(&mut self) {
        self.glass.note("drop");
    }
}

fn pixels(area: Rect) -> Pixels {
    let [width, height] = area.size().unwrap();
    let rgb = (0..width * height).map(|n| [n as u8, (n >> 8) as u8, 9]).collect();
    Pixels { area, rgb }
}

pub(super) struct Scene {
    pub(super) cx: Context,
    pub(super) fake: Fake,
    screen: Screen,
    pub(super) glass: Glass,
    step: Arc<Mutex<Step>>,
    pub(super) clock: Manual,
    binding: Binding,
}

pub(super) const WINDOW: Hwnd = Hwnd(40);

impl Scene {
    fn new() -> Self {
        let mut scene = Self::blind();
        let (seen, next) = (scene.glass.clone(), scene.step.clone());
        scene.see(Box::new(move || {
            seen.note("make");
            let (glass, step) = (seen.clone(), next.clone());
            Ok(Box::new(Lens { glass, step }))
        }));
        scene
    }

    /// Where the pixels come from.
    pub(super) fn see(&mut self, make: Make) {
        let surface: Arc<dyn Surface> = Arc::new(self.glass.clone());
        self.cx.capture = State(Some(Eyes {
            worker: Worker::new(surface.clone(), make),
            surface,
        }));
    }

    pub(super) fn blind() -> Self {
        let fake = Fake::new();
        fake.process(4, "notes");
        fake.window(WINDOW.0, 4, "Draft");
        let mut windows = directory::Windows::new("s".into(), Arc::new(fake.clone()), fake.registry.clone());
        let clock = Manual::new();
        let rows = windows.catalogue("notes", &clock.request(Duration::from_secs(5)).0);
        let row = rows.unwrap()["windows"][0]["window"].clone();
        let token = |name: &str| row[name].as_str().unwrap().to_owned();
        let binding = Binding {
            session: "s".into(),
            instance: token("instance"),
            root: token("window"),
            surface: token("surface"),
            capture: None,
        };
        let screen = Screen::new();
        Self {
            cx: Context::new(windows, Rc::new(screen.clone())),
            fake,
            screen,
            glass: Glass::new(AREA),
            step: Arc::new(Mutex::new(Box::new(|_, _| Ok(pixels(AREA))))),
            clock,
            binding,
        }
    }

    fn on_grab(&self, step: impl FnMut(&Glass, &Request) -> Result<Pixels> + Send + 'static) {
        // One test panics inside a step on purpose.
        *self.step.lock().unwrap_or_else(PoisonError::into_inner) = Box::new(step);
    }

    pub(super) fn take(&mut self, max: u32) -> Result<Value> {
        let request = self.clock.request(Duration::from_secs(6)).0;
        self.take_with(max, &request)
    }

    pub(super) fn take_with(&mut self, max: u32, request: &Request) -> Result<Value> {
        self.take_as(max, Want::Picture, request)
    }

    fn take_as(&mut self, max: u32, want: Want, request: &Request) -> Result<Value> {
        let before = request.effect();
        let reply = window(&mut self.cx, &self.binding.clone(), max, want, request);
        assert_eq!((before, request.effect()), (Effect::None, Effect::None));
        reply
    }

    /// The reason of a reply without a picture.
    pub(super) fn miss(&mut self) -> String {
        let reply = self.take(1280).expect("a reply without a picture");
        missed(&reply, &self.binding)
    }

    pub(super) fn log(&self) -> Vec<&'static str> {
        self.glass.facts().log.clone()
    }
}

fn missed(reply: &Value, binding: &Binding) -> String {
    let reasons = reply["image"]["stopReasons"].as_array().unwrap();
    assert_eq!(reasons.len(), 1);
    assert_eq!(
        *reply,
        json!({"kind": "capture", "binding": binding.value(), "image":
            {"kind": "window", "scope": binding.surface, "stopReasons": reasons}}),
        "no id, no size and no pixels"
    );
    reasons[0].as_str().unwrap().to_owned()
}

pub(super) fn unpacked(reply: &Value) -> (png::Info<'static>, Vec<u8>) {
    let text = reply["image"]["png"].as_str().unwrap();
    let bytes = base64::engine::general_purpose::STANDARD.decode(text).unwrap();
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut pixels).unwrap();
    (reader.info().clone(), pixels)
}

pub(super) fn soon(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_picture_of_a_store_app_remembers_which_app_it_shows() {
    let mut scene = Scene::new();
    scene.fake.process(6, "CalculatorApp");
    scene.fake.inside(41, WINDOW.0, 6);
    scene.fake.desk().apps.insert(WINDOW, Hwnd(41));
    let id = scene.take(1280).unwrap()["image"]["id"].as_str().unwrap().to_owned();
    let known = scene.cx.captures.find(&scene.binding.with_capture(&id)).unwrap();
    let whole = scene.cx.windows.resolve(&scene.binding).unwrap();
    let whole = scene.cx.windows.whole(whole).unwrap();
    assert!(known.inner.is_some() && known.inner == whole.inner());
    // Another app came into the frame while the picture was taken.
    let fake = scene.fake.clone();
    scene.on_grab(move |_, _| {
        fake.desk().apps.clear();
        Ok(pixels(AREA))
    });
    assert_eq!(scene.take(1280).unwrap_err().code, Code::StaleTarget);
}

#[test]
fn a_picture_names_its_window_its_size_and_its_place() {
    let mut scene = Scene::new();
    let mut reply = scene.take(1280).unwrap();
    let (info, bytes) = unpacked(&reply);
    assert_eq!((info.width, info.height), (300, 200));
    assert_eq!(bytes, pixels(AREA).rgb.as_flattened());

    let id = reply["image"]["id"].as_str().unwrap().to_owned();
    let digits = id.strip_prefix("capture:").unwrap();
    assert!(digits.len() == 32 && digits.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    reply["image"]["png"] = Value::Null;
    assert_eq!(
        reply,
        json!({"kind": "capture", "binding": scene.binding.value(),
            "image": {"id": id, "kind": "window", "scope": scene.binding.surface,
                "width": 300, "height": 200, "png": null},
            "coordinates": {"space": "window-pixels", "origin": "top-left", "nativeSpace": "screen-pixels",
                "toNative": [1.0, 0, 0, 1.0, 100, 50]}})
    );
    let known = scene.cx.captures.find(&scene.binding.with_capture(&id)).unwrap();
    assert_eq!((known.window, known.dpi), (AREA, 96));
    assert_eq!(known.geometry.point([299, 199]), Some([399, 249]));
    assert_eq!(
        scene.log(),
        ["make", "grab"],
        "no wait for the compositor without input"
    );
}

#[test]
fn a_smaller_picture_keeps_the_place_of_the_visible_part() {
    // Windows 10 and later: the compositor leaves out the invisible borders.
    let mut scene = Scene::new();
    let visible = Rect {
        left: 107,
        top: 50,
        right: 393,
        bottom: 243,
    };
    scene.on_grab(move |_, _| Ok(pixels(visible)));
    let reply = scene.take(100).unwrap();
    let (info, _) = unpacked(&reply);
    assert_eq!((info.width, info.height), (100, 67));
    assert_eq!(
        reply["coordinates"]["toNative"],
        json!([2.86, 0, 0, 193.0 / 67.0, 107, 50])
    );
    let id = reply["image"]["id"].as_str().unwrap();
    let known = scene.cx.captures.find(&scene.binding.with_capture(id)).unwrap();
    assert_eq!(known.window, AREA, "input compares the window's own rectangle");
}

#[test]
fn the_compositor_size_decides_between_the_two_rectangles() {
    let visible = Rect { left: 107, ..AREA };
    let at = |size, frame, bounds| place(size, frame, bounds).map_err(|failure| failure.code);
    assert_eq!(at([293, 200], Some(visible), Some(AREA)), Ok(visible));
    assert_eq!(at([300, 200], Some(visible), Some(AREA)), Ok(AREA));
    assert_eq!(at([300, 200], None, Some(AREA)), Ok(AREA));
    for (size, frame, bounds) in [
        ([299, 200], Some(visible), Some(AREA)),
        ([293, 200], None, None),
        ([0, 0], Some(Rect { right: 107, ..visible }), None),
    ] {
        assert_eq!(at(size, frame, bounds), Err(Code::ObservationUnavailable));
    }
}

#[test]
fn a_window_that_cannot_be_pictured_gives_a_reply_and_no_pixels() {
    let mut scene = Scene::new();
    let mut reasons = HashSet::new();
    scene.fake.change(WINDOW, |window| window.visible = false);
    reasons.insert(scene.miss());
    scene.fake.change(WINDOW, |window| window.visible = true);
    scene.glass.facts().minimized = true;
    assert!(!reasons.insert(scene.miss()));
    scene.glass.facts().minimized = false;
    for unclear in [Some(true), None] {
        scene.fake.change(WINDOW, |window| window.cloaked = unclear);
        reasons.insert(scene.miss());
    }
    scene.fake.change(WINDOW, |window| window.cloaked = Some(false));
    scene.glass.facts().protected = Some(true);
    reasons.insert(scene.miss());
    scene.glass.facts().protected = Some(false);
    assert_eq!(reasons.len(), 3, "hidden, elsewhere and protected: {reasons:?}");
    assert!(scene.log().is_empty(), "the graphics driver was never asked");
    assert!(scene.take(1280).is_ok_and(|reply| reply["image"]["png"].is_string()));
    // Windows says nothing about it. What a program protects is not in the
    // pixels, so this is no reason to refuse.
    scene.glass.facts().protected = None;
    assert!(scene.take(1280).is_ok_and(|reply| reply["image"]["png"].is_string()));
}

#[test]
fn a_window_that_closes_itself_off_during_the_capture_gives_no_pixels() {
    type Change = fn(&Glass, &Fake);
    let changes: [Change; 4] = [
        |glass, _| glass.facts().protected = Some(true),
        |_, fake| fake.change(WINDOW, |window| window.cloaked = Some(true)),
        |_, fake| fake.change(WINDOW, |window| window.cloaked = None),
        |_, fake| fake.change(WINDOW, |window| window.visible = false),
    ];
    for change in changes {
        let mut scene = Scene::new();
        let fake = scene.fake.clone();
        scene.on_grab(move |glass, _| {
            change(glass, &fake);
            Ok(pixels(AREA))
        });
        scene.miss();
    }
}

#[test]
fn a_changed_window_or_desktop_is_an_error_and_nothing_is_remembered() {
    type Change = fn(&Glass, &Fake);
    let changes: [Change; 5] = [
        |glass, _| glass.facts().bounds = Some(Rect { left: 101, ..AREA }),
        |glass, _| glass.facts().bounds = None,
        |glass, _| glass.facts().minimized = true,
        |_, fake| fake.destroy(WINDOW),
        // The number of the window now belongs to another program.
        |_, fake| {
            fake.process(9, "other");
            fake.change(WINDOW, |window| window.pid = 9);
        },
    ];
    for change in changes {
        let mut scene = Scene::new();
        let fake = scene.fake.clone();
        scene.on_grab(move |glass, _| {
            change(glass, &fake);
            Ok(pixels(AREA))
        });
        assert_eq!(scene.take(1280).unwrap_err().code, Code::StaleTarget);
    }
}

/// The screen of these tests belongs to one thread, so it cannot change while
/// the pixels are read. The pixel source answers only after the change.
#[test]
fn a_changed_or_locked_desktop_ends_the_capture() {
    for lock in [false, true] {
        let mut scene = Scene::new();
        let screen = scene.screen.clone();
        // The first call of `layout` is before the pixels.
        struct Turning(Screen, std::cell::Cell<u32>, bool);
        impl crate::desktop_driver::screen::Desktop for Turning {
            fn interactive(&self) -> bool {
                self.0.interactive() && !(self.2 && self.1.get() > 0)
            }
            fn asleep(&self) -> bool {
                false
            }
            fn layout(&self) -> Result<Layout> {
                let mut layout = self.0.layout()?;
                if self.1.replace(self.1.get() + 1) > 0 {
                    layout.canvas.right += 1;
                }
                Ok(layout)
            }
            fn lease(&self, _: &Request) -> Result<Box<dyn crate::desktop_driver::screen::Lease>> {
                panic!("a picture needs no input")
            }
        }
        scene.cx.desktop = Rc::new(Turning(screen, std::cell::Cell::new(0), lock));
        let expected = if lock {
            Code::DesktopUnavailable
        } else {
            Code::StaleTarget
        };
        assert_eq!(scene.take(1280).unwrap_err().code, expected);
    }
}

#[test]
fn a_window_without_a_rectangle_or_a_huge_desktop_is_refused_before_the_pixels() {
    let mut scene = Scene::new();
    for none in [None, Some(Rect { right: 100, ..AREA })] {
        scene.glass.facts().bounds = none;
        assert_eq!(scene.take(1280).unwrap_err().code, Code::StaleTarget);
    }
    scene.glass.facts().bounds = Some(AREA);
    let huge = Rect {
        left: 0,
        top: 0,
        right: 16_000,
        bottom: 4001,
    };
    let layout = Layout::new(huge, vec![("one".into(), AREA)]).unwrap();
    scene.screen.0.borrow_mut().layout = Some(layout);
    scene.miss();
    assert!(scene.log().is_empty());
}

#[test]
fn a_moved_dpi_is_unknown_to_a_later_click() {
    let mut scene = Scene::new();
    scene.on_grab(|glass, _| {
        glass.facts().dpi = 144;
        Ok(pixels(AREA))
    });
    let reply = scene.take(1280).unwrap();
    let id = reply["image"]["id"].as_str().unwrap();
    let known = scene.cx.captures.find(&scene.binding.with_capture(id)).unwrap();
    assert_eq!(known.dpi, 0);
}

#[test]
fn a_picture_right_after_our_input_waits_for_its_effect() {
    let mut scene = Scene::new();
    let request = scene.clock.request(Duration::from_secs(6)).0;
    scene.cx.last_input.note(&request);
    scene.clock.advance(Duration::from_millis(100));
    scene.take_with(1280, &request).unwrap();
    assert_eq!(scene.clock.waits(), [Duration::from_millis(400)]);
    assert_eq!(scene.log(), ["composed", "make", "grab"]);

    scene.take_with(1280, &request).unwrap();
    assert_eq!(scene.log(), ["composed", "make", "grab", "grab"], "the device stays");
}

#[test]
fn after_any_failure_the_graphics_device_is_made_again() {
    let mut scene = Scene::new();
    scene.take(1280).unwrap();
    scene.on_grab(|_, _| Err(unavailable("Windows could not capture this window.")));
    assert_eq!(scene.miss(), "Windows could not capture this window.");
    scene.on_grab(|_, _| panic!("a bug"));
    assert_eq!(scene.miss(), "Taking the picture failed.");
    scene.on_grab(|_, _| {
        Ok(Pixels {
            rgb: vec![[0; 3]; 7],
            ..pixels(AREA)
        })
    });
    assert_eq!(scene.miss(), "The picture is not complete.");
    scene.on_grab(|_, _| Ok(pixels(AREA)));
    scene.take(1280).unwrap();
    let round = ["make", "grab", "drop"];
    let expected = [&["make", "grab"][..], &["grab", "drop"], &round, &round, &round[..2]].concat();
    assert_eq!(scene.log(), expected);
}

/// In real time, like every pause of the client.
#[test]
fn a_pause_gives_the_graphics_device_back() {
    let mut scene = Scene::new();
    let (glass, step) = (scene.glass.clone(), scene.step.clone());
    let make: Make = Box::new(move || {
        glass.note("make");
        let (glass, step) = (glass.clone(), step.clone());
        Ok(Box::new(Lens { glass, step }))
    });
    let surface: Arc<dyn Surface> = Arc::new(scene.glass.clone());
    scene.cx.capture = State(Some(Eyes {
        worker: Worker::resting(surface.clone(), make, Duration::from_millis(300)),
        surface,
    }));
    scene.take(1280).unwrap();
    soon("the device is gone", || scene.log().len() == 3);
    assert_eq!(scene.log(), ["make", "grab", "drop"]);
    scene.take(1280).unwrap();
    assert_eq!(scene.log()[3..], ["make", "grab"]);
}

#[test]
fn a_slow_window_costs_one_picture_and_not_the_session() {
    let mut scene = Scene::new();
    scene.on_grab(|_, request| {
        request.wait(Duration::from_secs(60))?;
        unreachable!("the limit is 2.5 seconds")
    });
    assert_eq!(scene.miss(), "The window gave no complete picture in time.");
    assert_eq!(scene.clock.waits(), [Duration::from_millis(2500)]);
}

#[test]
fn the_deadline_of_the_request_is_an_error_even_inside_the_limit() {
    let mut scene = Scene::new();
    scene.on_grab(|_, request| {
        request.wait(Duration::from_secs(60))?;
        unreachable!("the request has one second")
    });
    let request = scene.clock.request(Duration::from_secs(1)).0;
    let failure = scene.take_with(1280, &request).unwrap_err();
    assert_eq!(failure.code, Code::DeadlineExceeded);
}

#[test]
fn a_stop_ends_the_capture_and_a_finished_picture_does_not_win() {
    let mut scene = Scene::new();
    let (request, cancel) = scene.clock.request(Duration::from_secs(6));
    scene.on_grab(move |_, _| {
        cancel.set();
        Ok(pixels(AREA))
    });
    let failure = scene.take_with(1280, &request).unwrap_err();
    assert_eq!(failure.code, Code::Cancelled);

    let (request, cancel) = scene.clock.request(Duration::from_secs(6));
    scene.clock.cancel_after(Duration::from_millis(300), &cancel);
    scene.on_grab(|_, request| {
        request.wait(Duration::from_millis(300))?;
        unreachable!("stopped")
    });
    let failure = scene.take_with(1280, &request).unwrap_err();
    assert_eq!(failure.code, Code::Cancelled);
    let log = scene.log();
    assert_eq!(log.last(), Some(&"drop"), "nothing keeps reading the screen: {log:?}");
}

/// The graphics driver hangs. This uses real time: the point is that the
/// answer comes although the thread does not.
#[test]
fn a_hanging_graphics_driver_is_never_waited_for_and_never_used_twice() {
    let mut scene = Scene::new();
    let (release, hang) = mpsc::channel::<()>();
    scene.on_grab(move |_, _| {
        let _ = hang.recv();
        Ok(pixels(AREA))
    });
    let start = Instant::now();
    let cancel = Cancel::default();
    let request = Request::new(Arc::new(RealTime), cancel.clone(), Duration::from_secs(30));
    let stop = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        cancel.set();
    });
    assert_eq!(scene.take_with(1280, &request).unwrap_err().code, Code::Cancelled);
    assert!(start.elapsed() < Duration::from_secs(5));
    stop.join().unwrap();

    // The thread is still away. This is an error, not a missed picture: the
    // client then replaces the process.
    let failure = scene.take(1280).unwrap_err();
    assert_eq!(failure.code, Code::ExecutionFailed);
    assert_eq!(scene.log(), ["make", "grab"], "no second call and no second thread");

    // It came back after all, and what it brought is thrown away.
    scene.glass.facts().log.clear();
    drop(release);
    let mut reply = Err(failure);
    soon("the thread is usable again", || {
        reply = scene.take(1280);
        reply.is_ok()
    });
    assert_eq!(scene.log(), ["drop", "make", "grab"]);
}

#[test]
fn a_hang_past_the_deadline_is_answered_too() {
    let mut scene = Scene::new();
    let (release, hang) = mpsc::channel::<()>();
    scene.on_grab(move |_, _| {
        let _ = hang.recv();
        Ok(pixels(AREA))
    });
    let request = Request::new(Arc::new(RealTime), Cancel::default(), Duration::from_millis(50));
    let failure = scene.take_with(1280, &request).unwrap_err();
    assert_eq!(failure.code, Code::DeadlineExceeded);
    drop(release);
}

/// The other half of the contract: the client accepts a picture and refuses a
/// miss with a text of its own, which does not end the driver.
#[test]
fn the_client_reads_both_replies() {
    use crate::native_agent::read_capture;
    let mut scene = Scene::new();
    let target = scene.binding.value();
    for (max, size) in [(1280, [300, 200]), (99, [99, 66])] {
        let picture = scene.take(max).unwrap();
        assert_eq!(read_capture(picture, &target), Ok((size, [100, 50, 300, 200])));
    }
    scene.glass.facts().protected = Some(true);
    let miss = scene.take(1280).unwrap();
    let refusal = "The driver could not confirm a complete compositor window capture.";
    assert_eq!(read_capture(miss, &target), Err(refusal));
}

fn small(area: Rect, change: Option<(usize, usize)>) -> Pixels {
    let [width, height] = area.size().unwrap();
    let mut rgb: Vec<_> = (0..width * height).map(|n| [n as u8, 7, (n / 90) as u8 * 40]).collect();
    if let Some((at, colour)) = change {
        rgb[at][colour] ^= 0x40;
    }
    Pixels { area, rgb }
}

/// Reads a window, lets something happen and looks again: in the way without
/// digests, in the way with them, and with an approved picture that has none.
fn looked_again(scene: &mut Scene, max: u32, mut happens: impl FnMut(&mut Scene, bool)) -> [bool; 3] {
    use crate::native_agent::still_shows;
    let target = scene.binding.value();
    let ways = [
        (Want::Picture, Want::Picture),
        (Want::Both, Want::Digest),
        (Want::Picture, Want::Both),
    ];
    ways.map(|(first, second)| {
        let mut take = |want| {
            let request = scene.clock.request(Duration::from_secs(6)).0;
            scene.take_as(max, want, &request).unwrap()
        };
        let seen = take(first);
        happens(scene, true);
        let request = scene.clock.request(Duration::from_secs(6)).0;
        let now = scene.take_as(max, second, &request).unwrap();
        happens(scene, false);
        still_shows(seen, now, &target).unwrap()
    })
}

#[test]
fn a_digest_and_a_picture_give_the_same_answer_for_every_pixel() {
    let area = Rect {
        right: 124,
        bottom: 68,
        ..AREA
    };
    let (mut kept, mut lost) = (0, 0);
    // As large as the window, and made smaller for the client.
    for max in [1280, 15] {
        let mut scene = Scene::new();
        scene.glass.facts().bounds = Some(area);
        scene.on_grab(move |_, _| Ok(small(area, None)));
        assert_eq!(looked_again(&mut scene, max, |_, _| {}), [true; 3]);
        for at in 0..24 * 18 {
            let change = Some((at, at % 3));
            let [old, new, mixed] = looked_again(&mut scene, max, |scene, on| {
                scene.on_grab(move |_, _| Ok(small(area, change.filter(|_| on))));
            });
            assert!(old == new && old == mixed, "{at} {max}: {old} {new} {mixed}");
            // A picture as large as the window shows every pixel.
            assert!(max == 15 || !new, "{at}");
            *if new { &mut kept } else { &mut lost } += 1;
        }
    }
    assert!(lost >= 24 * 18 && kept + lost == 2 * 24 * 18);
}

#[test]
fn a_digest_and_a_picture_give_the_same_answer_for_another_size_or_place() {
    let visible = Rect { left: 107, ..AREA };
    for (now, expected) in [
        (AREA, true),
        // Another part of the window is visible now.
        (visible, false),
        // One row less.
        (Rect { bottom: 249, ..AREA }, false),
        // As many pixels, but in another shape.
        (
            Rect {
                right: 300,
                bottom: 350,
                ..AREA
            },
            false,
        ),
        // The same pixels somewhere else.
        (
            Rect {
                left: 101,
                right: 401,
                ..AREA
            },
            false,
        ),
    ] {
        let plain = |area: Rect| {
            let [width, height] = area.size().unwrap();
            Pixels {
                area,
                rgb: vec![[9; 3]; (width * height) as usize],
            }
        };
        let mut scene = Scene::new();
        scene.on_grab(move |_, _| Ok(plain(AREA)));
        let answers = looked_again(&mut scene, 1280, |scene, on| {
            let area = if on { now } else { AREA };
            scene.glass.facts().bounds = Some(area);
            scene.on_grab(move |_, _| Ok(plain(area)));
        });
        assert_eq!(answers, [expected; 3], "{now:?}");
    }
}

#[test]
fn a_digest_comes_from_a_new_picture_taken_like_any_other() {
    let mut scene = Scene::new();
    let mut take = |want| {
        let request = scene.clock.request(Duration::from_secs(6)).0;
        scene.cx.last_input.note(&request);
        let reply = scene.take_as(1280, want, &request).unwrap();
        let log = std::mem::take(&mut scene.glass.facts().log);
        (reply, log, scene.clock.waits().len())
    };
    take(Want::Picture);
    let (mut both, first, waits) = take(Want::Both);
    let (mut alone, second, more) = take(Want::Digest);
    // It waits for the effect of our input, then asks for the pixels.
    assert_eq!(first, ["composed", "grab"]);
    assert_eq!((second, more - waits), (first, waits / 2));
    assert_eq!(alone["image"]["digest"], both["image"]["digest"]);
    assert_eq!(alone["image"].get("png"), None);
    // The rest of the reply is the same, but for the id.
    let ids = [&mut both, &mut alone].map(|reply| reply["image"]["id"].take());
    assert_ne!(ids[0], ids[1]);
    both["image"].as_object_mut().unwrap().remove("png").unwrap();
    assert_eq!(alone, both);
    // A click may name either.
    for id in ids {
        let binding = scene.binding.with_capture(id.as_str().unwrap());
        assert!(scene.cx.captures.find(&binding).is_ok());
    }
}

#[test]
fn without_a_picture_there_is_no_digest() {
    let mut scene = Scene::new();
    scene.glass.facts().protected = Some(true);
    for want in [Want::Both, Want::Digest] {
        let request = scene.clock.request(Duration::from_secs(6)).0;
        let reply = scene.take_as(1280, want, &request).unwrap();
        missed(&reply, &scene.binding);
        let target = scene.binding.value();
        let refusal = "The driver could not confirm a complete compositor window capture.";
        assert_eq!(
            crate::native_agent::still_shows(reply.clone(), reply, &target),
            Err(refusal)
        );
    }
}

/// Two displays, and the pixels of the second one.
fn two_displays() -> (Scene, Rect) {
    let scene = Scene::new();
    let first = Rect {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    let second = Rect {
        left: -300,
        right: 0,
        bottom: 200,
        ..first
    };
    let canvas = Rect { left: -300, ..first };
    let displays = vec![("A".into(), first), ("B".into(), second)];
    scene.screen.0.borrow_mut().layout = Layout::new(canvas, displays).ok();
    scene.on_grab(move |_, _| Ok(pixels(second)));
    (scene, second)
}

fn show(scene: &mut Scene, name: &str) -> Result<Value> {
    let request = scene.clock.request(Duration::from_secs(6)).0;
    display::whole(&mut scene.cx, name, 1280, &request)
}

#[test]
fn a_picture_of_a_display_names_the_display_and_no_window() {
    let (mut scene, area) = two_displays();
    let mut reply = show(&mut scene, "B").unwrap();
    assert_eq!(unpacked(&reply).1, pixels(area).rgb.as_flattened());
    assert_eq!(scene.log(), ["make", "grab display"], "no window is asked for");
    let id = reply["image"]["id"].as_str().unwrap().to_owned();
    reply["image"]["png"] = Value::Null;
    assert_eq!(
        reply,
        json!({"kind": "displayCapture",
            "image": {"id": id, "kind": "display", "scope": "B", "width": 300, "height": 200, "png": null},
            "coordinates": {"space": "window-pixels", "origin": "top-left", "nativeSpace": "screen-pixels",
                "toNative": [1.0, 0, 0, 1.0, -300, 0]}})
    );
    // A click may name only a point that this picture shows.
    assert!(scene.cx.screens.layout_at(&id, [-300, 199]).is_ok());
    for (id, point, code) in [
        (id.as_str(), [0, 0], Code::InvalidRequest),
        (id.as_str(), [-300, 200], Code::InvalidRequest),
        ("display:0", [-300, 0], Code::SnapshotExpired),
    ] {
        assert_eq!(scene.cx.screens.layout_at(id, point).unwrap_err().code, code);
    }
    // It never counts as a picture of a window.
    assert!(scene.cx.captures.find(&scene.binding.with_capture(&id)).is_err());
    for _ in 0..8 {
        show(&mut scene, "B").unwrap();
    }
    let old = scene.cx.screens.layout_at(&id, [-300, 0]);
    assert_eq!(old.unwrap_err().code, Code::SnapshotExpired);
}

#[test]
fn an_unknown_missed_or_changed_display_gives_no_pixels() {
    let (mut scene, _) = two_displays();
    let reply = show(&mut scene, "C").unwrap();
    assert_eq!(reply["image"]["stopReasons"], json!(["There is no such screen."]));
    assert!(scene.log().is_empty(), "the graphics driver was never asked");
    scene.on_grab(|_, _| Err(unavailable("missed")));
    let reply = show(&mut scene, "B").unwrap();
    assert_eq!(
        reply["image"],
        json!({"kind": "display", "scope": "B", "stopReasons": ["missed"]})
    );
    scene.on_grab(|_, _| Ok(pixels(AREA)));
    assert_eq!(
        show(&mut scene, "B").unwrap_err().code,
        Code::StaleTarget,
        "another place"
    );
    scene.screen.0.borrow_mut().interactive = false;
    assert_eq!(show(&mut scene, "B").unwrap_err().code, Code::DesktopUnavailable);
}

/// Makes the picture smaller itself, as the compositor's source does.
struct Narrow(u32);

impl Source for Narrow {
    fn limit(&mut self, max: u32) {
        self.0 = max;
    }

    fn grab(&mut self, _: &Window, _: &Request) -> Result<Pixels> {
        let size = Geometry::new([0, 0], AREA.size().unwrap(), self.0)?.size();
        Ok(Pixels {
            area: AREA,
            rgb: vec![[9, 8, 7]; (size[0] * size[1]) as usize],
        })
    }
}

#[test]
fn a_source_is_told_the_longest_side_and_may_send_the_small_picture() {
    let mut scene = Scene::new();
    let surface: Arc<dyn Surface> = Arc::new(scene.glass.clone());
    scene.cx.capture = State(Some(Eyes {
        worker: Worker::new(surface.clone(), Box::new(|| Ok(Box::new(Narrow(1))))),
        surface,
    }));
    let native = AREA.size().unwrap();
    for max in [1280, 100, 60] {
        let reply = scene.take(max).unwrap();
        let (info, pixels) = unpacked(&reply);
        let size = Geometry::new([0, 0], native, max).unwrap().size();
        assert_eq!([info.width, info.height], size);
        assert!(pixels.as_chunks().0.iter().all(|pixel| *pixel == [9, 8, 7]));
        // The area on the screen stays the native one.
        let ratio = f64::from(native[0]) / f64::from(size[0]);
        assert_eq!(reply["coordinates"]["toNative"][0], json!(ratio));
    }
}
