//! A conversation that controls tasks beside real workers of the Demo. Nothing
//! is ever clicked, and the voice is a list of notes.
use super::*;
use crate::native_agent::holds::Holder;

fn command(kind: &str, task: &str) -> String {
    json!({"dir":"command","type":kind,"task":task}).to_string()
}

fn steer(task: &str) -> String {
    json!({"dir":"command","type":"follow_up","task":task,"text":"Use B","steer":true,"ui":["confirm_picture"]})
        .to_string()
}

impl Bench {
    /// `task` waits for the conversation, which holds its control.
    fn waiting(&self, task: &str) -> TaskControl {
        self.drive(task);
        let control = self.worker();
        assert_eq!(self.note(), format!("{task} begun: "));
        control
    }

    fn step(&self, task: &str) {
        self.agent.send_remote(
            &json!({"dir":"command","type":"step","task":task,"id":"a",
                "code":"computer.app(\"Demo\").element(1).click()"})
            .to_string(),
        );
    }

    fn says(&self, kind: &str) -> Value {
        let event = self.next();
        assert_eq!(event["type"], kind, "{event}");
        event
    }

    fn silent(&self) {
        assert!(self.heard.recv_timeout(Duration::from_millis(30)).is_err());
    }
}

#[test]
fn a_task_waits_for_the_conversation_and_tells_it_how_it_ended() {
    let bench = bench(true);
    let _talk = bench.talk();
    let voice = bench.waiting("one");
    bench.step("one");
    bench.silent();
    bench.quiet();
    assert!(voice.open_gate());
    let id = bench.says("confirm")["id"].clone();
    assert_eq!(bench.note(), "one asked");
    let answer = json!({"dir":"command","type":"answer","task":"one","id":id,"allow":false});
    bench.agent.send(&answer.to_string());
    assert_eq!(bench.note(), "one answered false");
    while bench.next()["type"] != "step_result" {}
    // A change that nobody reads is told once, by the worker that refused it.
    bench.agent.send(&steer("one"));
    assert_eq!(bench.says("steer")["state"], "not_taken");
    assert_eq!(bench.note(), "one steered false");
    let finish = json!({"dir":"command","type":"finish","task":"one","summary":"Exported"});
    bench.agent.send_remote(&finish.to_string());
    assert_eq!(bench.says("done")["summary"], "Exported");
    assert_eq!(bench.note(), r#"one ended: Some("Exported")"#);
    // After the end nobody but the Agent can answer for a change.
    bench.agent.send(&steer("one"));
    assert_eq!(bench.says("steer")["state"], "not_taken");
    assert_eq!(bench.note(), "one not taken");
    bench.silent();
    // The same worker takes the next task, and it waits as well.
    bench.drive("two");
    assert_eq!(bench.note(), "two begun: ");
    assert!(voice.running() && voice.withdraw());
    assert_eq!(bench.says("stopped")["withdrawn"], true);
    assert_eq!(bench.note(), "two ended: None");
}

#[test]
fn a_conversation_that_comes_later_finds_the_worker_and_a_new_worker_finds_it() {
    let bench = bench(true);
    bench.drive("one");
    bench.agent.send(&command("stop", "one"));
    bench.says("stopped");
    let first = bench.talk();
    let old = bench.worker();
    // Settings changed: the next task gets a new worker, also during a hold.
    bench.drive("two");
    assert_eq!(bench.note(), "two begun: ");
    assert!(old.open_gate() && old.soft_hold());
    bench.says("paused");
    bench.agent.restart();
    bench.agent.send(&command("stop", "two"));
    bench.says("stopped");
    assert_eq!(bench.note(), "two ended: None");
    let new = bench.waiting("three");
    assert!(!old.running() && !old.pause(Holder::Voice) && !old.open_gate() && !old.stop());
    assert!(new.running() && new.holder().is_none());
    // The next conversation takes the seat. What the first one still does or
    // loses is nobody's.
    bench.agent.send(&command("stop", "three"));
    bench.says("stopped");
    assert_eq!(bench.note(), "three ended: None");
    let _second = bench.talk();
    let newest = bench.worker();
    first.exit.unwrap()();
    bench.quiet();
    assert!(bench.agent.voiced());
    bench.drive("four");
    assert_eq!(bench.note(), "four begun: ");
    assert!(!new.stop() && newest.open_gate());
}

#[test]
fn a_conversation_that_is_ended_learns_nothing_more_and_the_task_goes_on() {
    // As when Private mode, a key or a voice setting changes.
    let bench = bench(true);
    let talk = bench.talk();
    let voice = bench.waiting("one");
    assert!(voice.open_gate());
    bench.step("one");
    let id = bench.says("confirm")["id"].clone();
    assert_eq!(bench.note(), "one asked");
    assert!(voice.open_question().unwrap().text.is_some());
    bench.agent.cancel_realtime_voice();
    bench.says("live_voice");
    assert!(voice.open_question().is_none_or(|open| open.text.is_none()));
    assert!(!voice.may_leave() && voice.progress().is_none() && voice.shot().is_none());
    assert!(
        bench.agent.is_busy() && bench.agent.voiced(),
        "a request may be on its way"
    );
    // Its thread goes, with nothing held. The question still stands.
    talk.exit.unwrap()();
    assert!(!bench.agent.voiced());
    let answer = json!({"dir":"command","type":"answer","task":"one","id":id,"allow":true});
    bench.agent.send(&answer.to_string());
    while bench.next()["type"] != "step_result" {}
    bench.agent.send(&command("stop", "one"));
    bench.says("stopped");
    assert!(voice.task().is_none(), "the control of a conversation that left");
    while let Ok(note) = bench.heard.try_recv() {
        assert!(!matches!(note, TaskNote::Asked { .. } | TaskNote::Ended { .. }));
    }
}

#[test]
fn a_conversation_that_is_gone_leaves_its_hold_or_a_task_that_waits_to_the_person() {
    for held in [true, false] {
        let bench = bench(true);
        let talk = bench.talk();
        let voice = bench.waiting("one");
        if held {
            assert!(voice.open_gate() && voice.soft_hold());
            assert_eq!(bench.says("paused")["reason"], "Holding…");
        }
        if !held {
            // The person ended it before it could answer for the task.
            bench.agent.cancel_realtime_voice();
            bench.says("live_voice");
        }
        talk.exit.unwrap()();
        // Two threads tell the end of voice, once, and what the task does. Either may be first.
        let mut told = !held;
        let mut next = || loop {
            let event = bench.next();
            if told || event["type"] != "live_voice" {
                break event;
            }
            assert_eq!(event["on"], false);
            told = true;
        };
        let paused = next();
        assert_eq!(paused["type"], "paused");
        assert!(paused["reason"].as_str().unwrap().contains("Press Resume"));
        assert!(bench.agent.is_busy() && !voice.resume(Holder::Voice, std::time::Instant::now()));
        bench.agent.send(&command("resume", "one"));
        assert_eq!(next()["type"], "resumed");
        if !told {
            assert_eq!(bench.says("live_voice")["on"], false);
        }
    }
}

#[test]
fn one_that_ends_while_it_is_opened_takes_no_seat() {
    let mut bench = bench(true);
    let open = std::mem::replace(&mut bench.agent.voice.open, Box::new(cloud));
    bench.agent.voice.open = Box::new(move |provider, config, emit, exit| {
        let opened = open(provider, config, emit, Box::new(|| {}))?;
        exit();
        Ok(opened)
    });
    bench.agent.duplex.request();
    bench.agent.send(ON);
    assert!(!bench.agent.voiced() && !bench.agent.voice.is_up());
    while bench.events.try_recv().is_ok() {}
    // Nobody is there to wait for.
    bench.drive("one");
    bench.step("one");
    bench.says("confirm");
    bench.silent();
}

#[test]
fn a_conversation_that_still_connects_is_not_ended_by_a_task() {
    let bench = bench(true);
    bench.agent.duplex.request();
    bench.agent.send(ON);
    let talk = bench.talks.try_recv().unwrap();
    assert!(!bench.agent.voice.talking());
    let voice = bench.waiting("one");
    assert!(voice.stop());
    bench.says("stopped");
    assert_eq!(bench.note(), "one ended: None");
    // Its microphone goes to the conversation alone.
    (talk.emit)(TALKING.to_owned());
    assert_eq!(bench.next()["on"], true);
}

#[test]
fn a_task_that_starts_while_voice_opens_does_not_end_it() {
    let mut bench = bench(true);
    let open = std::mem::replace(&mut bench.agent.voice.open, Box::new(cloud));
    let (opening, opens) = mpsc::sync_channel(1);
    bench.agent.voice.open = Box::new(move |provider, config, emit, exit| {
        opening.send(()).unwrap();
        // The task is asked for now, and finds the switch still pending.
        std::thread::sleep(Duration::from_millis(100));
        open(provider, config, emit, exit)
    });
    bench.agent.duplex.request();
    std::thread::scope(|threads| {
        threads.spawn(|| bench.agent.send(ON));
        opens.recv_timeout(Duration::from_secs(3)).unwrap();
        bench.drive("one");
    });
    assert!(bench.agent.voice.is_up() && bench.agent.voiced());
    let voice = bench.worker();
    assert_eq!(bench.note(), "one begun: ");
    assert!(voice.stop());
    bench.says("stopped");
}

#[test]
fn a_change_that_a_remote_client_may_not_make_is_no_answer_to_a_spoken_one() {
    let bench = bench(true);
    let _talk = bench.talk();
    let voice = bench.waiting("one");
    assert!(voice.open_gate());
    bench.agent.send_remote(&steer("one"));
    assert_eq!(bench.says("steer")["state"], "not_taken");
    bench.silent();
}

// Its worker stays until the next switch. That alone says nothing of who asked.
#[test]
fn a_request_counts_as_spoken_only_while_a_conversation_could_have_said_it() {
    let bench = bench(true);
    assert!(!bench.agent.voiced());
    bench.ready.store(false, Ordering::SeqCst);
    bench.agent.duplex.request();
    bench.agent.send(ON);
    let talk = bench.talks.try_recv().unwrap();
    assert!(bench.agent.voiced(), "it connects");
    bench.ready.store(true, Ordering::SeqCst);
    bench.agent.send(OFF);
    (talk.emit)(VOICE_OFF.to_owned());
    assert!(bench.agent.voiced(), "a request may be on its way");
    bench.ready.store(false, Ordering::SeqCst);
    assert!(bench.agent.voice.is_up() && !bench.agent.voiced());
}

#[test]
fn a_handoff_runs_beside_a_voice_that_can_stop_it_and_waits_for_one_that_cannot() {
    use crate::native_agent::{HANDOFF_PLAN, TEXT_HANDOFF};
    for (args, mode, reason) in [
        (&["--native-agent", TEXT_HANDOFF][..], "act", "text handoff"),
        (
            &["--native-agent", "--local-visual", HANDOFF_PLAN],
            "act",
            "visual handoff",
        ),
        (&["--native-agent", "--local-dry"], "dry", "dry run"),
    ] {
        for controls in [true, false] {
            let mut bench = bench(controls);
            let mut worker = launch(args);
            worker.env = crate::model_ref::ModelRef::parse("ollama/offline-check")
                .unwrap()
                .env()
                .into();
            bench.agent = bench.agent.with_handoff_route(move |_| Ok(worker.clone()));
            let _talk = bench.talk();
            let request = json!({"dir":"command","type":"start","task":"one","mode":mode,"text":"Draft A",
                "ui":["confirm_picture"]});
            bench.agent.send_remote(&request.to_string());
            if !controls {
                let refused = bench.says("failed");
                assert!(refused["reason"].as_str().unwrap().contains(reason), "{refused}");
                assert!(bench.agent.voice.is_up() && !bench.agent.is_busy());
                bench.silent();
                continue;
            }
            bench.says("thinking");
            let voice = bench.worker();
            assert_eq!(bench.note(), "one begun: Draft A");
            assert!(voice.stop());
            while bench.next()["type"] != "stopped" {}
            assert_eq!(bench.note(), "one ended: None");
        }
    }
}

#[test]
fn a_worker_that_breaks_or_a_request_nobody_takes_is_an_end_for_voice() {
    let bench = bench(true);
    let _talk = bench.talk();
    let voice = bench.waiting("one");
    assert!(voice.open_gate() && voice.pause(Holder::Voice));
    bench.says("paused");
    let mut running = bench.agent.running.lock().unwrap();
    assert!(running.as_mut().unwrap().backend.send("no command").is_err());
    drop(running);
    let end = bench.next();
    assert!(ends(&end, "one"), "{end}");
    assert_eq!(bench.note(), "one ended: None");
    assert!(!voice.running() && bench.agent.voiced());
    // The hold went with its worker, and the next one waits for voice again.
    bench.drive("two");
    let next = bench.worker();
    assert_eq!(bench.note(), "two begun: ");
    assert!(next.holder().is_none());
    // Two at once is one too many. The answer names the one that was refused.
    bench
        .agent
        .send_remote(r#"{"dir":"command","type":"drive","task":"three","mode":"act","text":"Test"}"#);
    bench.says("failed");
    assert_eq!(bench.note(), "three ended: None");
    assert!(next.running());
}

#[test]
fn only_the_end_of_a_task_is_read_from_its_lines() {
    let long = "x".repeat(LONGEST);
    for (line, own, note) in [
        (
            json!({"type":"done","task":"t","summary":"Ok"}),
            false,
            Some(Some("Ok")),
        ),
        (json!({"type":"done","task":"t","summary":long}), false, Some(None)),
        (json!({"type":"failed","task":"t","reason":"Why"}), false, Some(None)),
        (json!({"type":"stopped","task":"t"}), true, Some(None)),
        (json!({"type":"done"}), true, None),
        (json!({"type":"confirm","task":"t","question":"done?"}), true, None),
        (json!({"type":"step","task":"t","title":"not_taken"}), true, None),
        // The worker told voice of this one itself.
        (json!({"type":"steer","task":"t","state":"not_taken"}), false, None),
    ] {
        let heard = ending(&line.to_string(), own).map(|heard| match heard {
            TaskNote::Ended { task, done } if task == "t" => done,
            _ => panic!("another note"),
        });
        assert_eq!(heard, note.map(|done| done.map(str::to_owned)), "{}", line["type"]);
    }
    let refused = json!({"type":"steer","task":"t","state":"not_taken"}).to_string();
    assert!(matches!(ending(&refused, true), Some(TaskNote::NotTaken { task }) if task == "t"));
}

#[test]
fn the_result_of_a_private_or_scoped_task_stays_in_it() {
    use crate::native_agent::holds::Fixture;
    let done = json!({"type":"done","task":"t","summary":"Ok"}).to_string();
    for (leaves, ready, words) in [(true, true, Some("Ok")), (false, true, Some("")), (true, false, None)] {
        let (tx, notes) = mpsc::sync_channel(8);
        let feed = VoiceFeed {
            send: Arc::new(move |note| tx.try_send(note).is_ok()),
            ready: Arc::new(AtomicBool::new(ready)),
            answers: true,
            words: true,
        };
        let (control, task) = Fixture::new();
        let mut seat = Seat::default();
        seat.worker(control);
        seat.sit(1, Some(feed));
        task.begin("t", "Open Notes", leaves, true);
        seat.tell(ending(&done, false).unwrap());
        // Nor anything after it left.
        seat.leave(Some(2));
        assert!(seat.controls_tasks, "that was another one");
        seat.leave(Some(1));
        seat.tell(ending(&done, false).unwrap());
        let heard: Vec<_> = notes
            .try_iter()
            .filter_map(|note| match note {
                TaskNote::Ended { done, .. } => done,
                _ => None,
            })
            .collect();
        assert_eq!(heard, Vec::from_iter(words));
    }
}
