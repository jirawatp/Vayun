//! What follows on from the press that lets a task go on, up to its input.
use super::*;
use std::sync::atomic::AtomicBool;

/// Someone pressed Allow, and the hand moves on for so long.
fn allowed(hand: u32) -> AtomicBool {
    free::switch(true);
    free::task(false);
    arm(false);
    CLOCK.set(NOW);
    INPUT.set(Some(NOW));
    POSITION.set(Some([1, 2]));
    MOVES.set((hand > 0).then_some(NOW + hand));
    arm(true);
    grace::begin();
    AtomicBool::new(false)
}

#[test]
fn a_step_waits_until_the_hand_rests_and_every_check_is_exact_after_that() {
    for hand in [0, 100, 900, 1600] {
        let cancelled = allowed(hand);
        assert_eq!(settle(&cancelled), Ok(()), "{hand}");
        // It waited for the quiet time after the last move, and no longer.
        let (waited, last) = (CLOCK.get() - NOW, INPUT.get().unwrap());
        assert!((hand + 370..hand + 430).contains(&waited), "{hand}: {waited}");
        assert!(matches!(PHASE.get(), Phase::Armed(tick) if tick == last));
        // The next move is a touch, although the two seconds are not over.
        INPUT.set(Some(CLOCK.get()));
        assert!(interrupted(), "{hand}");
    }
}

#[test]
fn a_hand_that_does_not_rest_pauses_the_task_before_its_input() {
    let cancelled = allowed(60_000);
    assert!(settle(&cancelled).is_err() && interrupted());
    let waited = CLOCK.get() - NOW;
    assert!((2000..2100).contains(&waited), "{waited}");
    // So does one that did something else in between.
    let cancelled = allowed(0);
    (0..60).for_each(|_| wait(Duration::from_millis(15)));
    INPUT.set(Some(CLOCK.get()));
    assert!(settle(&cancelled).is_err() && interrupted());
}

#[test]
fn a_stop_or_a_task_that_hands_do_not_pause_waits_for_no_hand() {
    let cancelled = allowed(1000);
    cancelled.store(true, std::sync::atomic::Ordering::Release);
    assert_eq!(settle(&cancelled), Ok(()));
    let cancelled = allowed(1000);
    free::task(true);
    assert_eq!(settle(&cancelled), Ok(()));
    free::task(false);
    assert_eq!(CLOCK.get(), NOW);
    // Without a press there is nothing to wait for either.
    let cancelled = allowed(0);
    grace::close();
    assert_eq!((settle(&cancelled), CLOCK.get()), (Ok(()), NOW));
}

#[test]
fn a_look_may_go_on_while_the_hand_moves_but_no_input() {
    allowed(0);
    assert!(hands_may_move());
    CLOCK.set(NOW + 300);
    INPUT.set(Some(NOW + 300));
    assert!(hands_may_move() && before_dispatch().is_ok());
    INPUT.set(Some(NOW + 310));
    // The same move right before an input, with nobody who waited for it.
    assert!(dispatch_sent(true).is_err() && interrupted());
    for (later, moving) in [(500, true), (501, false)] {
        allowed(0);
        CLOCK.set(NOW + later);
        assert_eq!(hands_may_move(), moving, "{later}");
    }
}

#[test]
fn a_press_from_long_ago_forgives_nothing_when_the_counter_wraps() {
    allowed(0);
    let later = NOW.wrapping_add(1 << 31);
    CLOCK.set(later.wrapping_add(5000));
    INPUT.set(Some(later.wrapping_add(4900)));
    assert!(interrupted());
}

/// The commands that come from a press, as the worker gets them.
#[test]
fn only_a_press_that_lets_the_task_go_on_opens_the_grace() {
    let settings = crate::settings::Settings {
        model: crate::model_ref::ModelRef::parse("ollama/example").unwrap(),
        ..Default::default()
    };
    let config = super::super::super::invocation(std::path::Path::new("absent"), &settings, false, false);
    let events = Arc::new(Mutex::new(Vec::<Value>::new()));
    let log = events.clone();
    let mut monitor = Monitor::new(&config);
    let mut engine = Engine::new(config, move |line| {
        log.lock().unwrap().push(serde_json::from_str(&line).unwrap());
    });
    let mut send = |command: Value| {
        CLOCK.set(NOW);
        INPUT.set(Some(NOW));
        grace::close();
        let id = events
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find_map(|event| event["id"].as_str().map(str::to_owned));
        let mut command = command;
        if command["id"] == "it" {
            command["id"] = json!(id);
        }
        monitor.accept(&mut engine, message(command));
        monitor.timeout(&engine);
        grace::moving()
    };
    for (command, opens) in [
        (json!({"type":"resume","task":"t"}), false),
        (json!({"type":"drive","task":"t","mode":"act"}), true),
        (json!({"type":"answer","task":"t","id":"native-1","allow":true}), false),
        (json!({"type":"resume","task":"t"}), false),
        (json!({"type":"pause","task":"t"}), false),
        (json!({"type":"resume","task":"other"}), false),
        (json!({"type":"resume","task":"t"}), true),
        (
            json!({"type":"step","task":"t","id":"1","title":"Read","code":"computer.read()"}),
            false,
        ),
        (json!({"type":"answer","task":"t","id":"another","allow":true}), false),
        (json!({"type":"answer","task":"other","id":"it","allow":false}), false),
        (json!({"type":"answer","task":"t","id":"it","allow":false}), true),
        (
            json!({"type":"follow_up","task":"t","text":"Not that one","steer":true}),
            false,
        ),
    ] {
        assert_eq!(send(command.clone()), opens, "{command}");
    }
}

/// Whoever begins to speak while the hand comes to rest may be saying "stop".
#[test]
fn a_word_said_while_the_hand_comes_to_rest_stops_the_input() {
    let cancelled = allowed(0);
    let ears = listen(|| CLOCK.get().wrapping_sub(NOW) >= 100);
    assert_eq!(quiet(), Ok(()), "not yet");
    assert_eq!(settle(&cancelled), Err(SPOKEN));
    assert!(!interrupted(), "it is no touch");
    drop(ears);
    assert_eq!((quiet(), settle(&cancelled)), (Ok(()), Ok(())), "the next step hears for itself");
}
