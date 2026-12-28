//! The two ends of the link between a task and a conversation. The voice here
//! is a list of notes. No engine, microphone or model.
use super::*;

const APP: &str = "Notes";

/// The notes in short, so that a failed test prints no words of a task.
fn short(note: &TaskNote) -> String {
    match note {
        TaskNote::Worker(_) => "worker".into(),
        TaskNote::Begun { task, request } => format!("begun {task} {}", request.len()),
        TaskNote::Asked { task, id, words } => format!("asked {task} {id} {}", words.is_some()),
        TaskNote::Answered { task, id, allow } => format!("answered {task} {id} {allow}"),
        TaskNote::Steered { task, text, taken } => format!("steered {task} {} {taken}", text.len()),
        TaskNote::Resumed { task } => format!("resumed {task}"),
        TaskNote::Ended { task, done } => format!("ended {task} {}", done.is_some()),
        TaskNote::NotTaken { task } => format!("not_taken {task}"),
    }
}

struct Voice {
    notes: mpsc::Receiver<TaskNote>,
    feed: VoiceFeed,
}

fn voice(room: usize) -> Voice {
    let (tx, notes) = mpsc::sync_channel(room);
    let feed = VoiceFeed {
        send: Arc::new(move |note| tx.try_send(note).is_ok()),
        ready: Arc::new(AtomicBool::new(true)),
        answers: true,
        words: true,
    };
    Voice { notes, feed }
}

impl Voice {
    fn worker(&self) -> TaskControl {
        match self.notes.try_recv() {
            Ok(TaskNote::Worker(control)) => control,
            _ => panic!("expected the worker first"),
        }
    }

    fn heard(&self) -> Vec<String> {
        self.notes.try_iter().map(|note| short(&note)).collect()
    }
}

fn talking() -> (Fixture, Voice, TaskControl) {
    let (host, task) = Fixture::new();
    let voice = voice(16);
    host.attach(voice.feed.clone());
    let control = voice.worker();
    (task, voice, control)
}

#[test]
fn a_task_waits_for_voice_and_a_question_with_it() {
    let (task, voice, control) = talking();
    task.begin("one", "Open Notes", true, true);
    assert_eq!(voice.heard(), ["begun one 10"]);
    assert!(control.running() && !task.free() && !task.ask("q", QuestionKind::Share, Some("Send?")));
    assert!(voice.heard().is_empty(), "a question that was not asked is no news");
    assert!(control.open_gate() && task.free() && !control.open_gate());
    assert!(task.ask("q", QuestionKind::Share, Some("Send?")));
    assert_eq!(voice.heard(), ["asked one q true"]);
    assert!(task.answer("q", true));
    assert_eq!(voice.heard(), ["answered one q true"]);
}

#[test]
fn nobody_waits_for_a_conversation_that_does_not_read_yet() {
    for feed in [None, Some(false)] {
        let (host, task) = Fixture::new();
        let voice = voice(16);
        if let Some(ready) = feed {
            voice.feed.ready.store(ready, Ordering::Release);
            host.attach(voice.feed.clone());
            voice.worker();
        }
        task.begin("one", "Open Notes", true, true);
        assert!(task.free() && !task.gate_over());
        assert!(task.ask("q", QuestionKind::Share, None) && task.answer("q", true));
        assert!(voice.heard().is_empty());
    }
}

#[test]
fn a_pause_or_a_stop_said_at_the_start_comes_before_any_question() {
    let (task, _voice, control) = talking();
    task.begin("one", "Open Notes", true, true);
    assert!(control.pause(Holder::Voice) && control.open_gate());
    assert!(!task.free() && control.paused(), "the pause outlives the gate");
    assert!(control.resume(Holder::Voice, Instant::now()) && task.free());
    for taken_back in [false, true] {
        task.begin("two", "", true, true);
        assert!(if taken_back { control.withdraw() } else { control.stop() });
        assert_eq!(task.stopped("two"), Some(taken_back));
        assert!(!task.free() && !control.running());
        assert_eq!(
            control.task().as_deref(),
            Some("two"),
            "it counts until the session let go"
        );
        task.end();
        assert_eq!(control.task(), None);
    }
}

#[test]
fn a_silent_voice_leaves_a_pause_and_never_a_start() {
    let (task, voice, control) = talking();
    task.begin("one", "Open Notes", true, true);
    assert!(!task.controls.gate_over(Instant::now()) && !task.free());
    assert!(task.gate_over() && !task.gate_over());
    assert_eq!(control.held().unwrap().0, Holder::Button);
    // The late answer neither starts it nor plays the Resume button.
    assert!(!control.open_gate() && !control.resume(Holder::Voice, Instant::now()) && !task.free());
    voice.heard();
    task.resume();
    assert!(task.free());
    assert_eq!(voice.heard(), ["resumed one"]);
    assert!(control.stop(), "but a late stop still counts");
}

#[test]
fn a_full_or_dead_conversation_is_not_waited_for() {
    let (host, task) = Fixture::new();
    let one = voice(1);
    host.attach(one.feed.clone());
    task.begin("one", "Open Notes", true, true);
    let now = Instant::now();
    assert!(!task.free() && task.controls.gate_over(now) && !task.free());
    // One that is gone at once is never attached.
    let gone = voice(1);
    drop(gone.notes);
    host.attach(gone.feed);
    task.begin("two", "Open Notes", true, true);
    assert!(task.free());
}

#[test]
fn a_conversation_that_ends_cleanly_opens_the_gate_and_keeps_its_pause() {
    for (clean, paused) in [(true, false), (true, true), (false, false), (false, true)] {
        let (task, voice, control) = talking();
        task.begin("one", "Open Notes", true, true);
        if paused {
            assert!(control.pause(Holder::Voice));
        }
        control.let_go(clean);
        voice.heard();
        let holder = task.controls.standing("one").holder;
        assert_eq!(
            holder,
            match (clean, paused) {
                (_, true) => Some(Holder::Voice),
                (true, false) => None,
                (false, false) => Some(Holder::Button),
            }
        );
        assert!(task.controls.gate().is_none());
        // Nothing reaches it, and it reaches nothing.
        task.step(1, "Reading");
        assert!(!control.resume(Holder::Voice, Instant::now()) && !control.stop() && !control.soft_hold());
        assert!(control.task().is_none() && control.progress().is_none() && voice.heard().is_empty());
        task.resume();
        assert!(task.free(), "the button always ends it");
    }
}

#[test]
fn a_conversation_that_dies_while_the_person_speaks_leaves_a_pause_for_the_button() {
    let (task, _voice, control) = talking();
    task.begin("one", "Open Notes", true, true);
    control.open_gate();
    let work = task.controls.token().clone();
    assert!(control.soft_hold());
    control.let_go(false);
    assert_eq!(task.controls.standing("one").holder, Some(Holder::Button));
    assert!(work.load(Ordering::Acquire));
    // A task that nobody held goes on.
    let (task, _voice, control) = talking();
    task.begin("one", "Open Notes", true, true);
    control.open_gate();
    control.let_go(false);
    assert!(task.free());
}

#[test]
fn the_control_of_an_earlier_conversation_does_nothing() {
    let (host, task) = Fixture::new();
    let (old, new) = (voice(16), voice(16));
    host.attach(old.feed.clone());
    let late = old.worker();
    task.begin("one", "Open Notes", true, true);
    // It never let go, so the task it kept waiting is paused.
    host.attach(new.feed.clone());
    let control = new.worker();
    assert_eq!(control.held().unwrap().0, Holder::Button);
    task.begin("two", "Open Notes", true, true);
    late.let_go(true);
    late.mute();
    assert!(!late.open_gate() && !late.stop() && !late.pause(Holder::Voice) && late.held().is_none());
    assert!(!task.free() && control.open_gate());
    assert_eq!(new.heard(), ["begun two 10"]);
    assert_eq!(old.heard(), ["begun one 10"]);
}

#[test]
fn words_and_pictures_stay_in_a_private_or_scoped_task() {
    for leaves in [true, false] {
        let (task, _voice, control) = talking();
        assert!(control.progress().is_none(), "no task");
        task.begin("one", "Open Notes", leaves, true);
        control.open_gate();
        assert_eq!(control.may_leave(), leaves);
        assert_eq!(control.progress(), leaves.then_some(None));
        task.step(3, &"é".repeat(TITLE + 1));
        assert_eq!(control.progress(), leaves.then(|| Some((3, "é".repeat(TITLE)))));
        task.show(APP, "AAAA");
        assert_eq!(control.shot().is_some(), leaves);
        assert_eq!(task.controls.wants_shot(), leaves);
        if leaves {
            assert_eq!(
                (control.shot().unwrap().app(), control.shot().unwrap().png()),
                (APP, "AAAA")
            );
        }
        task.close_words();
        assert!(control.shot().is_none() && !control.may_leave() && control.progress().is_none());
        // The next task starts with nothing of this one.
        task.begin("two", "Open Mail", true, true);
        assert!(control.shot().is_none() && control.progress() == Some(None));
    }
}

#[test]
fn a_muted_conversation_learns_nothing_but_can_still_hold_and_stop() {
    let (host, task) = Fixture::new();
    let voice = voice(16);
    host.attach(voice.feed.clone());
    let control = voice.worker();
    task.begin("one", "Open Notes", true, true);
    control.open_gate();
    task.step(1, "Reading");
    task.show(APP, "AAAA");
    assert!(task.ask("q", QuestionKind::Input, Some("Click?")));
    voice.heard();
    host.mute();
    assert!(control.shot().is_none() && control.progress().is_none() && !control.may_leave());
    assert_eq!(control.open_question().unwrap().text, None);
    task.show(APP, "AAAA");
    assert!(control.shot().is_none() && !task.controls.wants_shot());
    task.steered("Use B", true);
    task.ask("r", QuestionKind::Input, Some("Click?"));
    assert_eq!(
        voice.heard(),
        ["steered one 0 true", "answered one q false", "asked one r false"]
    );
    assert!(
        control.soft_hold(),
        "it may no longer answer, so speaking holds the task"
    );
    assert!(control.stop());
}

#[test]
fn every_question_ends_with_exactly_one_answer() {
    let (task, voice, control) = talking();
    task.begin("one", "Open Notes", true, true);
    control.open_gate();
    voice.heard();
    // An answer, a pause, a change of the question and the end of the task.
    task.ask("a", QuestionKind::Read, None);
    task.answer("a", false);
    task.ask("b", QuestionKind::Read, None);
    task.hold(Holder::Button);
    task.resume();
    task.ask("c", QuestionKind::Read, None);
    task.follow(Some("one"), None, false, false);
    task.ask("d", QuestionKind::Read, None);
    task.end();
    assert_eq!(
        voice.heard(),
        [
            "asked one a false",
            "answered one a false",
            "asked one b false",
            "answered one b false",
            "resumed one",
            "asked one c false",
            "answered one c false",
            "asked one d false",
            "answered one d false",
        ]
    );
}

#[test]
fn a_yes_that_fell_into_a_hold_is_told_as_a_no() {
    let (host, task) = Fixture::new();
    let mut voice = voice(16);
    voice.feed.answers = false;
    host.attach(voice.feed.clone());
    let control = voice.worker();
    task.begin("one", "Open Notes", true, true);
    control.open_gate();
    task.ask("q", QuestionKind::Input, None);
    assert!(control.soft_hold() && !task.answer("q", true));
    assert_eq!(voice.heard().last().unwrap(), "answered one q false");
}

#[test]
fn a_closed_worker_keeps_no_conversation_and_answers_nothing() {
    let (host, task) = Fixture::new();
    let voice = voice(16);
    host.attach(voice.feed.clone());
    let control = voice.worker();
    let Voice { notes, feed } = voice;
    task.begin("one", "Open Notes", true, true);
    task.close();
    drop(feed);
    assert_eq!(notes.try_iter().count(), 1, "only the start");
    assert!(matches!(notes.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
    for control in [&control, &host] {
        assert!(control.task().is_none() && control.held().is_none() && !control.running());
        assert!(!control.open_gate() && !control.steerable() && !control.may_leave());
        control.let_go(false);
        control.mute();
    }
}

#[test]
fn only_a_running_planner_task_takes_a_change() {
    let (task, _voice, control) = talking();
    assert!(!control.steerable());
    task.begin("one", "Open Notes", true, false);
    assert!(!control.steerable(), "nobody reads it in a driven task");
    task.begin("two", "Open Notes", true, true);
    assert!(control.steerable());
    control.stop();
    assert!(!control.steerable());
}

#[test]
fn a_hold_of_speaking_never_outlives_its_conversation() {
    // Also when the conversation that lets go is not the one that held it, and has nothing to say about the task.
    let (task, _voice, control) = talking();
    task.begin("one", "Open Notes", true, true);
    control.open_gate();
    let work = task.controls.token().clone();
    assert!(control.soft_hold());
    control.let_go(true);
    assert_eq!(task.controls.standing("one").holder, Some(Holder::Button));
    assert!(work.load(Ordering::Acquire));
    task.resume();
    assert!(task.free());
}

/// Does something when the last conversation's feed is gone.
struct Goodbye(Mutex<Option<Box<dyn FnOnce() + Send>>>);

impl Drop for Goodbye {
    fn drop(&mut self) {
        if let Some(then) = self.0.get_mut().unwrap().take() {
            then();
        }
    }
}

#[test]
fn a_conversation_that_lets_go_decides_nothing_for_the_next_one() {
    for clean in [true, false] {
        let (host, task) = Fixture::new();
        let (old, new) = (voice(16), voice(16));
        // The next conversation comes, and its task begins, as soon as the seat is free.
        let (next, record) = (host.clone(), task.controls.clone());
        let feed = new.feed.clone();
        let goodbye = Goodbye(Mutex::new(Some(Box::new(move || {
            next.attach(feed);
            record.begin("two", "Open Mail", true, true);
        }))));
        let send = old.feed.send.clone();
        host.attach(VoiceFeed {
            send: Arc::new(move |note| {
                let _kept = &goodbye;
                send(note)
            }),
            ..old.feed.clone()
        });
        let control = old.worker();
        control.let_go(clean);
        let next = new.worker();
        assert_eq!(new.heard(), ["begun two 9"]);
        assert!(
            !task.free() && next.holder().is_none(),
            "{clean}: it waits for the new one"
        );
        assert!(next.open_gate() && task.free());
    }
}

#[test]
fn a_control_for_one_task_does_nothing_to_the_next() {
    let (task, _voice, control) = talking();
    task.begin("one", "Open Notes", true, true);
    let one = control.at("one").unwrap();
    assert!(control.at("two").is_none());
    task.begin("two", "Open Mail", true, true);
    assert!(!one.open_gate() && !one.stop() && !one.withdraw() && !one.running());
    assert!(!task.free() && control.at("two").unwrap().open_gate());
    assert!(task.free());
}
