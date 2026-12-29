//! A stop while a connection is still being opened, on real WinHTTP calls to services on this computer that say nothing.
use super::super::realtime::connection::Cancel;
use super::aside::{Asker, Wait, LOOK};
use super::quiet::{accepted, alone, asked, wine};
use super::*;
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::windows::io::AsRawHandle;
use std::sync::atomic::AtomicU32;
use std::thread::{self, sleep, JoinHandle};

/// Long enough that a wait which nobody ended is seen, whatever else this computer does.
const LONG: Duration = Duration::from_secs(20);
const AT_ONCE: Duration = Duration::from_secs(1);
const A_WHILE: Duration = Duration::from_millis(100);

fn here() -> (TcpListener, u16) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

fn place(port: u16, flags: u32) -> Place {
    Place {
        host: "127.0.0.1".into(),
        port,
        flags,
        answer: Duration::from_secs(8),
        proxy: None,
    }
}

fn reach(
    place: Place,
    limit: Duration,
    cancelled: &dyn Fn() -> bool,
    bell: &Bell,
) -> Result<WinHttpSocket, TransportFault> {
    let key = Credential::new("x".repeat(16)).unwrap();
    connect_to(
        place,
        &Endpoint::openai(),
        &key,
        Instant::now() + limit,
        cancelled,
        bell,
    )
}

/// Stops the wait that `wait` begins a little later, and gives how it ended and how long after the stop.
fn stopped<T>(wait: impl FnOnce(&Cancel) -> Result<T, TransportFault>) -> (Result<T, TransportFault>, Duration) {
    let cancel = Cancel::default();
    let stop = cancel.clone();
    let stopper = thread::spawn(move || {
        sleep(A_WHILE);
        let at = Instant::now();
        stop.cancel();
        at
    });
    let came = wait(&cancel);
    let end = Instant::now();
    (came, end.saturating_duration_since(stopper.join().unwrap()))
}

fn stopped_at(place: Place) -> Duration {
    let (came, late) = stopped(|cancel| reach(place, LONG, &|| cancel.is_cancelled(), cancel.bell()));
    assert_eq!(came.err(), Some(TransportFault::Closed));
    assert!(late < AT_ONCE, "it came {late:?} after the stop");
    late
}

/// Takes one connection and says nothing. It hangs up when it is told to, and then gives what it was sent.
fn silent(listener: TcpListener) -> (JoinHandle<Vec<u8>>, mpsc::Sender<()>) {
    let (hang_up, end) = mpsc::channel();
    let service = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = end.recv();
        stream.set_nonblocking(true).unwrap();
        let (mut seen, mut part) = (Vec::new(), [0; 4096]);
        while let Ok(count) = stream.read(&mut part) {
            if count == 0 {
                break;
            }
            seen.extend(&part[..count]);
        }
        seen
    });
    (service, hang_up)
}

/// All that comes on `stream` until its end. A close is answered, and then this side hangs up first, as a service does.
fn rest(mut stream: TcpStream) -> Vec<u8> {
    let (mut seen, mut part) = (Vec::new(), [0; 4096]);
    loop {
        match stream.read(&mut part) {
            Ok(0) => return seen,
            Ok(count) => {
                seen.extend(&part[..count]);
                // Its head, its mask and what it holds.
                if seen[0] == 0x88
                    && seen
                        .get(1)
                        .is_some_and(|size| seen.len() >= 6 + usize::from(size & 0x7F))
                {
                    let _ = stream.write_all(&[0x88, 0]);
                    let _ = stream.shutdown(Shutdown::Write);
                }
            }
            Err(error) if matches!(error.kind(), ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted) => {
                return seen;
            }
            Err(error) => panic!("the connection is still open: {error}"),
        }
    }
}

#[test]
fn a_stop_ends_the_wait_at_once_at_every_step_of_an_opening() {
    let _alone = alone();
    // A lookup that takes long. The real one is within the same call as the connect.
    let (end, ended) = mpsc::channel::<()>();
    let (came, late) = stopped(|cancel| {
        let cancelled = || cancel.is_cancelled();
        let wait = Wait {
            deadline: Instant::now() + LONG,
            cancelled: &cancelled,
            bell: cancel.bell(),
        };
        wait.on(move |_slot, asker| {
            asker.may_go_on()?;
            let _ = ended.recv();
            asker.done(())
        })
    });
    assert_eq!(came, Err(TransportFault::Closed));
    assert!(late < AT_ONCE, "it came {late:?} after the stop");
    drop(end);

    // Nobody takes the connection, and the line for it is full.
    let (listener, port) = here();
    let there = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut line = Vec::new();
    while let Ok(stream) = TcpStream::connect_timeout(&there, Duration::from_millis(200)) {
        line.push(stream);
        assert!(line.len() < 5000);
    }
    stopped_at(place(port, 0));
    drop((line, listener));

    // It is taken, but the TLS handshake is never answered, by the service itself and by one behind a proxy.
    let (listener, port) = here();
    let (service, hang_up) = silent(listener);
    stopped_at(place(port, FLAG_SECURE));
    drop(hang_up);
    assert_eq!(
        service.join().unwrap().get(..2),
        Some(&[0x16, 3][..]),
        "only the handshake began"
    );
    let (listener, port) = here();
    let (proxy, hang_up) = silent(listener);
    stopped_at(Place {
        host: "service.test".into(),
        proxy: Some(Proxy::here(port)),
        ..place(HTTPS_PORT, FLAG_SECURE)
    });
    drop(hang_up);
    assert!(proxy.join().unwrap().starts_with(b"CONNECT service.test:443 "));

    // The upgrade is never answered.
    let (listener, port) = here();
    let (service, hang_up) = silent(listener);
    stopped_at(place(port, 0));
    drop(hang_up);
    let seen = service.join().unwrap();
    assert!(seen.starts_with(b"GET ") && seen.ends_with(b"\r\n\r\n"));
}

#[test]
fn hands_that_ring_no_bell_end_the_wait_too_and_so_does_the_deadline() {
    let _alone = alone();
    let (listener, port) = here();
    let (service, hang_up) = silent(listener);
    let began = Instant::now();
    let moved = || began.elapsed() >= A_WHILE;
    let came = reach(place(port, 0), LONG, &moved, &Bell::default());
    assert_eq!(came.err(), Some(TransportFault::Closed));
    assert!(began.elapsed() < A_WHILE + LOOK + AT_ONCE);
    drop(hang_up);
    service.join().unwrap();

    let (listener, port) = here();
    let (service, hang_up) = silent(listener);
    let began = Instant::now();
    let came = reach(place(port, FLAG_SECURE), A_WHILE, &|| false, &Bell::default());
    assert_eq!(came.err(), Some(TransportFault::Timeout));
    assert!((A_WHILE..A_WHILE + AT_ONCE).contains(&began.elapsed()));
    drop(hang_up);
    service.join().unwrap();
}

#[test]
fn a_connection_that_stands_after_the_stop_is_dropped_with_nothing_sent_on_it() {
    let _alone = alone();
    let (listener, port) = here();
    let (go, answer) = mpsc::channel::<()>();
    let service = thread::spawn(move || {
        let mut stream = accepted(&listener);
        let key = asked(&mut stream);
        answer.recv().unwrap();
        super::quiet::answer(&mut stream, &key);
        rest(stream)
    });
    stopped_at(place(port, 0));
    go.send(()).unwrap();
    assert!(service.join().unwrap().is_empty());
}

#[test]
fn a_stop_at_the_very_moment_the_connection_stands_leaves_none_open() {
    let _alone = alone();
    let (mut before, mut after) = (0, 0);
    for round in 0..40u64 {
        let (listener, port) = here();
        let cancel = Cancel::default();
        let stop = cancel.clone();
        let service = thread::spawn(move || {
            let mut stream = accepted(&listener);
            let key = asked(&mut stream);
            super::quiet::answer(&mut stream, &key);
            // Around the time that the other side needs to take the answer.
            let wait = Instant::now();
            while wait.elapsed() < Duration::from_micros(round * 100) {
                std::hint::spin_loop();
            }
            stop.cancel();
            rest(stream)
        });
        let came = reach(place(port, 0), LONG, &|| cancel.is_cancelled(), cancel.bell());
        let opened = came.map(drop);
        let seen = service.join().unwrap_or_else(|_| panic!("round {round}: {opened:?}"));
        match opened {
            Ok(()) => {
                after += 1;
                assert_eq!(
                    seen.first(),
                    Some(&0x88),
                    "the stop came after it, so it was closed in the usual way"
                );
            }
            Err(fault) => {
                before += 1;
                assert_eq!(fault, TransportFault::Closed);
                assert!(seen.is_empty(), "something was sent on it");
            }
        }
    }
    eprintln!("Stopped before it was handed over: {before}, after: {after}.");
}

#[test]
fn a_result_that_comes_with_the_stop_is_not_used() {
    let _alone = alone();
    struct Told(Arc<AtomicU32>);
    impl Drop for Told {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::AcqRel);
        }
    }
    let (gone, stop) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicBool::new(false)));
    let (told, last) = (Told(gone.clone()), stop.clone());
    let cancelled = || stop.load(Ordering::Acquire);
    let wait = Wait {
        deadline: Instant::now() + LONG,
        cancelled: &cancelled,
        bell: &Bell::default(),
    };
    let came = wait.on(move |_slot, asker| {
        last.store(true, Ordering::Release);
        asker.done(told)
    });
    assert_eq!(came.err(), Some(TransportFault::Closed));
    let until = Instant::now() + LONG;
    while gone.load(Ordering::Acquire) == 0 {
        assert!(Instant::now() < until);
        sleep(Duration::from_millis(5));
    }
}

#[test]
fn work_that_nobody_waits_for_takes_no_further_step_and_there_is_never_more_than_three() {
    let _alone = alone();
    let steps = Arc::new(AtomicU32::new(0));
    let begin = |cancel: &Cancel, end: mpsc::Receiver<()>, deadline: Instant| {
        let steps = steps.clone();
        let cancelled = || cancel.is_cancelled();
        let wait = Wait {
            deadline,
            cancelled: &cancelled,
            bell: cancel.bell(),
        };
        wait.on(move |_slot, asker| {
            asker.may_go_on()?;
            steps.fetch_add(1, Ordering::AcqRel);
            let _ = end.recv();
            asker.may_go_on()?;
            steps.fetch_add(100, Ordering::AcqRel);
            asker.done(())
        })
    };
    let ends: Vec<_> = (0..3)
        .map(|_| {
            let (end, ended) = mpsc::channel();
            let (came, late) = stopped(|cancel| begin(cancel, ended, Instant::now() + LONG));
            assert_eq!(came, Err(TransportFault::Closed));
            assert!(late < AT_ONCE);
            end
        })
        .collect();
    assert_eq!(steps.load(Ordering::Acquire), 3);
    assert_eq!(OUTSTANDING.load(Ordering::Acquire), 3);
    // The next one waits for a place. A stop and the deadline end that wait as well, and it never began.
    let (_end, ended) = mpsc::channel();
    let (came, late) = stopped(|cancel| begin(cancel, ended, Instant::now() + LONG));
    assert!(came == Err(TransportFault::Closed) && late < AT_ONCE);
    let (_end, ended) = mpsc::channel();
    let came = begin(&Cancel::default(), ended, Instant::now() + A_WHILE);
    assert_eq!(came, Err(TransportFault::Timeout));
    assert_eq!(steps.load(Ordering::Acquire), 3);
    // One place comes free, and it goes on.
    let (end, ended) = mpsc::channel();
    drop(end);
    let mut ends = ends.into_iter();
    drop(ends.next());
    assert_eq!(begin(&Cancel::default(), ended, Instant::now() + LONG), Ok(()));
    drop(ends);
    let until = Instant::now() + LONG;
    while OUTSTANDING.load(Ordering::Acquire) != 0 {
        assert!(Instant::now() < until);
        sleep(Duration::from_millis(5));
    }
    assert_eq!(
        steps.load(Ordering::Acquire),
        104,
        "three were left behind and one was finished"
    );
}

/// The highest of some new handles. Wine tells no count, but gives out the lowest free one.
fn highest() -> u32 {
    let own = std::env::current_exe().unwrap();
    let new: Vec<_> = (0..64).map(|_| std::fs::File::open(&own).unwrap()).collect();
    new.iter()
        .map(|file| file.as_raw_handle() as usize as u32 / 4)
        .max()
        .unwrap()
}

/// The threads and the handles of this process.
fn held() -> (usize, u32) {
    use windows_sys::Win32::System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
        },
        Threading::{GetCurrentProcess, GetProcessHandleCount},
    };
    let mut handles = 0;
    // SAFETY: the handle of this process itself, and a live u32.
    assert_ne!(unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut handles) }, 0);
    if wine() {
        handles = highest();
    }
    assert!(handles > 0);
    // SAFETY: plain integers. The snapshot is closed below.
    let list = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut threads = 0;
    // SAFETY: an open snapshot and a live entry that names its size.
    let mut more = unsafe { Thread32First(list, &mut entry) };
    while more != 0 {
        threads += usize::from(entry.th32OwnerProcessID == std::process::id());
        // SAFETY: as above.
        more = unsafe { Thread32Next(list, &mut entry) };
    }
    // SAFETY: the snapshot from above, closed once.
    unsafe { windows_sys::Win32::Foundation::CloseHandle(list) };
    assert!(threads > 0);
    (threads, handles)
}

#[test]
fn many_stops_in_a_row_leave_no_thread_and_no_handle() {
    let _alone = alone();
    let stop_one = || {
        let (listener, port) = here();
        let (service, hang_up) = silent(listener);
        let began = Instant::now();
        let soon = || began.elapsed() > Duration::from_millis(20);
        let came = reach(place(port, 0), LONG, &soon, &Bell::default());
        assert_eq!(came.err(), Some(TransportFault::Closed));
        drop(hang_up);
        service.join().unwrap();
    };
    // What the system keeps after the first ones is no growth.
    (0..5).for_each(|_| stop_one());
    let (threads, handles) = held();
    (0..60).for_each(|_| stop_one());
    // The tests beside this one come and go meanwhile, but one left behind by every second stop would show.
    let until = Instant::now() + LONG;
    loop {
        let now = held();
        if now.0 < threads + 30 && now.1 < handles + 30 {
            break eprintln!("Before 60 stops: {threads} threads, {handles} handles. After: {now:?}.");
        }
        assert!(Instant::now() < until, "{now:?} after {:?}", (threads, handles));
        sleep(Duration::from_millis(50));
    }
}

#[test]
fn work_that_fails_without_a_word_ends_the_wait() {
    let _alone = alone();
    let bell = Bell::default();
    let wait = Wait {
        deadline: Instant::now() + LONG,
        cancelled: &|| false,
        bell: &bell,
    };
    let began = Instant::now();
    let came = wait.on(|_slot, _asker: &Asker<()>| panic!("synthetic"));
    assert_eq!(came, Err(TransportFault::Failed));
    assert!(began.elapsed() < AT_ONCE);
}
