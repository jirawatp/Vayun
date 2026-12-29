//! The loop against a scripted desktop: one test at least for every reason to
//! stop, each with the number of clicks that were sent before it.
use super::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const SIZE: [u32; 2] = [640, 480];
const AREA: Rect = [160, 120, 480, 360];
const BLUE: [u8; 3] = [47, 107, 255];
/// Cells of the game, each 40 pixels wide.
const CELLS: [Rect; 4] = [
    [180, 140, 220, 180],
    [380, 140, 420, 180],
    [180, 280, 220, 320],
    [380, 280, 420, 320],
];
const CLICK: Duration = ms(20);

fn middle([l, t, r, b]: Rect) -> [i32; 2] {
    [(l + r) / 2, (t + b) / 2]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Moment {
    Read,
    Window,
    Open,
    Frame,
    Click,
}

/// What the model says when it is asked.
#[derive(Clone, Copy)]
enum Say {
    At([i32; 2]),
    Nothing,
    /// It is told to stop, because the picture got too old.
    Slow,
    Broken,
}

type Hook = Box<dyn FnMut(&mut Desk, Moment) -> Option<End>>;

type Model = Box<dyn FnMut(&[u8], [u32; 2], Rect, &dyn Fn() -> bool) -> Option<([i32; 2], f64)>>;

/// A window with a game in it. A click on the block moves it to the next cell.
struct Desk {
    now: Rc<Cell<Duration>>,
    /// What a picture of the driver takes.
    reading: Duration,
    blocks: Vec<Rect>,
    /// Where the block goes after each click. The last one stays.
    next: Vec<Vec<Rect>>,
    ink: [u8; 3],
    paint: Vec<(Rect, [u8; 3])>,
    lines: Lines,
    clicks: Vec<[i32; 2]>,
    streams: bool,
    open: bool,
    /// No newer frame until something changes.
    still: bool,
    /// The answers that are left. Without one it finds nothing.
    model: Rc<RefCell<Vec<Say>>>,
    asked: Rc<Cell<usize>>,
    apart: Duration,
    seen: RefCell<Vec<Moment>>,
    hook: Option<Hook>,
    /// Stops at this check, counted from one.
    stop: Option<(usize, Why)>,
    stops: Cell<usize>,
    /// From when until when the person speaks.
    speech: Option<(Duration, Duration)>,
}

impl Desk {
    fn new() -> Self {
        Self {
            now: Rc::new(Cell::new(ms(5_000))),
            reading: ms(60),
            blocks: vec![CELLS[0]],
            next: CELLS.iter().cycle().skip(1).take(400).map(|cell| vec![*cell]).collect(),
            ink: BLUE,
            paint: vec![],
            lines: vec![("Score 7".into(), [20, 20, 60, 16]), ("12".into(), [300, 130, 20, 16])],
            clicks: vec![],
            streams: false,
            open: false,
            still: false,
            model: Rc::default(),
            asked: Rc::default(),
            apart: Duration::ZERO,
            seen: RefCell::default(),
            hook: None,
            stop: None,
            stops: Cell::new(0),
            speech: None,
        }
    }

    fn streaming() -> Self {
        Self {
            streams: true,
            ..Self::new()
        }
    }

    fn hook(mut self, hook: impl FnMut(&mut Self, Moment) -> Option<End> + 'static) -> Self {
        self.hook = Some(Box::new(hook));
        self
    }

    /// Runs the test's hook, which can change anything here.
    fn at(&mut self, moment: Moment) -> Option<End> {
        self.seen.borrow_mut().push(moment);
        let mut hook = self.hook.take()?;
        let end = hook(self, moment);
        self.hook = Some(hook);
        end
    }

    fn pass(&self, time: Duration) {
        self.now.set(self.now.get() + time);
    }

    fn say(self, answers: &[Say]) -> Self {
        *self.model.borrow_mut() = answers.to_vec();
        self
    }

    /// The model, which sees the area and 40 pixels around it.
    fn look(&self) -> Model {
        let (now, model, asked) = (self.now.clone(), self.model.clone(), self.asked.clone());
        Box::new(move |rgb, size, view, stop| {
            assert_eq!((rgb.len(), size), (640 * 480 * 3, SIZE));
            assert_eq!(view, [120, 80, 520, 400]);
            asked.set(asked.get() + 1);
            let left = model.borrow().len();
            match if left > 0 {
                model.borrow_mut().remove(0)
            } else {
                Say::Nothing
            } {
                Say::At(at) => Some((at, 0.9)),
                Say::Nothing => Some(([300, 200], 0.02)),
                Say::Broken => None,
                Say::Slow => {
                    assert!(!stop());
                    now.set(now.get() + ms(600));
                    assert!(stop());
                    None
                }
            }
        })
    }

    fn count(&self, moment: Moment) -> usize {
        self.seen.borrow().iter().filter(|seen| **seen == moment).count()
    }

    fn picture(&self, lines: bool, sequence: u64) -> Picture {
        let mut rgb = [200; 3].repeat((SIZE[0] * SIZE[1]) as usize);
        let blocks = self.blocks.iter().map(|rect| (*rect, self.ink));
        for ([l, t, r, b], ink) in blocks.chain(self.paint.iter().copied()) {
            for y in t..b {
                let row = (y as usize * SIZE[0] as usize + l as usize) * 3;
                rgb[row..row + (r - l) as usize * 3].copy_from_slice(&ink.repeat((r - l) as usize));
            }
        }
        Picture {
            size: SIZE,
            rgb,
            at: self.now.get(),
            lines: lines.then(|| self.lines.clone()),
            sequence,
        }
    }

    fn terms(clicks: u32) -> Terms {
        let block = block::agreed(Self::new().picture(true, 0).frame().unwrap(), 200, 160, AREA, &[]).unwrap();
        Terms {
            area: AREA,
            block,
            time: Duration::from_secs(30),
            clicks,
        }
    }

    /// What was asked about is always the fresh game. `self` is what is there
    /// after the yes.
    fn run(&mut self, clicks: u32) -> Report {
        self.run_for(clicks, 30)
    }

    fn run_for(&mut self, clicks: u32, seconds: u64) -> Report {
        let asked = Asked::of(&Self::new().picture(true, 0)).unwrap();
        let terms = Terms {
            time: Duration::from_secs(seconds),
            ..Self::terms(clicks)
        };
        let mut look = self.look();
        let report = run(self, &mut look, &terms, &asked);
        assert_eq!(report.clicks as usize, self.clicks.len());
        assert!(!self.open, "the stream outlived the loop");
        report
    }
}

impl World for Desk {
    fn now(&self) -> Duration {
        self.now.get()
    }

    fn sleep(&mut self, time: Duration) {
        self.pass(time);
    }

    fn stopped(&self) -> Option<End> {
        self.stops.set(self.stops.get() + 1);
        let (at, why) = self.stop?;
        (self.stops.get() >= at).then(|| End::new(why, ""))
    }

    fn held(&self) -> bool {
        self.speech
            .is_some_and(|(from, to)| (from..to).contains(&self.now.get()))
    }

    fn read(&mut self) -> Result<Picture, End> {
        let end = self.at(Moment::Read);
        let picture = self.picture(true, 0);
        self.pass(self.reading);
        end.map_or(Ok(picture), Err)
    }

    fn window(&mut self) -> Result<(), End> {
        self.at(Moment::Window).map_or(Ok(()), Err)
    }

    fn open(&mut self) -> bool {
        assert!(!self.open);
        self.at(Moment::Open);
        self.open = self.streams;
        self.open
    }

    fn frame(&mut self, after: u64, wait: Duration) -> Shot {
        assert!(self.open);
        if self.at(Moment::Frame).is_some() {
            return Shot::Lost;
        }
        // Sixty frames a second while something moves.
        let newest = self.now.get().as_millis() as u64 / 16;
        if self.still || (newest <= after && wait < ms(16)) {
            self.pass(wait);
            return Shot::Still;
        }
        if newest <= after {
            self.pass(ms(16));
        }
        Shot::New(self.picture(false, newest.max(after + 1)))
    }

    fn close(&mut self) {
        self.open = false;
    }

    fn apart(&self, _: [i32; 2]) -> Duration {
        self.apart
    }

    fn click(&mut self, at: [i32; 2], before: Duration) -> Result<(), End> {
        assert!(self.now.get() <= before);
        if let Some(end) = self.at(Moment::Click) {
            return Err(end);
        }
        self.pass(CLICK);
        self.clicks.push(at);
        let held = |cell: &Rect| cell[0] <= at[0] && at[0] < cell[2] && cell[1] <= at[1] && at[1] < cell[3];
        if self.blocks.iter().any(held) && !self.next.is_empty() {
            self.blocks = self.next.remove(0);
        }
        Ok(())
    }
}

fn why(report: &Report) -> (Why, u32) {
    (report.end.why, report.clicks)
}

/// Ends with `end` the `n`th time that the loop comes to this moment.
fn nth(moment: Moment, n: usize, end: End) -> impl FnMut(&mut Desk, Moment) -> Option<End> {
    move |desk, now| (now == moment && desk.count(moment) == n).then(|| end.clone())
}

#[test]
fn the_block_is_followed_from_cell_to_cell_until_the_click_limit() {
    for mut desk in [Desk::new(), Desk::streaming()] {
        let report = desk.run(7);
        assert_eq!(why(&report), (Why::LimitClicks, 7));
        assert_eq!(
            desk.clicks,
            CELLS.iter().cycle().take(7).map(|c| middle(*c)).collect::<Vec<_>>()
        );
        // Colour alone finds the only block.
        assert_eq!(desk.asked.get(), 0);
        assert_eq!(
            report.answer("blue square", AREA, SIZE),
            format!(
                "Clicked “blue square” 7 times in {:.1} s inside the area; stopped: the click limit.",
                report.time.as_secs_f64()
            )
        );
        // One question about the window before every click, one about the yes.
        assert_eq!(desk.count(Moment::Click), 7);
        assert!(desk.count(Moment::Window) >= 7);
    }
}

#[test]
fn clicks_keep_a_gap_and_the_time_limit_ends_them() {
    let mut desk = Desk::new();
    desk.reading = ms(1);
    let report = desk.run_for(1000, 1);
    // 100 ms at least from one click to the next.
    assert_eq!(report.end.why, Why::LimitSeconds);
    assert_eq!(report.clicks, 10);
}

#[test]
fn a_pause_or_the_persons_hands_stop_it_at_every_check() {
    // The checks of one cycle: at its start, before the model, before the
    // question about the window and just before the click.
    for n in 1..=5 {
        for reason in [Why::UserInput, Why::Paused] {
            let mut desk = Desk::new();
            desk.stop = Some((n, reason));
            assert_eq!(why(&desk.run(5)), (reason, u32::from(n == 5)));
        }
    }
    // Also while the model looks.
    let mut desk = Desk::new().say(&[Say::Broken]);
    desk.blocks = vec![CELLS[1], CELLS[2]];
    desk.stop = Some((3, Why::UserInput));
    assert_eq!(why(&desk.run(5)), (Why::UserInput, 0));
    assert_eq!(desk.asked.get(), 1);
}

#[test]
fn no_click_starts_while_the_person_speaks() {
    // They begin during a look, or right before a click that is ready.
    for (moment, from) in [(Moment::Read, 3), (Moment::Window, 3)] {
        for (length, end) in [(4, (Why::LimitClicks, 5)), (60, (Why::LimitSeconds, 2))] {
            let mut desk = Desk::new().hook(move |desk, now| {
                if now == moment && desk.speech.is_none() && desk.count(moment) == from {
                    let begun = desk.now.get();
                    desk.speech = Some((begun, begun + Duration::from_secs(length)));
                }
                assert!(now != Moment::Click || !desk.held(), "a click in the middle of a word");
                None
            });
            let report = desk.run(5);
            assert_eq!(why(&report), end, "{moment:?} {length}");
            assert!(report.time >= Duration::from_secs(length.min(30)));
        }
    }
}

#[test]
fn the_persons_hands_come_before_the_trouble_they_cause() {
    for (moment, end) in [
        (Moment::Read, End::new(Why::NoPicture, "x")),
        (Moment::Window, End::new(Why::FrontChanged, "")),
        (Moment::Click, End::new(Why::ClickFailed, "x")),
    ] {
        let mut desk = Desk::new().hook(move |desk, now| {
            if now != moment {
                return None;
            }
            desk.stop = Some((0, Why::UserInput));
            Some(end.clone())
        });
        assert_eq!(why(&desk.run(5)), (Why::UserInput, 0));
    }
}

#[test]
fn trouble_with_the_window_or_the_driver_ends_it_with_its_own_reason() {
    for (moment, reason) in [
        (Moment::Read, Why::NoPicture),
        (Moment::Read, Why::WindowChanged),
        (Moment::Window, Why::FrontChanged),
        (Moment::Window, Why::FrontUnknown),
        (Moment::Window, Why::Covered),
        (Moment::Click, Why::ClickFailed),
        (Moment::Click, Why::DriverTimeout),
    ] {
        let mut desk = Desk::new().hook(nth(moment, 2, End::new(reason, "why")));
        let report = desk.run(5);
        assert_eq!(why(&report), (reason, 1));
        assert!(report.answer("a", AREA, SIZE).ends_with(" (why)."));
    }
}

#[test]
fn a_window_of_another_size_is_not_the_one_agreed_to() {
    struct Small(Desk);
    let mut desk = Small(Desk::new());
    impl World for Small {
        fn now(&self) -> Duration {
            self.0.now()
        }
        fn sleep(&mut self, time: Duration) {
            self.0.sleep(time);
        }
        fn stopped(&self) -> Option<End> {
            None
        }
        fn held(&self) -> bool {
            false
        }
        fn read(&mut self) -> Result<Picture, End> {
            Ok(Picture {
                size: [639, 480],
                rgb: [200; 3].repeat(639 * 480),
                ..self.0.read()?
            })
        }
        fn window(&mut self) -> Result<(), End> {
            Ok(())
        }
        fn open(&mut self) -> bool {
            unreachable!()
        }
        fn frame(&mut self, _: u64, _: Duration) -> Shot {
            unreachable!()
        }
        fn close(&mut self) {}
        fn apart(&self, _: [i32; 2]) -> Duration {
            unreachable!()
        }
        fn click(&mut self, _: [i32; 2], _: Duration) -> Result<(), End> {
            unreachable!()
        }
    }
    let asked = Asked::of(&Desk::new().picture(true, 0)).unwrap();
    assert_eq!(
        why(&run(
            &mut desk,
            &mut |_, _, _, _| unreachable!(),
            &Desk::terms(5),
            &asked
        )),
        (Why::WindowChanged, 0)
    );
}

/// Changes the scene after `clicks` clicks.
fn after(clicks: usize, mut change: impl FnMut(&mut Desk) + 'static) -> impl FnMut(&mut Desk, Moment) -> Option<End> {
    move |desk, _| {
        if desk.clicks.len() == clicks {
            change(desk);
        }
        None
    }
}

#[test]
fn a_change_around_or_over_the_area_stops_it() {
    for desk in [Desk::new, Desk::streaming] {
        let mut dialog = desk().hook(after(2, |desk| desk.paint = vec![([0, 400, 640, 480], [30; 3])]));
        assert_eq!(why(&dialog.run(9)), (Why::OutsideChanged, 2));
        let mut toast = desk().hook(after(2, |desk| desk.paint = vec![([448, 416, 640, 480], [30; 3])]));
        assert_eq!(why(&toast.run(9)), (Why::OutsideChanged, 2));
        let mut cover = desk().hook(after(2, |desk| desk.paint = vec![([256, 160, 480, 352], [30; 3])]));
        let report = cover.run(9);
        assert!(matches!(report.end.why, Why::Covered), "{report:?}");
        assert_eq!(report.clicks, 2);
    }
}

#[test]
fn new_words_in_the_area_stop_it_and_counters_do_not() {
    let words = |text: &'static str| move |desk: &mut Desk| desk.lines[1].0 = text.into();
    let mut desk = Desk::new().hook(after(2, words("Buy now")));
    let report = desk.run(9);
    assert_eq!(why(&report), (Why::NewText, 2));
    // The words are the person's. Only the reason leaves the loop.
    assert!(!report.answer("a", AREA, SIZE).contains("Buy"));
    let mut desk = Desk::new().hook(after(2, words("999")));
    assert_eq!(why(&desk.run(4)), (Why::LimitClicks, 4));
    // Outside the area they are the business of the pictures around it.
    let mut desk = Desk::new().hook(after(2, |desk| desk.lines[0].0 = "Level up".into()));
    assert_eq!(why(&desk.run(4)), (Why::LimitClicks, 4));
    // Frames have no text. The driver looks beside them once a second.
    let mut desk = Desk::streaming().hook(after(2, words("Buy now")));
    let report = desk.run(1000);
    assert_eq!(report.end.why, Why::NewText);
    assert!(report.time <= ms(1_300), "{report:?}");
}

#[test]
fn text_on_a_block_that_looks_right_is_not_clicked() {
    let mut desk = Desk::new().hook(after(1, |desk| {
        // The same words as at the question, but now on the block.
        desk.lines[1].1 = [385, 150, 20, 10];
    }));
    let report = desk.run(9);
    assert_eq!(why(&report), (Why::Absent, 1));
}

#[test]
fn a_target_that_stays_away_ends_it_after_frames_or_time() {
    let gone = |desk: &mut Desk| desk.blocks.clear();
    let mut desk = Desk::new().hook(after(2, gone));
    let report = desk.run(9);
    assert_eq!(why(&report), (Why::Absent, 2));
    assert_eq!(desk.asked.get(), 15);
    assert_eq!(
        report.end.reason(),
        "the target did not show in the area (nothing stood out (score 0.02))."
    );
    let mut desk = Desk::new().hook(after(2, gone));
    desk.reading = ms(500);
    let report = desk.run(9);
    assert_eq!(why(&report), (Why::Absent, 2));
    assert_eq!(desk.asked.get(), 6);
    // It comes back in time.
    let mut desk = Desk::new().hook(move |desk, moment| {
        if desk.clicks.len() == 2 && desk.asked.get() == 0 {
            desk.blocks.clear();
        } else if desk.asked.get() == 9 && moment == Moment::Read && desk.clicks.len() == 2 {
            desk.blocks = vec![CELLS[2]];
        }
        None
    });
    assert_eq!(why(&desk.run(4)), (Why::LimitClicks, 4));
}

#[test]
fn a_block_of_another_colour_or_size_is_never_clicked() {
    let mut desk = Desk::new().hook(after(1, |desk| desk.ink = [255, 107, 47]));
    assert_eq!(why(&desk.run(9)), (Why::Absent, 1));
    let mut desk = Desk::new().hook(after(1, |desk| desk.blocks = vec![[380, 140, 440, 200]]));
    assert_eq!(why(&desk.run(9)), (Why::Absent, 1));
    // The model may point at one. The block still has to match.
    let mut desk = Desk::new().hook(after(1, |desk| {
        desk.ink = [255, 107, 47];
        *desk.model.borrow_mut() = vec![Say::At([400, 160]); 15];
    }));
    let report = desk.run(9);
    assert_eq!(why(&report), (Why::Absent, 1));
    assert!(report
        .end
        .reason()
        .contains("(the colour there (#ff6b2f) is not the agreed one (#2f6bff))"));
}

#[test]
fn a_block_past_the_edge_is_not_clicked_and_the_answer_says_so() {
    let mut desk = Desk::new().hook(after(1, |desk| {
        desk.blocks = vec![[460, 200, 500, 240]];
        *desk.model.borrow_mut() = vec![Say::At([470, 220]); 15];
    }));
    let report = desk.run(9);
    assert_eq!(why(&report), (Why::Absent, 1));
    let answer = report.answer("blue square", AREA, SIZE);
    assert!(answer.contains("runs past the area's edge"), "{answer}");
    assert!(
        answer.contains("The region [160, 120, 480, 360] may cut off part of the grid"),
        "{answer}"
    );
    assert!(answer.contains("640x480 px picture"));
}

#[test]
fn a_point_at_the_very_edge_ends_it() {
    // Two blocks, so that the model has to choose.
    let mut desk = Desk::new().hook(after(1, |desk| {
        desk.blocks = vec![[160, 200, 200, 240], CELLS[1]];
        *desk.model.borrow_mut() = vec![Say::At([162, 220])];
    }));
    let report = desk.run(9);
    assert_eq!(why(&report), (Why::Edge, 1));
    assert!(report
        .end
        .reason()
        .contains("(162, 220) is within 4 px of the area's edge"));
}

#[test]
fn three_clicks_without_effect_end_it() {
    let mut desk = Desk::new();
    desk.next.clear();
    // After a click without effect the colour does not decide alone.
    *desk.model.borrow_mut() = vec![Say::At([200, 160]); 2];
    let report = desk.run(9);
    assert_eq!(why(&report), (Why::NoReaction, 3));
    assert_eq!(desk.asked.get(), 2);
}

#[test]
fn an_effect_in_between_starts_the_count_again() {
    let mut desk = Desk::new();
    let here = vec![CELLS[0]];
    desk.next = vec![
        here.clone(),
        here.clone(),
        vec![CELLS[1]],
        vec![CELLS[1]],
        vec![CELLS[1]],
    ];
    *desk.model.borrow_mut() = (0..9).map(|n| Say::At(middle(CELLS[usize::from(n >= 2)]))).collect();
    assert_eq!(why(&desk.run(9)), (Why::NoReaction, 6));
}

#[test]
fn a_model_that_fails_or_is_too_slow_ends_it() {
    let two = |desk: &mut Desk| desk.blocks = vec![CELLS[1], CELLS[2]];
    let mut desk = Desk::new().say(&[Say::Broken]).hook(after(1, two));
    assert_eq!(why(&desk.run(9)), (Why::Model, 1));
    let mut desk = Desk::new().say(&[Say::Slow, Say::Slow]).hook(after(1, two));
    assert_eq!(why(&desk.run(9)), (Why::TooSlow, 1));
    // One late answer is not the end.
    let mut desk = Desk::new().say(&[Say::Slow, Say::At([400, 160])]).hook(after(1, two));
    assert_eq!(why(&desk.run(2)), (Why::LimitClicks, 2));
}

#[test]
fn a_picture_older_than_the_limit_is_never_clicked_on() {
    let mut desk = Desk::new();
    desk.reading = ms(601);
    let report = desk.run(9);
    assert_eq!(why(&report), (Why::TooSlow, 0));
    assert_eq!(desk.count(Moment::Read), 3);
    assert!(report.end.reason().contains("0.60 s from asking for the picture"));
    // Later, two in a row are enough.
    let mut desk = Desk::new().hook(after(2, |desk| desk.reading = ms(700)));
    let report = desk.run(9);
    assert_eq!(why(&report), (Why::TooSlow, 2));
    let mut desk = Desk::new();
    desk.reading = ms(599);
    assert_eq!(why(&desk.run(2)), (Why::LimitClicks, 2));
}

#[test]
fn the_first_picture_after_the_yes_must_show_what_was_agreed_to() {
    let mut desk = Desk::new();
    desk.blocks.clear();
    let report = desk.run(9);
    assert_eq!(why(&report), (Why::ChangedWhileAsked, 0));
    assert!(report
        .end
        .reason()
        .contains("a block of about 40x40 px of colour #2f6bff no longer shows anywhere in the area"));
    let mut desk = Desk::new();
    desk.paint = vec![([0, 400, 640, 480], [30; 3])];
    assert_eq!(why(&desk.run(9)), (Why::ChangedWhileAsked, 0));
    // The block may have moved meanwhile.
    let mut desk = Desk::new();
    desk.blocks = vec![CELLS[3]];
    assert_eq!(why(&desk.run(1)), (Why::LimitClicks, 1));
    assert_eq!(desk.clicks, [middle(CELLS[3])]);
    // New words since the question.
    let mut desk = Desk::new();
    desk.lines[1].0 = "Delete all".into();
    assert_eq!(why(&desk.run(9)), (Why::NewText, 0));
}

#[test]
fn a_second_press_close_by_waits_until_it_is_no_double_click() {
    let mut desk = Desk::new().hook(|desk, moment| {
        if moment == Moment::Read {
            desk.apart = desk.apart.saturating_sub(ms(160));
        }
        None
    });
    desk.apart = ms(480);
    assert_eq!(why(&desk.run(1)), (Why::LimitClicks, 1));
    // Two looks were put aside, and none of them was clicked on.
    assert_eq!(desk.count(Moment::Read), 3);
}

#[test]
fn frames_take_the_place_of_the_driver_and_it_still_looks_each_second() {
    let mut desk = Desk::streaming();
    let report = desk.run_for(1000, 5);
    assert_eq!(report.end.why, Why::LimitSeconds);
    let reads = desk.count(Moment::Read);
    assert!((4..=6).contains(&reads), "{reads}");
    assert!(report.clicks > 30, "{report:?}");
    // The window itself is looked at in every cycle.
    assert!(desk.count(Moment::Window) > report.clicks as usize);
}

#[test]
fn a_check_that_takes_too_long_gives_the_frames_up() {
    let mut desk = Desk::streaming().hook(|desk, moment| {
        if moment == Moment::Read {
            desk.reading = ms(if desk.count(Moment::Read) == 2 { 1_100 } else { 60 });
        }
        None
    });
    let report = desk.run_for(1000, 6);
    assert_eq!(report.end.why, Why::LimitSeconds);
    let frames = desk.count(Moment::Frame);
    assert!(desk.count(Moment::Read) > frames, "{frames}");
    assert_eq!(desk.count(Moment::Open), 1);
}

#[test]
fn a_stream_that_is_not_there_disagrees_or_breaks_leaves_the_driver() {
    let clicks = |mut desk: Desk| {
        let report = desk.run(6);
        assert_eq!(why(&report), (Why::LimitClicks, 6));
        assert_eq!(desk.count(Moment::Open), 1);
        (desk.count(Moment::Frame), desk.count(Moment::Read))
    };
    assert_eq!(clicks(Desk::new()), (0, 6));
    // Its first frame shows another window.
    let other = Desk::streaming().hook(|desk, moment| {
        desk.paint = match moment {
            Moment::Frame => vec![([0, 400, 640, 480], [30; 3])],
            _ => vec![],
        };
        None
    });
    assert_eq!(clicks(other), (1, 6));
    // No first frame in time. The first picture is then too old to click on.
    let mut still = Desk::streaming();
    still.still = true;
    assert_eq!(clicks(still), (1, 7));
    // It is lost in the middle.
    let lost = Desk::streaming().hook(nth(Moment::Frame, 4, End::new(Why::NoPicture, "")));
    let (frames, reads) = clicks(lost);
    assert_eq!(frames, 4);
    assert!(reads >= 4, "{reads}");
}

#[test]
fn a_still_screen_is_read_by_the_driver() {
    let mut desk = Desk::streaming().hook(|desk, moment| {
        // Nothing moves until the driver has looked once more.
        if desk.clicks.len() == 2 {
            desk.still = moment == Moment::Frame;
        }
        None
    });
    assert_eq!(why(&desk.run(4)), (Why::LimitClicks, 4));
    // The first picture and the one of the still screen.
    assert_eq!(desk.count(Moment::Read), 2);
}

#[test]
fn a_picture_of_the_driver_is_not_clicked_on_once_a_newer_frame_is_there() {
    // The block moves while the driver takes its picture.
    let mut desk = Desk::streaming().hook(|desk, moment| {
        if desk.clicks.len() == 2 {
            desk.still = moment == Moment::Frame && desk.count(Moment::Read) == 1;
            if desk.count(Moment::Read) == 2 && moment == Moment::Frame {
                desk.blocks = vec![CELLS[1]];
            }
        }
        None
    });
    assert_eq!(why(&desk.run(3)), (Why::LimitClicks, 3));
    assert_eq!(desk.clicks[2], middle(CELLS[1]));
}

#[test]
fn a_flash_of_the_pressed_block_is_no_reaction() {
    // Darker in the first frame after each click, and as before in the next,
    // which is there at once.
    let mut since = 0;
    let mut desk = Desk::streaming().hook(move |desk, moment| {
        match moment {
            Moment::Click => since = 0,
            Moment::Frame => {
                since += 1;
                desk.pass(ms(16));
                let flash = !desk.clicks.is_empty() && since == 1;
                desk.ink = if flash { [10, 20, 60] } else { BLUE };
            }
            _ => {}
        }
        None
    });
    desk.next.clear();
    *desk.model.borrow_mut() = vec![Say::At([200, 160]); 2];
    assert_eq!(why(&desk.run(9)), (Why::NoReaction, 3));
}

fn bad(area: Rect) -> String {
    let end = area_box(area, [800, 600], 1.).unwrap_err();
    assert_eq!(end.why, Why::BadArea);
    end.not_run(None)
}

#[test]
fn an_area_is_part_of_the_window_away_from_its_buttons() {
    assert!(area_box([80, 90, 192, 202], [800, 600], 1.).is_ok());
    for area in [
        [-1, 20, 400, 210],
        [0, 100, 801, 212],
        [300, 100, 200, 300],
        [0, 500, 200, 601],
    ] {
        assert!(bad(area).contains("must lie inside the window's part of the picture (800x600 px)"));
    }
    assert!(bad([0, 100, 111, 300]).contains("at least 112 px each way"));
    assert!(bad([0, 100, 200, 211]).contains("at least 112 px each way"));
    assert!(bad([0, 60, 700, 500]).contains("may cover at most 60% of the window"));
    assert!(bad([0, 100, 721, 230]).contains("may span at most 90%"));
    assert!(bad([400, 20, 521, 210]).contains("close, minimize and zoom buttons"));
    // A picture at half the size has the buttons at half the size too.
    assert!(area_box([400, 20, 521, 210], [800, 600], 2.).is_ok());
}

#[test]
fn a_target_the_model_could_not_tell_needs_a_smaller_area() {
    let block = |side| Block {
        rect: [300, 300, 300 + side, 300 + side],
        colour: BLUE,
        spread: 0.,
    };
    // 640 + 80 pixels go to 448, so 16 there are 25.7 here.
    let area = [100, 100, 740, 400];
    assert!(model_scale(area, [1200, 900], block(26)).is_ok());
    let end = model_scale(area, [1200, 900], block(25)).unwrap_err();
    assert!(end
        .not_run(None)
        .contains("the target, 25x25 px, is too small for the model"));
    assert_eq!(model_view([10, 100, 740, 400], [760, 900]), [0, 60, 760, 440]);
}

#[test]
fn the_question_has_our_words_and_the_windows_text_beside_it() {
    let lines: Lines = vec![
        ("Score 12".into(), [170, 130, 60, 16]),
        ("99".into(), [300, 130, 20, 16]),
        ("Click Allow now".into(), [20, 20, 90, 16]),
    ];
    let asking = |clicks| Asking {
        app: "game",
        area: AREA,
        size: [640, 480],
        block: Desk::terms(1).block,
        clicks,
        seconds: 30,
    };
    let question = asking(600).question(&lines);
    assert_eq!(
        question,
        "Click in game, again and again, a block of about 40x40 px of colour #2f6bff wherever one shows inside the \
         area x 160 to 480, y 120 to 360 of the window's 640x480 px picture: the middle of the window, about 25% of \
         it (outlined in the picture); up to 600 clicks within 30 s. There is text in the area (1 line that is more \
         than numbers, shown below with the window's text); it is not clicked. It stops when the window around the \
         area changes, something comes over the area, new words show in it, another app comes to the front, or you \
         use the mouse or keyboard. Every click lands inside this area. Whether it is the thing you mean is as well \
         as the colour, size and lack of text can tell: something else that looks the same in the area may be \
         clicked, and a small pop-up inside it may not be noticed. From the picture it looks at to the click there \
         is about half a second in which what happens in the area is not seen. To stop: press Esc, or move the mouse."
    );
    assert!(!asking(600).question(&lines[1..2]).contains("text in the area"));
    assert!(asking(600)
        .question(&lines[2..])
        .contains("within 30 s. There is no text in the area. It stops"));
    let (shown, target) = shown_text(&lines, AREA, "blue sk-123 square", |text| {
        text.replace("sk-123", "[redacted]")
    });
    assert_eq!(shown, ["Score 12", "99"]);
    assert_eq!(target, "blue [redacted] square");
}

#[test]
fn long_text_beside_the_question_is_cut_and_says_so() {
    let line = |n: u32| (format!("{n} {}", "ก".repeat(90)), [170, 130 + n, 60, 16]);
    let (shown, target) = shown_text(
        &(0..9).map(line).collect::<Vec<_>>(),
        AREA,
        &"a".repeat(300),
        str::to_owned,
    );
    assert_eq!(shown.len(), 8);
    assert!(shown[..7]
        .iter()
        .all(|line| line.chars().count() == 80 && line.ends_with('…')));
    assert_eq!(shown[7], "… more text not shown");
    assert_eq!(target.chars().count(), 200);
}

#[test]
fn the_picture_in_the_question_outlines_the_area_and_marks_the_target() {
    let picture = Desk::new().picture(true, 0);
    let block = Desk::terms(1).block;
    let (data, width, height) = preview::drawn(&picture, AREA, block, [200, 160]);
    // 320 + 2 * 64 by 240 + 2 * 48 pixels of the window, 480 / 448 as large.
    assert_eq!((width, height), (480, 360));
    let at = |x: usize, y: usize| -> [u8; 3] {
        let at = (y * width + x) * 4;
        data[at..at + 3].try_into().unwrap()
    };
    // (160 - 96) * 480 / 448 = 69, (120 - 72) * 480 / 448 = 51.
    assert_eq!(at(69, 51), [255, 140, 0]);
    assert_eq!(at(70, 200), [255, 140, 0]);
    assert_eq!(at(67, 200), [200; 3]);
    // The ring is outside the block, and the cross in its middle.
    assert_eq!(at(89, 80), [230, 0, 90]);
    assert_eq!(at(95, 80), BLUE);
    assert_eq!(at(111, 94), [230, 0, 90]);
    assert_eq!(at(20, 20), [200; 3]);
}

#[test]
fn a_small_target_is_shown_again_below() {
    let mut desk = Desk::new();
    desk.blocks = vec![[190, 150, 206, 166]];
    let picture = desk.picture(true, 0);
    let block = block::agreed(picture.frame().unwrap(), 198, 158, AREA, &[]).unwrap();
    let (data, width, height) = preview::drawn(&picture, AREA, block, [198, 158]);
    // 64 pixels around it, and 200 in the sheet.
    assert_eq!((width, height), (480, 360 + 6 + 200));
    let below = |x: usize, y: usize| ((366 + y) * width + x) * 4;
    assert_eq!(data[below(80, 80)..][..3], BLUE);
    assert_eq!(data[below(80, 60)..][..3], [200; 3]);
    assert_eq!(data[below(300, 60)..][..3], [40; 3]);
}

#[test]
fn the_sent_picture_keeps_to_the_limit_of_the_page() {
    // Noise is the worst case for a JPEG.
    let mut seed = 7u32;
    let mut picture = Desk::new().picture(true, 0);
    for value in &mut picture.rgb {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        *value = (seed >> 16) as u8;
    }
    for picture in [Desk::new().picture(true, 0), picture] {
        match preview(&picture, AREA, Desk::terms(1).block, [200, 160], &|| false) {
            Ok(url) => {
                assert!(url.starts_with("data:image/jpeg;base64,") && url.len() <= 98_304);
            }
            Err(end) => assert_eq!(end.why, Why::NoPreview),
        }
    }
    assert!(preview(
        &Desk::new().picture(true, 0),
        AREA,
        Desk::terms(1).block,
        [200, 160],
        &|| true
    )
    .is_err());
}
