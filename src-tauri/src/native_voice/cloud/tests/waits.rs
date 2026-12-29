//! Every thread sleeps while nobody speaks, and nothing that is said, answered or stopped waits for one that sleeps.
use super::*;

/// Shorter than the longest sleep, so a ring that got lost shows.
const AT_ONCE: Duration = Duration::from_millis(900);
const PROVIDERS: [Provider; 4] = [Provider::OpenAi, Provider::Qwen, Provider::Gemini, Provider::OpenRouter];

fn waits(rig: &Rig) -> usize {
    rig.stage.server.lock().unwrap().waits
}

/// The sound that Qwen was sent: it takes the device's own.
fn heard(rig: &Rig) -> Vec<u8> {
    let server = rig.stage.server.lock().unwrap();
    let audio = server.sent.iter().filter_map(|e| e["audio"].as_str());
    audio.flat_map(|text| STANDARD.decode(text).unwrap()).collect()
}

fn frames(markers: impl IntoIterator<Item = u8>) -> Vec<u8> {
    let markers: Vec<_> = markers.into_iter().collect();
    STANDARD.decode(sound(&markers)).unwrap()
}

#[test]
fn a_silent_connection_sleeps_on_every_service() {
    for provider in PROVIDERS {
        let mut rig = talking_on(provider);
        rig.quiet(Duration::from_millis(100));
        let before = waits(&rig);
        rig.quiet(Duration::from_millis(1500));
        let times = waits(&rig) - before;
        assert!(times <= 3, "{provider:?} woke up {times} times in 1.5 s");
    }
}

#[test]
fn every_sentence_leaves_at_once_whole_and_in_order_however_fast_it_comes() {
    let mut rig = talking_on(Provider::Qwen);
    let mut wanted = Vec::new();
    for n in 1..=3 {
        thread::sleep(Duration::from_millis(100));
        let began = Instant::now();
        // More at once than the connection sends in a row.
        let said = || (20..=119).map(|marker| marker + n);
        for marker in [START, LONG].into_iter().chain(said()).chain([END]) {
            rig.send(pcm(marker));
        }
        rig.sent("input_audio_buffer.commit", usize::from(n));
        let took = began.elapsed();
        assert!(took < AT_ONCE, "sentence {n} took {took:?}");
        wanted.extend(frames([START, LONG].into_iter().chain(said())));
        assert!(heard(&rig) == wanted, "sentence {n} is not whole, or out of order");
    }
}

#[test]
fn what_a_socket_did_not_take_follows_whole_and_in_order_when_it_does() {
    let mut rig = talking_on(Provider::Qwen);
    rig.send(pcm(START));
    rig.send(pcm(LONG)); // no cough, so what follows leaves frame by frame
    rig.sent("input_audio_buffer.append", 1);
    rig.stage.server.lock().unwrap().jammed = true;
    let markers = [20, 21, 22, 23].map(|n| n..n + 25).into_iter().flatten();
    for marker in markers.clone().chain([END]) {
        rig.send(pcm(marker));
    }
    let stage = rig.stage.clone();
    eventually("nothing was sent", || stage.server.lock().unwrap().stuck);
    thread::sleep(Duration::from_millis(100));
    stage.server.lock().unwrap().jammed = false;
    let began = Instant::now();
    rig.sent("input_audio_buffer.commit", 1);
    assert!(began.elapsed() < AT_ONCE);
    assert!(heard(&rig) == frames([START, LONG].into_iter().chain(markers)));
}

#[test]
fn an_answer_an_end_and_a_switch_reach_a_connection_that_sleeps_at_once() {
    let mut rig = talking_on(Provider::OpenRouter);
    asked_openrouter(&mut rig, "question");
    let after = |rig: &mut Rig, what: &str, act: &dyn Fn(&Rig), done: &dyn Fn(&mut Rig)| {
        thread::sleep(Duration::from_millis(100));
        let began = Instant::now();
        act(rig);
        done(rig);
        assert!(began.elapsed() < AT_ONCE, "{what} came after {:?}", began.elapsed());
    };
    let words = json!({"text": "private words", "usage": {"cost": 0.000_002}}).to_string();
    let written = |rig: &Rig| rig.stage.answer(Ok(words.clone().into_bytes()));
    after(&mut rig, "the words", &written, &|rig| rig.sent("response.create", 2));
    let reply = |rig: &Rig| rig.serve(spoken("a1", 9_600));
    after(&mut rig, "the reply", &reply, &|rig| {
        rig.until(|e| e["type"] == "voice_audio");
    });
    after(&mut rig, "the end", &|rig| rig.stage.gone(true), &|rig| {
        rig.until(|e| e["type"] == "live_voice" && e["connected"] == false);
    });
    rig.stage.gone(false);
    rig.connected();
    let closed = rig.stage.server.lock().unwrap().closed;
    thread::sleep(Duration::from_millis(100));
    let began = Instant::now();
    rig.send(json!({"dir": "command", "type": "set_live_voice", "on": false}));
    let stage = rig.stage.clone();
    eventually("the connection stayed open", || {
        stage.server.lock().unwrap().closed > closed
    });
    assert!(began.elapsed() < AT_ONCE);
}
