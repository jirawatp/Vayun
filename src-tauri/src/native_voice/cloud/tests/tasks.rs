//! A conversation that may hold a task, beside the record that a real task is run by. No engine and no page: the tests
//! say what those would.
use super::*;
use crate::native_agent::holds::{Fixture, Holder, QuestionKind, TaskControl, TaskNote};
use crate::picture::{self, Recipe, Source};

const REQUEST: &str = "open the notes";
const ALL: Shares = Shares {
    answers: true,
    task: true,
    idle: true,
    early: false,
};

struct Work {
    rig: Rig,
    task: Fixture,
    /// The task as this process itself sees it.
    view: TaskControl,
}

impl Work {
    fn new(stage: Stage, shares: Shares) -> Self {
        let (view, task) = Fixture::new();
        let mut rig = Rig::sharing(stage, shares);
        view.attach(rig.backend.hub.feed());
        let mut switch: Value = serde_json::from_str(rig.stage.provider().opening(true)).unwrap();
        for (field, on) in [
            ("voice_answers", shares.answers),
            ("voice_screen", shares.task),
            ("voice_screen_idle", shares.idle),
        ] {
            switch[field] = on.into();
        }
        rig.send(switch);
        Self { rig, task, view }
    }

    /// The microphone is open.
    fn listening(stage: Stage, shares: Shares) -> Self {
        let mut work = Self::new(stage, shares);
        work.rig.until(|e| e["type"] == "voice_ready");
        work
    }

    /// A task runs, and the conversation let it begin.
    fn running(stage: Stage, shares: Shares) -> Self {
        let work = Self::listening(stage, shares);
        work.task.begin("t1", REQUEST, true, true);
        eventually("the task was not let go", || work.task.free());
        work
    }

    /// Not the hold of one's own task, but that of what the person says.
    fn is_held(&self, by: Option<Holder>) {
        eventually("another hold", || self.view.holder() == by);
    }

    /// Still so after everything that is on its way came.
    fn stays_held(&mut self, by: Option<Holder>) {
        self.is_held(by);
        self.rig.quiet(Duration::from_millis(150));
        assert_eq!(self.view.holder(), by);
    }

    /// What the engine tells of its task.
    fn note(&self, note: TaskNote) -> bool {
        (self.rig.backend.hub.feed().send)(note)
    }

    fn says(&mut self, word: u8) {
        for marker in [START, word, END] {
            self.rig.send(pcm(marker));
        }
    }

    /// The conversation's thread goes no further while the stage says so.
    fn hangs(&mut self) {
        let Stage { hangs, hung, .. } = self.rig.stage.clone();
        hold(&hangs, true);
        self.rig.send(pcm(HANG));
        eventually("it did not hang", || hung.load(Ordering::Acquire));
    }

    /// The nth sentence, as the model takes it.
    fn asks(&mut self, n: usize, words: &str, mut call: Value) {
        self.says(SPEECH);
        ended(&self.rig, Provider::OpenAi, n);
        written(&self.rig, Provider::OpenAi, n, Some(words));
        call["evidence"] = words.into();
        (call["complete"], call["needs_which"]) = (true.into(), false.into());
        called(&self.rig, Provider::OpenAi, n, &[call]);
    }

    fn intent(&mut self, kind: &str) -> Value {
        self.rig.until(|e| e["type"] == "voice_intent" && e["intent"] == kind)
    }

    fn provider_was_told(&self) -> String {
        let server = self.rig.stage.server.lock().unwrap();
        server.sent.iter().map(Value::to_string).collect()
    }

    fn pictures(&self) -> usize {
        self.provider_was_told().matches("data:image/jpeg;base64,").count()
    }

    fn off(&mut self) {
        self.rig
            .send(json!({"dir": "command", "type": "set_live_voice", "on": false}));
        assert_eq!(self.rig.off()["reason"], "");
    }
}

fn hold(flag: &AtomicBool, on: bool) {
    flag.store(on, Ordering::Release);
}

#[test]
fn a_spoken_stop_pauses_the_task_while_the_connection_hangs() {
    let stage = Stage::default();
    hold(&stage.held, true);
    let mut work = Work::running(stage.clone(), Shares::default());
    work.rig.send(pcm(START));
    work.is_held(Some(Holder::VoiceSoft));
    work.rig.send(pcm(STOP));
    work.is_held(Some(Holder::Voice));
    work.rig.send(pcm(END));
    work.stays_held(Some(Holder::Voice));
    assert_eq!(work.rig.connects(), 1);
    assert!(stage.server.lock().unwrap().sent.is_empty(), "nothing was sent yet");
    hold(&stage.held, false);
}

#[test]
fn a_sentence_the_recognizer_fails_on_is_not_sent_and_leaves_the_task_paused() {
    // It may have been "stop".
    let mut work = Work::running(Stage::default(), Shares::default());
    work.rig.connected();
    work.says(GARBLED);
    work.is_held(Some(Holder::Voice));
    assert_eq!(work.intent("pause")["note"], strings::HELD_NOT_CAUGHT);
    work.stays_held(Some(Holder::Voice));
    assert!(!work.provider_was_told().contains("input_audio_buffer.append"));
}

#[test]
fn other_words_hold_the_task_only_while_they_are_heard() {
    let mut work = Work::running(Stage::default(), Shares::default());
    work.rig.connected();
    work.rig.send(pcm(START));
    work.rig.send(pcm(NOTES_WORDS));
    work.stays_held(Some(Holder::VoiceSoft));
    work.rig.send(pcm(NOISE));
    work.is_held(None);
}

#[test]
fn speech_that_was_none_lets_the_task_go_on_and_the_button_keeps_its_pause() {
    let mut work = Work::running(Stage::default(), Shares::default());
    work.rig.connected();
    work.rig.send(pcm(START));
    work.is_held(Some(Holder::VoiceSoft));
    work.rig.send(pcm(NOISE));
    work.is_held(None);
    assert!(work.task.free());

    work.task.hold(Holder::Button);
    work.says(SPEECH);
    work.stays_held(Some(Holder::Button));
}

#[test]
fn voice_off_in_the_middle_of_a_sentence_frees_the_task_and_is_told_once() {
    let mut work = Work::running(Stage::default(), Shares::default());
    work.rig.connected();
    let rooms = work.rig.backend.rooms.clone();
    for n in 1..=10 {
        work.rig.send(pcm(START));
        work.is_held(Some(Holder::VoiceSoft));
        work.off();
        work.is_held(None);
        work.rig.quiet(Duration::from_millis(20));
        assert_eq!(work.view.holder(), None);
        let offs = work.rig.seen.iter().filter(|e| e["on"] == false).count();
        assert_eq!(offs, n);
        eventually("its room was not given back", || rooms.count() == 0);
        work.rig.send(on());
        work.rig.connected();
    }
}

#[test]
fn a_connection_given_up_with_the_conversation_is_no_lost_one() {
    for opening in [false, true] {
        let stage = Stage::default();
        hold(&stage.held, opening);
        let mut work = Work::running(stage.clone(), Shares::default());
        if !opening {
            work.rig.connected();
        }
        work.says(SPEECH);
        if !opening {
            ended(&work.rig, Provider::OpenAi, 1);
        }
        work.is_held(Some(Holder::VoiceSoft));
        // The switch gives them up before the conversation reads its own end.
        work.rig.backend.live.as_ref().unwrap().cancels.cancel_all();
        hold(&stage.held, false);
        work.rig.quiet(Duration::from_millis(50));
        work.says(LONG);
        work.stays_held(Some(Holder::VoiceSoft));
        work.off();
        work.stays_held(None);
    }
}

#[test]
fn a_device_that_fails_pauses_the_task_before_voice_goes_off() {
    let failed = |more: Value| {
        let mut msg = command("voice_device_failed");
        for (name, value) in more.as_object().unwrap() {
            msg[name] = value.clone();
        }
        msg
    };
    for (msg, reason) in [
        (failed(json!({"denied": true, "reason": "x"})), NO_DEVICE),
        (
            failed(json!({"reason": "The headset is gone."})),
            "Cloud voice stopped: The headset is gone. Check audio devices, then turn Cloud voice on again.",
        ),
        (failed(json!({"reason": " "})), NO_DEVICE),
        (json!({"dir": "command", "type": "voice_pcm", "pcm": "AA=="}), BAD_AUDIO),
        (pcm(BROKEN), strings::INPUT_STOPPED),
    ] {
        let mut work = Work::running(Stage::default(), Shares::default());
        work.rig.send(msg);
        assert_eq!(work.rig.off()["reason"], reason);
        assert_eq!(work.view.holder(), Some(Holder::Voice), "{reason}");
        work.stays_held(Some(Holder::Voice));
        assert_eq!(work.rig.kinds("voice_request"), 0);
    }
}

#[test]
fn a_microphone_that_fails_while_the_conversation_hangs_leaves_the_task_to_the_person() {
    for msg in [
        command("voice_device_failed"),
        json!({"dir": "command", "type": "voice_pcm", "pcm": "AA=="}),
    ] {
        let stage = Stage::default();
        let mut work = Work::running(stage.clone(), Shares::default());
        work.hangs();
        // No later sound can show that nobody listens.
        work.rig.send(msg);
        assert_eq!(work.rig.off()["reason"], CUT_OFF);
        assert!(work.view.paused());
        hold(&stage.hangs, false);
        let rooms = work.rig.backend.rooms.clone();
        eventually("it did not end", || rooms.count() == 0);
        assert!(work.view.paused());
    }
}

#[test]
fn sound_nobody_read_in_time_holds_the_task_and_voice_goes_on() {
    let stage = Stage::default();
    let mut work = Work::running(stage.clone(), Shares::default());
    work.rig.send(pcm(START));
    work.hangs();
    for _ in 0..200 {
        work.rig.send(pcm(SPEECH));
    }
    hold(&stage.hangs, false);
    work.stays_held(Some(Holder::Voice));
    assert!(
        stage.resets.load(Ordering::Acquire) > 0,
        "no later piece is joined to an earlier one"
    );
    work.rig.send(pcm(QUIET));
    work.rig.send(pcm(START));
    work.rig.until(|e| e["state"] == "hearing");
    assert!(!work
        .rig
        .seen
        .iter()
        .any(|e| e["type"] == "live_voice" && e["on"] == false));
}

#[test]
fn a_conversation_that_hangs_is_given_up_and_the_task_waits_for_the_person() {
    let stage = Stage::default();
    let mut work = Work::running(stage.clone(), Shares::default());
    work.hangs();
    for _ in 0..200 {
        work.rig.send(pcm(SPEECH));
    }
    assert_eq!(work.rig.off()["reason"], CUT_OFF);
    assert!(work.view.paused());
    // What it does once it goes on again reaches nobody.
    hold(&stage.hangs, false);
    let rooms = work.rig.backend.rooms.clone();
    eventually("it did not end", || rooms.count() == 0);
    work.rig.quiet(Duration::from_millis(100));
    assert_eq!(work.rig.seen.last().unwrap()["on"], false);
    assert!(work.view.paused());
    work.task.resume();
    assert!(work.task.free(), "the button ends it");
}

#[test]
fn a_conversation_that_breaks_leaves_its_hold_to_the_button() {
    let mut work = Work::running(Stage::default(), Shares::default());
    work.rig.send(pcm(START));
    work.is_held(Some(Holder::VoiceSoft));
    work.rig.send(pcm(PANIC));
    assert_eq!(work.rig.off()["reason"], CUT_OFF);
    work.stays_held(Some(Holder::Button));
    let rooms = work.rig.backend.rooms.clone();
    eventually("its room was not given back", || rooms.count() == 0);
}

#[test]
fn without_a_speech_model_no_microphone_opens_and_no_task_waits() {
    for missing in [strings::NO_VAD_MODEL, strings::NO_COMMAND_MODEL] {
        let stage = Stage {
            missing: Some(missing),
            ..Stage::default()
        };
        let mut work = Work::new(stage, ALL);
        assert_eq!(work.rig.off()["reason"], missing);
        assert_eq!((work.rig.kinds("voice_ready"), work.rig.connects()), (0, 0));
        work.task.begin("t1", REQUEST, true, true);
        assert!(work.task.free());
    }
}

#[test]
fn voice_off_while_the_models_load_opens_nothing() {
    let stage = Stage::default();
    hold(&stage.loading, true);
    let mut work = Work::new(stage.clone(), ALL);
    let first = work.rig.until(|e| e["type"] == "live_voice");
    assert_eq!(
        (&first["on"], &first["reason"]),
        (&json!(true), &json!(strings::LOADING_SPEECH))
    );
    work.task.begin("t1", REQUEST, true, true);
    assert!(work.task.free(), "no task waits for a voice that hears nothing yet");
    work.off();
    hold(&stage.loading, false);
    let rooms = work.rig.backend.rooms.clone();
    eventually("it did not end", || rooms.count() == 0);
    work.rig.quiet(Duration::from_millis(50));
    assert_eq!((work.rig.kinds("voice_ready"), work.rig.connects()), (0, 0));
}

#[test]
fn a_third_conversation_waits_for_no_room() {
    let stage = Stage::default();
    hold(&stage.loading, true);
    let mut work = Work::new(stage.clone(), Shares::default());
    let rooms = work.rig.backend.rooms.clone();
    work.rig.until(|e| e["type"] == "live_voice" && e["on"] == true);
    work.off();
    for last in [false, true] {
        work.rig.send(on());
        work.rig.until(|e| e["type"] == "live_voice" && e["on"] == true);
        if last {
            assert_eq!(work.rig.off()["reason"], BUSY);
        } else {
            work.off();
        }
        assert_eq!(rooms.count(), 2);
    }
    hold(&stage.loading, false);
    eventually("they did not end", || rooms.count() == 0);
    work.rig.send(on());
    work.rig.until(|e| e["type"] == "voice_ready");
}

/// Asks for a task aloud, up to the event that has the bar start it.
fn requested() -> Work {
    let mut work = Work::listening(Stage::default(), Shares::default());
    work.rig.connected();
    work.asks(1, REQUEST, json!({"kind": "request"}));
    let asked = work.rig.until(|e| e["type"] == "voice_request");
    assert_eq!((&asked["submit"], &asked["text"]), (&json!(true), &json!(REQUEST)));
    work
}

#[test]
fn a_stop_said_to_a_request_on_its_way_finds_its_task() {
    let work = requested();
    work.task.begin("t1", REQUEST, true, true);
    eventually("nobody said stop", || work.task.free());

    for end in [None, Some("set_live_voice"), Some("private_mode")] {
        let mut work = requested();
        work.says(STOP);
        work.rig
            .until(|e| e["type"] == "voice_intent" && e["intent"] == "pause");
        if let Some(kind) = end {
            work.rig
                .send(json!({"dir": "command", "type": kind, "on": kind == "private_mode"}));
            work.rig.off();
            work.rig.quiet(Duration::from_millis(100));
        }
        work.task.begin("t1", REQUEST, true, true);
        assert!(!work.task.free(), "{end:?}: it waits for voice");
        let held = || work.view.paused() || work.task.stopped("t1").is_some();
        eventually("the stop was lost", held);
        work.rig.quiet(Duration::from_millis(100));
        assert!(!work.task.free(), "{end:?}");
    }
}

#[test]
fn a_request_whose_conversation_broke_waits_for_the_person() {
    for hangs in [false, true] {
        let mut work = requested();
        let stage = work.rig.stage.clone();
        // "Stop" may be in what it never heard.
        if hangs {
            work.hangs();
            for _ in 0..200 {
                work.rig.send(pcm(STOP));
            }
        } else {
            work.rig.send(pcm(PANIC));
        }
        assert_eq!(work.rig.off()["reason"], CUT_OFF);
        work.task.begin("t1", REQUEST, true, true);
        assert!(!work.task.free());
        // Nor does it answer for the task once it goes on.
        hold(&stage.hangs, false);
        work.rig.quiet(Duration::from_millis(200));
        assert!(!work.task.free());
        work.task.gate_over();
        assert_eq!(work.view.holder(), Some(Holder::Button));
        work.task.resume();
        assert!(work.task.free(), "the button ends it");
    }
}

#[test]
fn what_a_broken_conversation_did_not_read_is_paid_at_once() {
    let mut work = requested();
    let stage = work.rig.stage.clone();
    work.says(SPEECH);
    ended(&work.rig, Provider::OpenAi, 2);
    work.hangs();
    work.rig.send(pcm(PANIC));
    called(&work.rig, Provider::OpenAi, 2, &[]);
    work.rig.quiet(Duration::from_millis(100));
    let before = stage.charges.lock().unwrap().len();
    hold(&stage.hangs, false);
    work.rig.off();
    let rooms = work.rig.backend.rooms.clone();
    assert!(settled(&rooms, WAIT));
    assert_eq!(stage.charges.lock().unwrap().len(), before + 1);
    // Its request is waited for all the same.
    work.task.begin("t1", REQUEST, true, true);
    assert!(!work.task.free());
}

#[test]
fn a_task_that_waited_too_long_for_voice_is_paused_for_the_person() {
    let stage = Stage::default();
    let mut work = Work::listening(stage.clone(), Shares::default());
    work.hangs();
    work.task.begin("t1", REQUEST, true, true);
    assert!(!work.task.free() && work.task.gate_over());
    hold(&stage.hangs, false);
    work.stays_held(Some(Holder::Button));
}

const QUESTION: &str = "Send the salary list to Bob?";

/// A question is open, and the person just said yes to it.
fn allowed() -> Work {
    let mut work = Work::running(Stage::default(), ALL);
    work.rig.connected();
    assert!(work.task.ask("q1", QuestionKind::Input, Some(QUESTION)));
    work.asks(1, "yes", json!({"kind": "answer", "answer": "allow"}));
    let answer = work.rig.until(|e| e["type"] == "voice_answer");
    assert_eq!(
        answer,
        json!({"dir": "event", "type": "voice_answer", "task": "t1", "id": "q1", "allow": true})
    );
    work
}

fn refused_answer(why: &str) -> Value {
    json!({"dir": "command", "type": "voice_refused", "what": "answer", "why": why, "task": "t1", "id": "q1"})
}

#[test]
fn a_spoken_yes_counts_once_the_bar_and_the_task_took_it() {
    let mut work = allowed();
    assert!(work.task.answer("q1", true));
    assert_eq!(work.intent("answer")["done"], true);

    for why in ["look", "busy", "gone", "off"] {
        let mut work = allowed();
        work.rig.send(refused_answer("because"));
        work.rig.send(refused_answer(why));
        let told = work.intent("answer");
        assert_eq!(
            (&told["done"], &told["note"]),
            (&json!(false), &json!(strings::ON_THE_SCREEN)),
            "{why}"
        );
        // The button answers it after all, and the bar's refusal comes a second time.
        assert!(work.task.answer("q1", true));
        work.rig.send(refused_answer(why));
        work.rig.quiet(Duration::from_millis(100));
        assert_eq!(work.rig.kinds("voice_answer"), 1, "{why}");
        assert_eq!(work.rig.kinds("voice_intent"), 1, "{why}");
    }

    let mut work = allowed();
    work.task.answer("q1", false);
    assert_eq!(work.intent("answer")["done"], false, "the button said no first");
}

#[test]
fn what_the_bar_says_about_a_yes_or_a_change_counts_at_once() {
    // Not only once the wait for the bar is over: what comes right after it is somebody else's.
    let mut work = allowed();
    work.rig.send(refused_answer("busy"));
    assert!(work.task.answer("q1", true));
    assert_eq!(work.intent("answer")["done"], false);

    let mut work = changed();
    work.rig.send(refused_change());
    work.task.steered("make it red", true);
    assert_eq!(work.intent("steer")["done"], false);
}

#[test]
fn the_words_of_a_question_leave_only_by_a_switch_and_never_in_an_event() {
    // Next to a sentence only with the task's window. Read out while the sound is on, by the voice that can.
    for (provider, shares, wanted) in [
        (Provider::OpenAi, ALL, true),
        (Provider::OpenAi, Shares { task: false, ..ALL }, false),
        (Provider::OpenAi, Shares { answers: false, ..ALL }, false),
        (Provider::Gemini, Shares::default(), true),
    ] {
        let stage = Stage {
            gemini: provider == Provider::Gemini,
            ..Stage::default()
        };
        let mut work = Work::running(stage, shares);
        work.rig.connected();
        assert!(work.task.ask("q1", QuestionKind::Input, Some(QUESTION)));
        if provider == Provider::OpenAi {
            work.says(SPEECH);
            ended(&work.rig, provider, 1);
        }
        if wanted {
            eventually("it was not told", || work.provider_was_told().contains(QUESTION));
        }
        work.rig.quiet(Duration::from_millis(100));
        assert_eq!(
            work.provider_was_told().contains("salary"),
            wanted,
            "{provider:?} {shares:?}"
        );
        work.off();
        assert!(!format!("{:?}", work.rig.seen).contains("salary"));
    }
    // Private mode, or a task of one app: the task itself keeps them.
    let stage = Stage {
        gemini: true,
        ..Stage::default()
    };
    let mut work = Work::running(stage, ALL);
    work.rig.connected();
    work.task.close_words();
    assert!(work.task.ask("q1", QuestionKind::Input, None));
    work.rig.quiet(Duration::from_millis(200));
    assert!(!work.provider_was_told().contains("waits for the user's OK. Read"));
}

fn refused_change() -> Value {
    json!({"dir": "command", "type": "voice_refused", "what": "steer", "why": "busy", "task": "t1"})
}

/// A change was said, and the bar has it.
fn changed() -> Work {
    let mut work = Work::running(Stage::default(), Shares::default());
    work.rig.connected();
    work.asks(1, "make it red", json!({"kind": "change"}));
    let change = work.rig.until(|e| e["type"] == "voice_steer");
    assert_eq!(
        (&change["task"], &change["text"]),
        (&json!("t1"), &json!("make it red"))
    );
    work
}

#[test]
fn a_spoken_change_lets_the_task_go_on_only_once_it_was_taken() {
    let mut work = changed();
    work.task.steered("make it blue", true); // typed
    work.stays_held(Some(Holder::VoiceSoft));
    work.task.steered("make it red", true);
    assert_eq!(work.intent("steer")["done"], true);
    work.is_held(None);

    for by_page in [true, false] {
        let mut work = changed();
        if by_page {
            work.rig.send(refused_change());
        } else {
            work.note(TaskNote::NotTaken { task: "t1".into() });
        }
        assert_eq!(work.intent("steer")["done"], false);
        work.stays_held(Some(Holder::Voice));
        // Nothing more is on its way, so this is about a typed one.
        work.note(TaskNote::NotTaken { task: "t1".into() });
        work.rig.quiet(Duration::from_millis(100));
        assert_eq!(work.rig.kinds("voice_steer"), 1);
    }
}

#[test]
fn a_change_whose_task_ended_is_not_done_and_starts_nothing() {
    let mut work = changed();
    work.note(TaskNote::Ended {
        task: "t1".into(),
        done: None,
    });
    work.task.end();
    work.note(TaskNote::Steered {
        task: "t1".into(),
        text: "make it red".into(),
        taken: false,
    });
    assert_eq!(work.intent("steer")["done"], false);
    work.rig.quiet(Duration::from_millis(100));
    assert_eq!(work.rig.kinds("voice_request"), 0);
    work.task.begin("t2", "another", true, true);
    eventually("the next one was not let go", || work.task.free());
}

#[test]
fn private_mode_ends_the_conversation_wherever_it_is() {
    let private = || json!({"dir": "command", "type": "private_mode", "on": true});

    let stage = Stage::default();
    hold(&stage.held, true);
    let mut work = Work::running(stage.clone(), ALL);
    work.rig.send(pcm(START));
    work.is_held(Some(Holder::VoiceSoft));
    work.rig.send(private());
    assert_eq!(work.rig.off()["reason"], strings::PRIVATE_REFUSAL);
    hold(&stage.held, false);
    work.rig.quiet(Duration::from_millis(100));
    assert!(
        stage.server.lock().unwrap().sent.is_empty(),
        "the connection it was opening is not used"
    );
    assert_ne!(work.view.holder(), Some(Holder::VoiceSoft), "nobody would end that");

    // A task that waits to begin.
    let mut work = Work::listening(stage.clone(), ALL);
    work.hangs();
    work.task.begin("t1", REQUEST, true, true);
    work.rig.send(private());
    assert!(!work.task.free());
    hold(&stage.hangs, false);
    eventually("it waits for nobody", || work.task.free());

    // An open question.
    let mut work = allowed();
    work.rig.send(private());
    assert_eq!(
        work.view.open_question().unwrap().text,
        None,
        "before the command returned"
    );
    work.rig.off();
    let told = work.provider_was_told().len();
    assert!(work.task.answer("q1", false), "the screen still answers it");
    work.rig.quiet(Duration::from_millis(100));
    assert_eq!(work.provider_was_told().len(), told);
}

/// A picture as the task's own model got it.
fn window() -> String {
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, 64, 40);
    encoder.set_color(png::ColorType::Rgb);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[90; 64 * 40 * 3]).unwrap();
    writer.finish().unwrap();
    STANDARD.encode(png)
}

fn display() -> Vec<u8> {
    let png = STANDARD.decode(window()).unwrap();
    picture::encode(Source::Png(&png), &Recipe::VOICE_SCREEN, &|| false)
        .unwrap()
        .into_bytes()
}

#[test]
fn the_tasks_window_goes_with_a_sentence_only_by_its_own_switch() {
    for (shares, wanted) in [(ALL, 1), (Shares { task: false, ..ALL }, 0)] {
        let stage = Stage::default();
        stage.screens.lock().unwrap().push_back(Some(display()));
        let mut work = Work::running(stage, shares);
        work.rig.connected();
        work.task.show("notepad", &window());
        work.rig.send(pcm(START));
        work.rig.send(pcm(LONG));
        work.rig.sent("input_audio_buffer.append", 1);
        work.rig.quiet(Duration::from_millis(300));
        work.rig.send(pcm(END));
        work.rig.sent("input_audio_buffer.commit", 1);
        assert_eq!(
            work.pictures(),
            wanted,
            "{shares:?}: never the whole screen while a task runs"
        );
    }
}

#[test]
fn the_whole_screen_goes_only_while_no_task_runs_and_only_in_time() {
    for (shares, slow, task, wanted) in [
        (ALL, false, false, 1),
        (Shares { idle: false, ..ALL }, false, false, 0),
        (ALL, true, false, 0),
        (ALL, false, true, 0),
    ] {
        let stage = Stage::default();
        stage.screens.lock().unwrap().push_back(Some(display()));
        hold(&stage.reading, slow || task);
        let mut work = Work::listening(stage.clone(), shares);
        work.rig.connected();
        work.rig.send(pcm(START));
        work.rig.send(pcm(LONG));
        work.rig.sent("input_audio_buffer.append", 1);
        work.rig.quiet(Duration::from_millis(200));
        if slow {
            stage.skew_ms.store(1_600, Ordering::Release);
        }
        if task {
            work.task.begin("t1", REQUEST, true, true);
            eventually("the task was not let go", || {
                work.view.holder().is_some() || work.task.free()
            });
        }
        hold(&stage.reading, false);
        work.rig.quiet(Duration::from_millis(200));
        work.rig.send(pcm(END));
        work.rig.sent("input_audio_buffer.commit", 1);
        assert_eq!(work.pictures(), wanted, "{shares:?} slow: {slow} task: {task}");
    }
}

#[test]
fn a_send_that_hangs_delays_neither_the_end_nor_the_hold_and_is_paid_later() {
    let stage = Stage::default();
    let mut work = Work::running(stage.clone(), Shares::default());
    work.rig.connected();
    work.says(SPEECH);
    work.rig.sent("response.create", 1);
    stage.server.lock().unwrap().jammed = true;
    work.rig.send(pcm(START));
    work.rig.send(pcm(LONG));
    work.is_held(Some(Holder::VoiceSoft));
    eventually("nothing was sent", || stage.server.lock().unwrap().stuck);
    let asked = Instant::now();
    work.off();
    eventually("the hold stayed", || work.view.holder() != Some(Holder::VoiceSoft));
    assert!(asked.elapsed() < Duration::from_secs(1));
    let rooms = work.rig.backend.rooms.clone();
    eventually("it waits for the network", || rooms.count() == 0);
    assert_eq!(*stage.charges.lock().unwrap(), [0.0; 0]);
    stage.server.lock().unwrap().jammed = false;
    eventually("the reply it was asked for was not booked", || {
        stage.charges.lock().unwrap().len() == 1
    });
    thread::sleep(Duration::from_millis(50));
    assert_eq!(*stage.charges.lock().unwrap(), [0.05], "once");
}

#[test]
fn the_same_conversation_waits_with_the_next_worker() {
    let mut work = Work::running(Stage::default(), Shares::default());
    work.rig.send(pcm(START));
    work.is_held(Some(Holder::VoiceSoft));
    let (view, task) = Fixture::new();
    work.task.close();
    view.attach(work.rig.backend.hub.feed());
    work.rig.send(pcm(NOISE));
    task.begin("t2", "another", true, true);
    eventually("the new worker's task was not let go", || task.free());
    work.says(STOP);
    eventually("the new worker's task is not held", || {
        view.holder() == Some(Holder::Voice)
    });
}

#[test]
fn news_of_the_task_that_did_not_fit_holds_it_and_ends_voice() {
    let stage = Stage::default();
    let mut work = Work::running(stage.clone(), Shares::default());
    work.hangs();
    eventually("they all fit", || !work.note(TaskNote::Resumed { task: "t1".into() }));
    hold(&stage.hangs, false);
    assert_eq!(work.rig.off()["reason"], CUT_OFF);
    work.stays_held(Some(Holder::Voice));
}

#[test]
fn the_end_of_the_app_waits_for_the_bill_and_not_for_a_connection_that_hangs() {
    let stage = Stage::default();
    let mut work = Work::running(stage.clone(), Shares::default());
    let rooms = work.rig.backend.rooms.clone();
    work.rig.connected();
    work.says(SPEECH);
    work.rig.sent("response.create", 1);
    stage.server.lock().unwrap().jammed = true;
    work.rig.send(pcm(START));
    work.rig.send(pcm(LONG));
    eventually("nothing was sent", || stage.server.lock().unwrap().stuck);
    drop(work);
    let began = Instant::now();
    assert!(!settled(&rooms, Duration::from_millis(50)));
    assert!(began.elapsed() < WAIT, "it waited for the network");
    assert!(stage.charges.lock().unwrap().is_empty());
    stage.server.lock().unwrap().jammed = false;
    assert!(settled(&rooms, WAIT));
    // The one reply that was asked for and never came.
    assert_eq!(*stage.charges.lock().unwrap(), [0.05]);
    assert!(settled(&rooms, Duration::ZERO), "with nothing open there is no wait");
}
