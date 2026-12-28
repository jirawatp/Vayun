//! `test_voice_screen.py`: a picture goes with a sentence only while its switch is on, asked twice, one at most.

use super::*;

fn jpeg(n: u8) -> Option<Vec<u8>> {
    Some(vec![0xff, 0xd8, n])
}

fn frames(v: &Voice) -> usize {
    v.sent.iter().filter(|s| matches!(s, Send::Frame { .. })).count()
}

/// A task runs, and its window is shared with voice.
fn sharing() -> Voice {
    let mut v = Voice::running();
    v.app.screen = true;
    v
}

/// The host took the last picture it was asked for.
fn taken(v: &mut Voice, picture: Option<Vec<u8>>) {
    let (n, _) = *v.pictures.last().expect("a picture was asked for");
    v.with(|s, w, _| s.picture(w, n, picture));
}

#[test]
fn off_by_default_no_picture_is_even_taken() {
    let mut v = Voice::running();
    v.begin();
    v.go_on(1.0);
    assert!(v.pictures.is_empty() && frames(&v) == 0);
}

#[test]
fn one_picture_goes_with_a_sentence_after_its_first_audio() {
    let mut v = sharing();
    v.begin();
    assert_eq!(v.pictures, [(1, true)]);
    v.go_on(0.8);
    taken(&mut v, jpeg(1));
    taken(&mut v, jpeg(2));
    v.end();
    assert_eq!(frames(&v), 1);
    let at = |wanted: fn(&Send) -> bool| v.sent.iter().position(wanted).unwrap();
    assert!(at(|s| matches!(s, Send::Audio(_))) < at(|s| matches!(s, Send::Frame { .. })));
    assert!(at(|s| matches!(s, Send::Frame { .. })) < at(|s| *s == Send::SpeechEnd));
    let mark = v.marked("live_picture")[0].clone();
    let fields = [
        ("turn", Field::Count(1)),
        ("bytes", Field::Count(3)),
        ("task", Field::Flag(true)),
    ];
    assert_eq!(mark.fields, fields);
}

#[test]
fn a_provider_that_takes_no_picture_is_sent_none() {
    let mut v = Voice::off(
        Limits::default(),
        Profile {
            pictures: false,
            ..able()
        },
    );
    v.turn_on(false);
    v.start("Export this report");
    v.app.screen = true;
    v.utter("");
    assert!(v.pictures.is_empty());
}

#[test]
fn a_picture_that_is_not_ready_goes_with_no_sentence() {
    let mut v = sharing();
    v.utter("");
    assert_eq!(v.count(&Send::SpeechEnd), 1, "the sentence did not wait");
    taken(&mut v, jpeg(1));
    v.begin(); // nor with the next one
    v.go_on(0.8);
    assert_eq!(frames(&v), 0);
    taken(&mut v, None);
    v.end();
    assert_eq!((frames(&v), v.count(&Send::SpeechEnd)), (0, 2));
}

#[test]
fn private_or_a_pause_or_the_tasks_end_after_it_was_taken_keeps_it_here() {
    for change in [
        (|v: &mut Voice| v.app.screen = false) as fn(&mut Voice),
        |v| v.app.held = Held::Other,
        |v| v.touch(),
        |v| v.stop(),
    ] {
        let mut v = sharing();
        v.begin();
        v.go_on(0.8);
        change(&mut v);
        taken(&mut v, jpeg(1));
        v.go_on(0.2);
        v.end();
        assert_eq!(frames(&v), 0);
    }
}

#[test]
fn a_paused_task_shows_nothing() {
    let mut v = sharing();
    v.app.pause();
    v.utter("");
    assert!(v.pictures.is_empty());
}

#[test]
fn the_idle_screen_has_its_own_switch_and_never_goes_as_the_tasks_window() {
    let mut v = Voice::on();
    v.app.screen = true; // the task's switch shows no idle screen
    v.utter("");
    assert!(v.pictures.is_empty());
    v.says([done()]);
    v.app.idle_screen = true;
    v.begin();
    assert_eq!(v.pictures, [(2, false)]);
    v.start("Export this report"); // a task began: the whole screen is not its window
    v.go_on(0.8);
    taken(&mut v, jpeg(1));
    v.end();
    assert_eq!(frames(&v), 0);
}

#[test]
fn a_picture_says_which_switch_it_goes_under() {
    let mut idle = Voice::on();
    idle.app.idle_screen = true;
    for (mut v, whose) in [(idle, false), (sharing(), true)] {
        v.begin();
        v.go_on(0.8);
        taken(&mut v, jpeg(1));
        v.end();
        let sent = v.sent.iter().find_map(|s| match s {
            Send::Frame { task, jpeg } => Some((*task, jpeg.clone())),
            _ => None,
        });
        assert_eq!(sent, jpeg(1).map(|picture| (whose, picture)));
    }
}

#[test]
fn a_command_kept_here_carries_no_picture() {
    let mut v = sharing();
    v.ear.words = "停一下".into();
    v.begin();
    taken(&mut v, jpeg(1));
    v.go_on(0.4);
    v.end();
    assert_eq!(frames(&v), 0);
}

#[test]
fn the_same_picture_is_not_sent_twice_on_one_connection() {
    let mut v = sharing();
    let sentence = |v: &mut Voice, picture| {
        v.begin();
        v.go_on(0.8);
        taken(v, picture);
        v.end();
        v.says([heard("嗯"), ear("ack", "嗯"), done()]);
        frames(v)
    };
    assert_eq!(sentence(&mut v, jpeg(1)), 1);
    assert_eq!(sentence(&mut v, jpeg(1)), 1);
    assert_eq!(sentence(&mut v, jpeg(2)), 2);
    let id = v.conn();
    v.with(|s, w, _| s.link_lost(w, id));
    v.wait(2.0);
    assert_eq!(sentence(&mut v, jpeg(2)), 3, "a new connection has not seen it");
}

#[test]
fn an_empty_or_a_huge_picture_is_not_sent() {
    for picture in [vec![], vec![0; 192 * 1024 + 1]] {
        let mut v = sharing();
        v.begin();
        v.go_on(0.8);
        taken(&mut v, Some(picture));
        v.end();
        assert_eq!(frames(&v), 0);
    }
}
