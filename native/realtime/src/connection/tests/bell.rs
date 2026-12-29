//! A connection whose transport hears the bell, in real time: it sleeps until there is something, and then not longer.

use std::sync::atomic::AtomicUsize;
use std::thread;

use super::*;

/// Long enough that a wait which nobody ends is seen, whatever else this computer does.
const LONG: Duration = Duration::from_secs(20);
const SOON: Duration = Duration::from_secs(5);
const A_WHILE: Duration = Duration::from_millis(60);

#[derive(Clone, Default)]
struct Service {
    incoming: Arc<Mutex<VecDeque<String>>>,
    waits: Arc<AtomicUsize>,
    bell: Bell,
}

impl Service {
    fn say(&self, event: Value) {
        self.incoming.lock().unwrap().push_back(event.to_string());
        self.bell.ring();
    }

    fn waits(&self) -> usize {
        self.waits.load(Ordering::Acquire)
    }

    fn next(&self) -> Option<String> {
        self.incoming.lock().unwrap().pop_front()
    }
}

struct Sleeper(Endpoint, Service);

impl Transport for Sleeper {
    fn endpoint(&self) -> &Endpoint {
        &self.0
    }

    fn send(&mut self, _: &str, _: Instant) -> Result<(), TransportFault> {
        Ok(())
    }

    fn recv(&mut self, deadline: Instant) -> Result<Option<String>, TransportFault> {
        if let Some(text) = self.1.next() {
            return Ok(Some(text));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if !left.is_zero() {
            self.1.waits.fetch_add(1, Ordering::AcqRel);
        }
        self.1.bell.wait(left);
        Ok(self.1.next())
    }

    fn hears(&self, bell: &Bell) -> bool {
        self.1.bell.is(bell)
    }

    fn close(&mut self) {}
}

/// The connection, its service and its stop flag.
fn quiet() -> (VoiceConnection<Sleeper>, Service, Cancel) {
    let cancel = Cancel::default();
    let service = Service {
        bell: cancel.bell().clone(),
        ..Service::default()
    };
    service.say(json!({"type": "session.updated"}));
    let socket = Sleeper(Endpoint::openai(), service.clone());
    let options = Options::new(cancel.clone());
    let budget = Budget::new(1.0);
    let mut connection = VoiceConnection::open(socket, VOICE_ON, setup(), budget, options).unwrap();
    // The ring of the answer that the setup did not have to wait for.
    connection.pump_for(Duration::ZERO).unwrap();
    (connection, service, cancel)
}

/// Does `what` while the caller already waits.
fn meanwhile(what: impl FnOnce() + Send + 'static) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        thread::sleep(A_WHILE);
        what();
    })
}

#[test]
fn a_ring_is_kept_for_the_next_wait_and_wakes_one_wait_only() {
    let bell = Bell::default();
    let began = Instant::now();
    bell.ring();
    bell.ring();
    bell.wait(LONG);
    assert!(began.elapsed() < SOON, "it rang before the wait");
    let began = Instant::now();
    bell.wait(A_WHILE);
    assert!(began.elapsed() >= A_WHILE, "both rings are used up");
    let other = bell.clone();
    let ringer = meanwhile(move || other.ring());
    bell.wait(LONG);
    assert!(began.elapsed() < SOON);
    ringer.join().unwrap();
    assert!(bell.is(&bell.clone()) && !bell.is(&Bell::default()));
}

#[test]
fn whoever_ends_without_a_word_still_rings() {
    let bell = Bell::default();
    let at_end = RingAtEnd(bell.clone());
    let failed = thread::spawn(move || {
        let _at_end = at_end;
        panic!("synthetic");
    });
    let began = Instant::now();
    bell.wait(LONG);
    assert!(began.elapsed() < SOON);
    assert!(failed.join().is_err());
}

#[test]
fn a_silent_connection_wakes_about_once_a_second() {
    let (mut connection, service, _) = quiet();
    let (before, began) = (service.waits(), Instant::now());
    while began.elapsed() < Duration::from_millis(2100) {
        assert!(connection.pump_for(Duration::MAX).unwrap().is_empty());
    }
    // In slices of 10 ms it would be 210.
    assert!(service.waits() - before <= 4);
}

#[test]
fn a_message_a_ring_and_a_stop_each_end_a_long_wait() {
    let (mut connection, service, cancel) = quiet();
    let took = |connection: &mut VoiceConnection<Sleeper>| {
        let began = Instant::now();
        // The longest wait at once is shorter than this, so one that nobody ended shows too.
        let result = connection.pump_for(Duration::MAX);
        assert!(began.elapsed() < REST, "it came late");
        result
    };
    let said = service.clone();
    let turn = json!({"type": "input_audio_buffer.committed", "item_id": "i1"});
    say_to(&mut connection);
    let message = meanwhile(move || said.say(turn));
    assert_eq!(names(&took(&mut connection).unwrap()), ["progress"]);
    message.join().unwrap();
    let bell = cancel.bell().clone();
    let ring = meanwhile(move || bell.ring());
    assert!(took(&mut connection).unwrap().is_empty());
    ring.join().unwrap();
    let stop = cancel.clone();
    let stopped = meanwhile(move || stop.cancel());
    assert!(took(&mut connection).unwrap().is_empty());
    assert_eq!(took(&mut connection).err(), Some(ConnFault::Cancelled));
    stopped.join().unwrap();
}

fn say_to(connection: &mut VoiceConnection<Sleeper>) {
    connection.speech_start().unwrap();
    connection.audio(&[1u8; 640]).unwrap();
    connection.speech_end().unwrap();
}

#[test]
fn what_is_due_ends_the_wait_and_what_is_known_is_not_held_back() {
    let (mut connection, service, _) = quiet();
    say_to(&mut connection);
    service.say(json!({"type": "input_audio_buffer.committed", "item_id": "i1"}));
    service.say(json!({"type": "response.created", "response": {"id": "r1"}}));
    service.say(call_event());
    service.say(done_event());
    let events = connection.pump_for(Duration::MAX).unwrap();
    assert_eq!(names(&events), ["progress"], "the call waits for the words");
    let began = Instant::now();
    connection.timers[0].1 = began + A_WHILE;
    assert!(connection.pump_for(Duration::MAX).unwrap().is_empty());
    assert!((A_WHILE..REST).contains(&began.elapsed()));
    let waits = service.waits();
    let events = connection.pump_for(Duration::MAX).unwrap();
    assert_eq!(names(&events), ["call", "usage", "done"]);
    assert_eq!(service.waits(), waits, "told before the next wait");
}

#[test]
fn a_connection_is_renewed_when_its_time_left_is_over() {
    let (mut connection, _, _) = quiet();
    assert!(!connection.renew_due() && connection.renew_in() <= voice::RENEW_AFTER);
    connection.opened -= voice::RENEW_AFTER;
    assert!(connection.renew_due() && connection.renew_in().is_zero());
}

/// Refuses to start the first requests, and starts the others. Its answers would ring.
struct Reluctant {
    refuses: usize,
    started: Arc<AtomicUsize>,
}

impl Scribe for Reluctant {
    fn url(&self) -> &str {
        voice::words::URL
    }

    fn rings(&self, _: &Bell) -> bool {
        true
    }

    fn start(&mut self, _: TurnId, _: Vec<u8>, _: Duration) -> Result<(), TransportFault> {
        if self.refuses > 0 {
            self.refuses -= 1;
            return Err(TransportFault::Failed);
        }
        self.started.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }

    fn poll(&mut self) -> Option<(TurnId, Result<Vec<u8>, TransportFault>)> {
        None
    }

    fn cancel(&mut self) {}
}

#[test]
fn a_sentence_is_asked_for_at_once_when_the_ones_before_it_could_not_be() {
    for (refuses, asked) in [(1, 1), (2, 0)] {
        let started = Arc::new(AtomicUsize::new(0));
        let scribe = Box::new(Reluctant {
            refuses,
            started: started.clone(),
        });
        let cancel = Cancel::default();
        let service = Service {
            bell: cancel.bell().clone(),
            ..Service::default()
        };
        service.say(json!({"type": "session.updated"}));
        let socket = Sleeper(Endpoint::openrouter(), service.clone());
        let (budget, options) = (Budget::new(1.0), Options::new(cancel));
        let mut connection =
            VoiceConnection::open_openrouter(socket, scribe, VOICE_ON, setup(), budget, options)
                .unwrap();
        connection.pump_for(Duration::ZERO).unwrap();
        say_to(&mut connection);
        say_to(&mut connection);
        let waits = service.waits();
        connection.pump_for(Duration::MAX).unwrap();
        assert_eq!(service.waits() - waits, 1);
        assert_eq!(started.load(Ordering::Acquire), asked);
        assert!(
            connection.desk.unwrap().waiting.is_empty(),
            "both had their turn before the wait"
        );
    }
}
