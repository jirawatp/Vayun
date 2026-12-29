//! What a connection does while nobody talks and as it ends, on real WinHTTP sockets to a service on this computer.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;

const ANSWER: Duration = Duration::from_millis(400);

/// Three readers are all there may be, so tests with real ones take turns. The reader of the test before gives its
/// place back a moment after that test is over.
pub(super) fn alone() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let until = Instant::now() + CLOSE_WAIT * 4;
    while OUTSTANDING.load(Ordering::Acquire) != 0 {
        assert!(Instant::now() < until, "a reader of an earlier test never ended");
        thread::sleep(Duration::from_millis(5));
    }
    turn
}

/// The first connection.
pub(super) fn accepted(listener: &TcpListener) -> TcpStream {
    let (stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    stream
}

/// Reads the request for the upgrade, and gives the key that the answer has to prove.
pub(super) fn asked(stream: &mut TcpStream) -> String {
    let (mut request, mut byte) = (Vec::new(), [0]);
    while !request.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).unwrap();
        request.push(byte[0]);
        assert!(request.len() < 8192);
    }
    let request = String::from_utf8(request).unwrap();
    let key = request.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("sec-websocket-key").then(|| value.trim())
    });
    key.unwrap().into()
}

pub(super) fn answer(stream: &mut TcpStream, key: &str) {
    let key = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    let accept = STANDARD.encode(ring::digest::digest(
        &ring::digest::SHA1_FOR_LEGACY_USE_ONLY,
        key.as_bytes(),
    ));
    let answer = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    stream.write_all(answer.as_bytes()).unwrap();
}

fn upgraded(listener: &TcpListener) -> TcpStream {
    let mut stream = accepted(listener);
    let key = asked(&mut stream);
    answer(&mut stream, &key);
    stream
}

/// A connection, and the service's side of it.
fn pair() -> (WinHttpSocket, TcpStream) {
    pair_as(&Endpoint::openai())
}

fn pair_as(endpoint: &Endpoint) -> (WinHttpSocket, TcpStream) {
    pair_by(endpoint, &Bell::default())
}

fn pair_by(endpoint: &Endpoint, bell: &Bell) -> (WinHttpSocket, TcpStream) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let place = Place {
        host: "127.0.0.1".into(),
        port: listener.local_addr().unwrap().port(),
        flags: 0,
        answer: ANSWER,
        proxy: None,
    };
    let service = thread::spawn(move || upgraded(&listener));
    let key = Credential::new("x".repeat(16)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let socket = connect_to(place, endpoint, &key, deadline, &|| false, bell).unwrap();
    (socket, service.join().unwrap())
}

pub(super) fn wine() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    let ntdll = wide("ntdll.dll");
    // SAFETY: both names end with a zero, and the library is in every process.
    unsafe { GetProcAddress(GetModuleHandleW(ntdll.as_ptr()), c"wine_get_version".as_ptr().cast()).is_some() }
}

fn text(words: &str) -> Vec<u8> {
    [&[0x81, words.len() as u8], words.as_bytes()].concat()
}

/// One small frame from the app, unmasked.
fn frame(stream: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut head = [0; 6];
    stream.read_exact(&mut head).unwrap();
    assert_eq!(head[1] & 0x80, 0x80, "the app masks what it sends");
    let mut body = vec![0; usize::from(head[1] & 0x7F)];
    stream.read_exact(&mut body).unwrap();
    for (at, byte) in body.iter_mut().enumerate() {
        *byte ^= head[2 + at % 4];
    }
    (head[0] & 0x0F, body)
}

#[test]
fn a_quiet_connection_outlives_the_wait_for_its_upgrade() {
    let _alone = alone();
    let (mut socket, mut service) = pair();
    assert_eq!(socket.recv(Instant::now() + ANSWER * 3), Ok(None), "nobody said a word");
    socket.send("{}", Instant::now() + Duration::from_secs(1)).unwrap();
    assert_eq!(frame(&mut service), (1, b"{}".to_vec()));
    service.write_all(&text("{\"late\":1}")).unwrap();
    let late = socket.recv(Instant::now() + Duration::from_secs(5));
    assert_eq!(late, Ok(Some("{\"late\":1}".into())));
}

#[test]
fn an_end_that_the_service_never_answers_keeps_nothing_open() {
    let _alone = alone();
    let (mut socket, mut service) = pair();
    let kept = Arc::downgrade(&socket.socket);
    let began = Instant::now();
    socket.close();
    assert!(
        began.elapsed() < CLOSE_WAIT / 2,
        "nobody waits for the service's answer"
    );
    drop(socket);
    assert_eq!(frame(&mut service).0, 8, "the service is told");
    if wine() {
        // Its close does not cancel a receive as Windows documents, so there the service answers after all. The reader
        // and the close both wait for that answer there, and only one gets it. The other ends as the service hangs up.
        service.write_all(&[0x88, 0]).unwrap();
        service.shutdown(Shutdown::Write).unwrap();
        eprintln!("Not checked: a service that never answers. Wine cancels no receive.");
    }
    while kept.upgrade().is_some() {
        assert!(
            began.elapsed() < CLOSE_WAIT * 4,
            "a reader still waits, with its handles and its slot"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn gemini_closing_over_a_value_is_told_from_a_refused_key_and_from_any_other_end() {
    let _alone = alone();
    let ends = |endpoint: &Endpoint, code: u16| {
        let (mut socket, mut service) = pair_as(endpoint);
        let [high, low] = code.to_be_bytes();
        service.write_all(&[0x88, 4, high, low, b'n', b'o']).unwrap();
        socket.recv(Instant::now() + Duration::from_secs(5)).unwrap_err()
    };
    let gemini = Endpoint::gemini();
    assert_eq!(ends(&gemini, 1007), TransportFault::BadValue);
    assert_eq!(ends(&gemini, 1008), TransportFault::Refused);
    assert_eq!(ends(&gemini, 1011), TransportFault::Closed);
    // The others say it in a message of their own.
    assert_eq!(ends(&Endpoint::openai(), 1007), TransportFault::Closed);
}

/// Shorter than the waits here, so one that nobody ended shows.
const AT_ONCE: Duration = Duration::from_millis(1500);
const LONG: Duration = Duration::from_secs(5);

#[test]
fn a_wait_ends_at_once_for_a_message_a_ring_and_the_services_end() {
    let _alone = alone();
    let bell = Bell::default();
    let (mut socket, mut service) = pair_by(&Endpoint::openai(), &bell);
    assert!(socket.hears(&bell) && !socket.hears(&Bell::default()));
    let mut waited = |act: &mut (dyn FnMut() + Send)| {
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(100));
                act();
            });
            let began = Instant::now();
            let came = socket.recv(began + LONG);
            assert!(began.elapsed() < AT_ONCE, "it came after {:?}", began.elapsed());
            came
        })
    };
    let hello = Ok(Some("{\"n\":1}".into()));
    assert_eq!(waited(&mut || service.write_all(&text("{\"n\":1}")).unwrap()), hello);
    assert_eq!(waited(&mut || bell.ring()), Ok(None));
    let end = waited(&mut || service.write_all(&[0x88, 2, 0x03, 0xE8]).unwrap());
    assert_eq!(end, Err(TransportFault::Closed));
}

#[test]
fn a_burst_larger_than_the_queue_comes_whole_and_in_order_to_one_that_was_asleep() {
    let _alone = alone();
    let bell = Bell::default();
    let (mut socket, mut service) = pair_by(&Endpoint::openai(), &bell);
    let burst: Vec<u8> = (0..QUEUE * 5).flat_map(|n| text(&format!("{{\"n\":{n}}}"))).collect();
    let sender = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        service.write_all(&burst).unwrap();
        service
    });
    let began = Instant::now();
    let mut next = 0;
    while next < QUEUE * 5 {
        // A ring for a message that was taken already may end one wait for nothing.
        if let Some(message) = socket.recv(Instant::now() + LONG).unwrap() {
            assert_eq!(message, format!("{{\"n\":{next}}}"));
            next += 1;
        }
        assert!(began.elapsed() < LONG, "only {next} came");
    }
    drop(sender.join().unwrap());
}
