//! The cases of bridge/tests/test_arbiter.py, then the handle a voice worker
//! will hold. The voice here is a test. No microphone, model or window.
use super::*;

fn started() -> Arbiter {
    let mut arbiter = Arbiter::default();
    arbiter.begin();
    arbiter
}

fn after(moment: Instant, ms: u64) -> Instant {
    moment + Duration::from_millis(ms)
}

#[test]
fn the_table_of_holders_and_who_may_replace_or_release_them() {
    use Holder::{Button, Hands, Voice, VoiceSoft};
    let at = Instant::now();
    let (before, later) = (at, after(at, 20));
    let touched = after(at, 10);
    // holder, the pauses that take it over, and what a sentence begun before
    // or after it releases. Resume releases every one of them.
    for (holder, taken_by, old_words, new_words) in [
        (VoiceSoft, vec![Voice, Button, Hands], true, true),
        (Voice, vec![Button, Hands], true, true),
        (Button, vec![], false, false),
        (Hands, vec![], false, true),
    ] {
        for next in [VoiceSoft, Voice, Button, Hands] {
            let mut arbiter = started();
            assert!(arbiter.pause(holder, false, touched));
            let epoch = arbiter.epoch;
            let takes = taken_by.contains(&next);
            assert_eq!(arbiter.pause(next, false, touched), takes, "{holder:?} then {next:?}");
            assert_eq!(arbiter.hold.unwrap().by, if takes { next } else { holder });
            assert_eq!(arbiter.epoch, epoch + u64::from(takes));
            assert!(!arbiter.free());
        }
        for (words, released) in [(before, old_words), (later, new_words)] {
            let mut arbiter = started();
            arbiter.pause(holder, false, touched);
            assert_eq!(arbiter.resume(Release::Sentence(words)), released, "{holder:?}");
            assert_eq!(arbiter.free(), released);
        }
        let mut arbiter = started();
        arbiter.pause(holder, false, touched);
        assert!(arbiter.resume(Release::Button) && arbiter.free());
        assert!(!arbiter.resume(Release::Button), "nothing is left to resume");
    }
}

#[test]
fn a_new_run_is_free_and_a_second_pause_changes_nothing() {
    let mut arbiter = started();
    assert!(arbiter.free() && !arbiter.resume(Release::Button));
    assert!(arbiter.pause(Holder::Button, false, Instant::now()));
    for by in [Holder::Button, Holder::Hands, Holder::Voice, Holder::VoiceSoft] {
        assert!(!arbiter.pause(by, false, Instant::now()));
    }
    arbiter.begin();
    assert!(arbiter.free(), "a new run does not inherit a pause");
}

#[test]
fn nothing_happens_when_no_run_is_going() {
    let mut arbiter = Arbiter::default();
    for by in [Holder::Button, Holder::Hands, Holder::Voice, Holder::VoiceSoft] {
        assert!(!arbiter.pause(by, false, Instant::now()));
    }
    assert!(!arbiter.resume(Release::Button) && !arbiter.let_go_of_speaking());
}

#[test]
fn input_during_a_question_answers_it_but_the_button_still_pauses() {
    let mut arbiter = started();
    assert!(!arbiter.pause(Holder::Hands, true, Instant::now()) && arbiter.free());
    assert!(arbiter.pause(Holder::Button, true, Instant::now()));
}

#[test]
fn a_stop_is_final_until_the_next_run() {
    let mut arbiter = started();
    arbiter.pause(Holder::VoiceSoft, false, Instant::now());
    arbiter.stop();
    assert!(!arbiter.free());
    assert!(!arbiter.pause(Holder::Button, false, Instant::now()));
    assert!(!arbiter.resume(Release::Button) && !arbiter.let_go_of_speaking());
    arbiter.begin();
    assert!(arbiter.free());
}

#[test]
fn each_full_hold_moves_the_epoch_on_and_the_hold_of_speaking_does_not() {
    let mut arbiter = started();
    arbiter.pause(Holder::Button, false, Instant::now());
    arbiter.resume(Release::Button);
    assert_eq!(arbiter.epoch, 1);
    arbiter.pause(Holder::VoiceSoft, false, Instant::now());
    assert!(arbiter.let_go_of_speaking() && arbiter.free());
    assert_eq!(arbiter.epoch, 1);
    arbiter.pause(Holder::VoiceSoft, false, Instant::now());
    arbiter.pause(Holder::Voice, false, Instant::now());
    assert_eq!(arbiter.epoch, 2, "a decided pause counts");
    assert!(!arbiter.let_go_of_speaking());
    arbiter.stop();
    assert_eq!(arbiter.epoch, 3);
}

fn worker() -> (Arc<Controls>, TaskControl, mpsc::Receiver<Message>) {
    let controls = Arc::new(Controls::default());
    let (tx, rx) = mpsc::sync_channel(4);
    controls.connect(tx);
    controls.sync(Some("one"), None, false, false);
    (controls.clone(), TaskControl::new(controls), rx)
}

#[test]
fn only_a_full_pause_or_a_stop_cuts_the_work_under_way() {
    let (controls, voice, rx) = worker();
    let work = controls.token().clone();
    assert!(
        voice.soft_hold() && voice.soft_hold(),
        "a second sentence keeps the hold"
    );
    assert!(!voice.paused() && voice.holder() == Some(Holder::VoiceSoft));
    assert!(!work.load(Ordering::Acquire) && Arc::ptr_eq(&work, &controls.token()));
    assert!(rx.recv().unwrap().command.get("dir").is_none());
    assert!(matches!(controls.next_request(), Some(Request::Follow { .. })));
    assert!(rx.try_recv().is_err(), "nothing changed the second time");
    assert!(voice.pause(Holder::Voice) && voice.paused());
    assert!(work.load(Ordering::Acquire));
    let wake = rx.recv().unwrap();
    assert!(!wake.cancelled.load(Ordering::Acquire));
    assert!(Arc::ptr_eq(&wake.cancelled, &controls.token()));
    assert!(!voice.release_soft_hold(), "a decided pause is not let go");
    assert!(voice.resume(Holder::Voice, Instant::now()) && controls.free());
    assert!(voice.stop() && !voice.stop() && !voice.running());
    assert!(wake.cancelled.load(Ordering::Acquire));
}

#[test]
fn voice_never_plays_the_resume_button_or_skips_a_notice() {
    let (controls, voice, _rx) = worker();
    controls.hold(Holder::Button);
    for by in [Holder::Voice, Holder::Button, Holder::Hands] {
        assert!(!voice.resume(by, after(Instant::now(), 5)));
    }
    assert!(controls.resume() == 1 && controls.free());
    assert!(voice.pause(Holder::Voice));
    controls.sync(Some("one"), None, true, true);
    assert!(
        !voice.resume(Holder::Voice, Instant::now()),
        "a notice waits to be read"
    );
    controls.sync(Some("one"), None, true, false);
    assert!(voice.resume(Holder::Voice, Instant::now()));
}

#[test]
fn a_question_and_a_sentence_never_both_start_first() {
    let (controls, voice, _rx) = worker();
    voice.may_answer(true);
    assert!(controls.ask("q", QuestionKind::Input, Some("Click Delete?")));
    let asked = voice.open_question().unwrap();
    assert_eq!(
        (asked.id.as_str(), asked.kind, asked.text),
        ("q", QuestionKind::Input, None)
    );
    assert!(!voice.soft_hold(), "voice may answer the question that waits");
    voice.may_hear_questions(true);
    assert_eq!(voice.open_question().unwrap().text.as_deref(), Some("Click Delete?"));
    assert!(controls.answered("q", true) && voice.open_question().is_none());
    assert!(voice.soft_hold());
    assert!(!controls.ask("r", QuestionKind::Read, None));
    assert!(voice.release_soft_hold());
    assert!(controls.ask("s", QuestionKind::Share, None));
    assert_eq!(
        voice.open_question().unwrap().text,
        None,
        "never the words of a private question"
    );
    // Without the switch to answer, speaking voids a yes given meanwhile.
    voice.may_answer(false);
    assert!(voice.soft_hold() && !controls.answered("q", true));
}

#[test]
fn the_session_decides_whether_a_task_is_paused() {
    let (controls, voice, _rx) = worker();
    controls.sync(Some("one"), None, true, false);
    assert_eq!(
        voice.holder(),
        Some(Holder::Button),
        "a pause of its own is not voice's to end"
    );
    controls.resume();
    voice.pause(Holder::Voice);
    voice.resume(Holder::Voice, Instant::now());
    controls.sync(Some("one"), None, true, false);
    assert!(controls.free(), "the resume is still on its way");
    while controls.next_request().is_some() {}
    controls.sync(Some("one"), None, true, false);
    assert_eq!(voice.holder(), Some(Holder::Button));
}

#[test]
fn a_finished_task_answers_for_nothing() {
    let (controls, voice, _rx) = worker();
    controls.ask("q", QuestionKind::Read, None);
    controls.sync(None, None, false, false);
    assert!(voice.open_question().is_none() && !voice.running());
    assert!(!voice.soft_hold() && !voice.pause(Holder::Voice) && !voice.stop() && !voice.withdraw());
    assert!(voice.send_change("Use B").is_none());
    controls.sync(Some("two"), None, false, false);
    assert!(voice.running() && voice.open_question().is_none());
}

#[test]
fn a_control_cannot_keep_a_closed_worker_alive() {
    let (controls, voice, rx) = worker();
    let work = controls.token().clone();
    controls.close();
    assert!(work.load(Ordering::Acquire));
    assert!(matches!(rx.recv(), Err(mpsc::RecvError)));
    assert!(!voice.soft_hold() && !voice.pause(Holder::Voice) && !voice.stop());
}

#[test]
fn a_full_mailbox_loses_no_hold() {
    let (controls, voice, rx) = worker();
    for _ in 0..QUEUE {
        voice.soft_hold();
        voice.release_soft_hold();
    }
    assert!(voice.pause(Holder::Voice) && controls.standing("one").holder == Some(Holder::Voice));
    assert_eq!(rx.try_iter().count(), 4);
    assert!(voice.stop() || !controls.free());
}

#[test]
fn a_change_carries_its_words_once_and_waits_a_bounded_time() {
    let (controls, voice, _rx) = worker();
    assert!(voice.send_change("  ").is_none() && voice.send_change(&"a".repeat(4097)).is_none());
    let answer = voice.send_change(" Use B ").unwrap();
    let Some(Request::Steer { task, text, taken }) = controls.next_request() else {
        panic!("expected the change")
    };
    assert_eq!((task.as_str(), text.as_str()), ("one", "Use B"));
    taken.send(true).unwrap();
    assert!(answer.recv().unwrap());
    let start = Instant::now();
    controls.close();
    assert!(!voice.steer("Too late") && start.elapsed() < STEER_WAIT);
}

#[test]
fn a_worker_follows_its_voice_and_ends_without_it() {
    use crate::backend::AgentBackend as _;
    let (seen, events) = mpsc::channel();
    let (gone, ended) = mpsc::channel();
    let launch = crate::backend::Invocation {
        program: Default::default(),
        cwd: "absent".into(),
        args: vec!["--native-agent".into(), "--fake".into()],
        env: vec![],
    };
    let mut worker = super::super::Backend::start(
        &launch,
        move |line| {
            let event: serde_json::Value = serde_json::from_str(&line).unwrap();
            let _ = seen.send(event["type"].as_str().unwrap_or_default().to_owned());
        },
        move || {
            let _ = gone.send(());
        },
    )
    .unwrap();
    let next = || events.recv_timeout(Duration::from_secs(5)).unwrap();
    let voice = worker.control();
    assert!(!voice.soft_hold() && !voice.stop(), "no task yet");
    let drive = r#"{"dir":"command","type":"drive","task":"one","mode":"act","text":"demo"}"#;
    worker.send(drive).unwrap();
    assert_eq!(next(), "thinking");
    while !voice.running() {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(voice.soft_hold());
    assert_eq!(next(), "paused");
    assert!(voice.release_soft_hold());
    assert_eq!(next(), "resumed");
    assert!(voice.stop());
    assert_eq!(next(), "stopped");
    drop(worker);
    assert!(
        ended.recv_timeout(Duration::from_secs(5)).is_ok(),
        "the handle keeps nothing alive"
    );
    assert!(!voice.soft_hold() && !voice.steer("Use B"));
}
