//! Bounded stdio and authenticated local socket. Each side dispatches one complete frame at a time.
//! A new connection can never inherit a queued reply from a previous one.
use super::line::Line;
use super::{Dispatcher, End};
use serde::Deserialize;
use socket2::{Domain, Socket, Type};
use std::borrow::Cow;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(3);
const LIMIT: u64 = 256 * 1024;
// The SDK permits 8 MiB of content. Leave room for the surrounding step reply.
const DRIVE_REPLY: u64 = 8 * 1024 * 1024 + 64 * 1024;
/// Its name for the folder of its files.
pub(super) const APP: &str = "com.jirawatp.vayun";
pub(super) const UNAVAILABLE: &str = "Vayun is not running, or MCP is off in Settings";
const REFUSED: &str = "Vayun refused the connection. Restart it or re-enable MCP in Settings.";

pub(super) enum Input<'a> {
    Client(&'a [u8]),
    Opened(Result<Link, &'static str>),
    App(u64, &'a [u8]),
    Closed(u64),
}

// Release large buffers after use so an idle client doesn't retain a screenshot.
fn line<'a>(reader: &mut impl BufRead, max: u64, bytes: &'a mut Vec<u8>) -> Option<&'a [u8]> {
    bytes.clear();
    if bytes.capacity() > 8192 {
        *bytes = Vec::new();
    }
    reader.take(max).read_until(b'\n', bytes).ok()?;
    bytes.ends_with(b"\n").then_some(bytes)
}

// Dispatch directly from the existing reader buffer when a frame fits.
// Fragmented messages still have the full byte limit, including the newline.
// No buffer is kept across calls for large replies such as window images.
fn frames<E>(reader: &mut impl BufRead, max: u64, mut send: impl FnMut(&[u8]) -> Result<(), E>) -> Result<(), E> {
    let mut overflow = Vec::new();
    loop {
        let bytes = match reader.fill_buf() {
            Ok([]) => break,
            Ok(data) => data,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        if let Some(i) = bytes.iter().take(max as usize).position(|b| *b == b'\n') {
            send(&bytes[..=i])?;
            reader.consume(i + 1);
            continue;
        }
        if bytes.len() as u64 >= max {
            break;
        }
        if let Some(frame) = line(reader, max, &mut overflow) {
            send(frame)?;
            if overflow.capacity() > 8192 {
                overflow = Vec::new();
            }
        } else {
            break;
        }
    }
    Ok(())
}

/// The client's side, for the main thread: its return ends the process, whatever the other side waits for then.
pub(super) fn client_side<W: Write>(owner: &Dispatcher<W>) -> Result<(), End> {
    let mut source = io::stdin().lock();
    frames(&mut source, LIMIT, |bytes| owner.client(bytes))?;
    owner.close()
}

pub(super) fn write(mut writer: impl Write, message: &impl serde::Serialize) -> io::Result<()> {
    // Most step frames slightly exceed serde_json's default initial capacity.
    let mut bytes = Vec::with_capacity(256);
    serde_json::to_writer(&mut bytes, message)?;
    bytes.push(b'\n');
    writer.write_all(&bytes)?;
    writer.flush()
}

#[derive(Deserialize)]
struct Endpoint<'a> {
    port: u16,
    #[serde(borrow)]
    token: Cow<'a, str>,
}

fn explicit_path(file: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    // Match the desktop app. A missing override must not silently select
    // another running profile. An explicitly empty file path fails closed.
    file.or_else(|| home.filter(|s| !s.as_os_str().is_empty()).map(|p| p.join("mcp.json")))
}

// Only the override is process-scoped. Windows resolves the default roaming
// folder on demand, like the desktop app. Never open the file for discovery.
static OVERRIDE: std::sync::LazyLock<Option<PathBuf>> = std::sync::LazyLock::new(|| {
    explicit_path(
        std::env::var_os("VAYUN_MCP_FILE").map(PathBuf::from),
        std::env::var_os(crate::dev_home::VARIABLE).map(PathBuf::from),
    )
});

// One bounded buffer, including a byte to distinguish exact EOF from
// truncation. A short file read alone is not evidence of EOF.
fn read_endpoint(mut file: impl Read, data: &mut [u8; 4097]) -> io::Result<&[u8]> {
    let mut used = 0;
    while used < data.len() {
        match file.read(&mut data[used..]) {
            Ok(0) => return Ok(&data[..used]),
            Ok(n) => used += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::InvalidData.into())
}

/// The folder of the app that answered last. Its settings are there too.
static FOLDER: Mutex<Option<PathBuf>> = Mutex::new(None);

#[cfg(windows)]
pub(super) fn app_folder() -> Option<PathBuf> {
    FOLDER.lock().ok()?.clone()
}

/// Where that folder is unless somebody moved it. The shell knows for sure, but it brings the libraries of the screen.
fn usual_folder() -> Option<PathBuf> {
    #[cfg(windows)]
    return Some(super::scrub::profile_directory()?.join("AppData/Roaming").join(APP));
    #[cfg(not(windows))]
    None
}

/// Tries the usual folder first. Only a login that works proves it, so after any problem the system has its say.
fn find<T>(
    usual: Option<PathBuf>,
    known: impl FnOnce() -> Option<PathBuf>,
    mut login: impl FnMut(&Path) -> Result<T, &'static str>,
) -> Result<(T, PathBuf), &'static str> {
    let mut problem = UNAVAILABLE;
    if let Some(folder) = &usual {
        match login(&folder.join("mcp.json")) {
            Ok(link) => return Ok((link, folder.clone())),
            Err(reason) => problem = reason,
        }
    }
    let folder = known().filter(|folder| usual.as_ref() != Some(folder)).ok_or(problem)?;
    Ok((login(&folder.join("mcp.json"))?, folder))
}

fn endpoint<'a>(path: &Path, data: &'a mut [u8; 4097]) -> Option<Endpoint<'a>> {
    let file = timed!(ENDPOINT_OPEN, std::fs::File::open(path)).ok()?;
    let data = timed!(ENDPOINT_READ, read_endpoint(&file, data)).ok()?;
    let ep: Endpoint = timed!(ENDPOINT_JSON, serde_json::from_slice(data)).ok()?;
    (ep.port != 0 && !ep.token.is_empty()).then_some(ep)
}

pub(super) struct Link {
    line: Arc<Line>,
    pub(super) generation: u64,
    pub(super) cancel_capture: bool,
}

/// How long a read may wait.
enum Limit<'a, W> {
    Login(Instant),
    /// The owner says so, before each wait.
    Owner(&'a Dispatcher<W>),
}

struct Reader<'a, W> {
    line: Arc<Line>,
    limit: Limit<'a, W>,
}

impl<W: Write> Read for Reader<'_, W> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let over = |_| io::ErrorKind::ConnectionAborted.into();
        match self.limit {
            Limit::Login(deadline) => self.line.read(bytes, || {
                remaining(deadline).map_err(|_| io::ErrorKind::TimedOut)?;
                Ok(Some(deadline))
            }),
            Limit::Owner(owner) => {
                let size = self.line.read(bytes, || owner.due().map_err(over))?;
                // A long answer that keeps coming must not hold up a limit. A whole one is looked at first, and so is
                // the end of the connection.
                if size != 0 && !bytes[..size].contains(&b'\n') {
                    owner.due().map_err(over)?;
                }
                Ok(size)
            }
        }
    }
}

/// Prepare Winsock during process startup. No address, file access or connection before a tool call.
fn prepare() -> Option<Socket> {
    #[cfg(feature = "mcp-profiler")]
    let _span = super::profile::SOCKET.span();
    let socket = Socket::new(Domain::IPV4, Type::STREAM, None).ok()?;
    socket.set_tcp_nodelay(true).ok()?;
    Some(socket)
}

/// The app's side: one thread for the lifetime of this process. It opens each connection, reads it and keeps the
/// limits of what waits for an answer. No polling while idle. The client's side stays free for the end of its input
/// and for a cancellation, also during a login.
pub(super) fn app_side<W: Write + Send + 'static>(
    owner: Arc<Dispatcher<W>>,
    drive: bool,
    requests: Receiver<u64>,
) -> io::Result<()> {
    std::thread::Builder::new().spawn(move || {
        let end = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| connections(&owner, drive, &requests)));
        // The main thread reads the client and cannot be woken. It ends the process itself once the input is closed.
        if !matches!(end, Ok(End::Closed)) {
            #[cfg(feature = "mcp-profiler")]
            let _ = super::profile::report();
            std::process::exit(1);
        }
    })?;
    Ok(())
}

/// Returns when either side has ended the work.
fn connections<W: Write>(owner: &Dispatcher<W>, drive: bool, requests: &Receiver<u64>) -> End {
    // Let discovery on stdin proceed while this thread initializes Winsock.
    // Only this thread ever owns or consumes the socket.
    let mut socket = prepare();
    let max = if drive { DRIVE_REPLY } else { LIMIT };
    // Nothing has a limit without a connection, so this wait needs no end.
    while let Ok(generation) = requests.recv() {
        #[cfg(feature = "mcp-profiler")]
        super::profile::OPEN.finish(&super::profile::WAKE);
        let deadline = Instant::now() + TIMEOUT;
        let done = match timed!(OPEN_TOTAL, Link::open(generation, socket.take(), deadline)) {
            Ok((link, reader)) => connected(owner, link, reader, max),
            Err(reason) => owner.app(Input::Opened(Err(reason))),
        };
        if let Err(end) = done {
            return end;
        }
    }
    End::Failed
}

fn connected<'a, W: Write>(
    owner: &'a Dispatcher<W>,
    link: Link,
    reader: BufReader<Reader<'a, W>>,
    max: u64,
) -> Result<(), End> {
    let generation = link.generation;
    owner.app(Input::Opened(Ok(link)))?;
    listen(owner, generation, reader, max)
}

/// Reads the app until the connection ends.
fn listen<'a, W: Write>(
    owner: &'a Dispatcher<W>,
    generation: u64,
    mut reader: BufReader<Reader<'a, W>>,
    max: u64,
) -> Result<(), End> {
    reader.get_mut().limit = Limit::Owner(owner);
    frames(&mut reader, max, |bytes| owner.app(Input::App(generation, bytes)))?;
    owner.app(Input::Closed(generation))
}

impl Link {
    /// A connection that is already open and logged in.
    #[cfg(test)]
    pub(super) fn over(stream: std::net::TcpStream) -> Self {
        Self {
            line: Arc::new(Line::new(stream).unwrap()),
            generation: 1,
            cancel_capture: false,
        }
    }

    fn open<'a, W: Write>(
        generation: u64,
        mut socket: Option<Socket>,
        deadline: Instant,
    ) -> Result<(Self, BufReader<Reader<'a, W>>), &'static str> {
        let mut login = |path: &Path| Self::login(generation, path, socket.take(), deadline);
        if let Some(path) = OVERRIDE.as_ref() {
            return login(path);
        }
        let (link, folder) = find(usual_folder(), || Some(dirs::data_dir()?.join(APP)), login)?;
        *FOLDER.lock().map_err(|_| UNAVAILABLE)? = Some(folder);
        Ok(link)
    }

    fn login<'a, W: Write>(
        generation: u64,
        path: &Path,
        socket: Option<Socket>,
        deadline: Instant,
    ) -> Result<(Self, BufReader<Reader<'a, W>>), &'static str> {
        let mut data = [0; 4097];
        let ep = endpoint(path, &mut data).ok_or(UNAVAILABLE)?;
        let addr = std::net::SocketAddr::from((Ipv4Addr::LOCALHOST, ep.port));
        let socket = socket.or_else(prepare).ok_or(UNAVAILABLE)?;
        timed!(TCP, socket.connect_timeout(&addr.into(), remaining(deadline)?)).map_err(|_| UNAVAILABLE)?;
        let mut link = Self {
            line: Arc::new(Line::new(socket.into()).map_err(|_| UNAVAILABLE)?),
            generation,
            cancel_capture: false,
        };
        let line = link.line.clone();
        let socket = &line.stream;
        socket
            .set_write_timeout(Some(remaining(deadline)?))
            .map_err(|_| UNAVAILABLE)?;
        #[derive(serde::Serialize)]
        struct Login<'a> {
            token: &'a str,
        }
        timed!(LOGIN, write(socket, &Login { token: &ep.token })).map_err(|_| UNAVAILABLE)?;
        drop(ep);
        let mut reader = BufReader::new(Reader {
            line: link.line.clone(),
            limit: Limit::Login(deadline),
        });
        link.cancel_capture = timed!(HELLO, read_hello(&mut reader, || remaining(deadline).map(drop)))?;
        if Instant::now() >= deadline {
            return Err(REFUSED);
        }
        Ok((link, reader))
    }

    pub(super) fn send(&self, message: &impl serde::Serialize) -> io::Result<()> {
        write(&self.line.stream, message)
    }

    /// A limit is sooner than the app's side knows.
    pub(super) fn ring(&self) {
        self.line.ring();
    }
}

fn check_hello(line: &[u8]) -> Result<bool, &'static str> {
    if line.strip_suffix(b"\n") == Some(crate::remote::HELLO.as_bytes()) {
        return Ok(false);
    }
    let super::rpc::Frame(hello) = serde_json::from_slice(line).map_err(|_| REFUSED)?;
    (hello.get("dir").is_none() && hello["type"] == "hello")
        .then_some(hello["cancel_capture"] == true)
        .ok_or(REFUSED)
}

// Parse the common single-read greeting in place. A fragmented greeting
// retains its original byte limit and deadline, including the newline.
fn read_hello(
    reader: &mut impl BufRead,
    mut arm: impl FnMut() -> Result<(), &'static str>,
) -> Result<bool, &'static str> {
    let mut pending = Vec::new();
    loop {
        arm()?;
        let bytes = reader.fill_buf().map_err(|_| REFUSED)?;
        let newline = bytes.iter().position(|b| *b == b'\n');
        let end = newline.map_or(bytes.len(), |i| i + 1);
        if end == 0 || pending.len() + end > 4096 {
            return Err(REFUSED);
        }
        if newline.is_some() {
            let whole = if pending.is_empty() {
                &bytes[..end]
            } else {
                pending.extend_from_slice(&bytes[..end]);
                &pending
            };
            let cancel_capture = timed!(HELLO_JSON, check_hello(whole))?;
            reader.consume(end);
            return Ok(cancel_capture);
        }
        pending.extend_from_slice(bytes);
        reader.consume(end);
    }
}

fn remaining(deadline: Instant) -> Result<Duration, &'static str> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or(UNAVAILABLE)
}

impl Drop for Link {
    fn drop(&mut self) {
        self.line.close();
    }
}

#[cfg(test)]
mod tests {
    use super::super::{scrub::Scrubber, Server};
    use super::*;
    use serde_json::{json, Value};
    use std::net::TcpStream;

    /// A connection that is open on both sides, and this process's reader of it.
    fn pair() -> (Link, BufReader<Reader<'static, Vec<u8>>>, TcpStream) {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let link = Link::over(TcpStream::connect(listener.local_addr().unwrap()).unwrap());
        let (peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let reader = reader(&link);
        (link, reader, peer)
    }

    fn reader<'a, W: Write>(link: &Link) -> BufReader<Reader<'a, W>> {
        BufReader::new(Reader {
            line: link.line.clone(),
            limit: Limit::Login(Instant::now()),
        })
    }

    fn owner() -> Dispatcher<Vec<u8>> {
        let (open, _requests) = std::sync::mpsc::sync_channel(1);
        Dispatcher::new(Server::new(open, Vec::new(), Scrubber::fixture()))
    }

    fn call(id: u64, tool: &str, arguments: Value) -> Vec<u8> {
        let rpc = json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":tool,"arguments":arguments}});
        format!("{rpc}\n").into_bytes()
    }

    /// Runs `client` while another thread reads the app, and returns how that thread ended.
    fn beside(owner: &Dispatcher<Vec<u8>>, client: impl FnOnce(TcpStream)) -> Result<(), End> {
        let (link, reader, peer) = pair();
        {
            let mut state = owner.lock().unwrap();
            state.server.phase = super::super::Phase::Ready;
            state.server.first = Some((json!("first"), super::super::rpc::Tool::Status));
        }
        std::thread::scope(|scope| {
            let app = scope.spawn(|| connected(owner, link, reader, LIMIT));
            client(peer);
            app.join().unwrap()
        })
    }

    fn until(mut what: impl FnMut() -> bool) {
        let limit = Instant::now() + Duration::from_secs(5);
        while !what() {
            assert!(Instant::now() < limit);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn opened(owner: &Dispatcher<Vec<u8>>) {
        until(|| owner.lock().unwrap().server.link.is_some());
    }

    #[test]
    fn the_end_of_the_input_retires_the_connection_even_while_the_other_side_waits_on_it() {
        let owner = owner();
        let end = beside(&owner, |mut peer| {
            opened(&owner);
            owner.close().unwrap();
            assert_eq!(peer.read(&mut [0; 1]).unwrap(), 0);
        });
        assert_eq!(end, Err(End::Closed));
        assert!(owner.0.lock().unwrap().server.link.is_none());
        assert_eq!(owner.client(b"{}\n"), Err(End::Closed));
        assert_eq!(owner.close(), Err(End::Closed));
    }

    #[test]
    fn a_start_that_a_silent_app_does_not_answer_ends_on_time() {
        let owner = owner();
        let deadline = Instant::now() + Duration::from_millis(80);
        owner.lock().unwrap().server.run = Some(super::super::Run {
            id: json!(1),
            task: None,
            wait: true,
            begin_mode: None,
            deadline,
        });
        let end = beside(&owner, |mut peer| assert_eq!(peer.read(&mut [0; 1]).unwrap(), 0));
        assert!(Instant::now() >= deadline);
        assert_eq!(end, Ok(()));
        let state = owner.lock().unwrap();
        assert!(state.server.run.is_none() && state.server.link.is_none());
        let told = String::from_utf8_lossy(&state.server.writer).into_owned();
        assert!(told.contains(super::super::TIMEOUT), "{told}");
    }

    #[test]
    fn an_answer_that_keeps_coming_does_not_hold_up_a_limit() {
        let owner = owner();
        owner.lock().unwrap().server.stop = Some((json!(1), Instant::now() + Duration::from_millis(80)));
        let end = beside(&owner, |mut peer| {
            opened(&owner);
            until(|| {
                peer.write_all(b" ").unwrap();
                owner.lock().unwrap().server.stop.is_none()
            });
        });
        assert_eq!(end, Ok(()));
    }

    #[test]
    fn a_client_that_reads_no_more_is_a_failure_and_not_the_end_of_its_input() {
        struct Gone;
        impl Write for Gone {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let (link, _, _peer) = pair();
        let reader = reader(&link);
        let (open, _requests) = std::sync::mpsc::sync_channel(1);
        let mut server = Server::new(open, Gone, Scrubber::fixture());
        server.link = Some(link);
        server.stop = Some((json!(1), Instant::now() + Duration::from_millis(20)));
        let owner = Dispatcher::new(server);
        // The answer at the limit has nobody to go to. Only a failure ends the process.
        assert_eq!(listen(&owner, 1, reader, LIMIT), Err(End::Failed));
        assert_eq!(owner.client(b"{}\n"), Err(End::Failed));
    }

    #[test]
    fn the_end_of_the_connection_comes_before_a_limit_that_has_passed() {
        let (link, _, peer) = pair();
        let reader = reader(&link);
        drop(peer);
        assert_eq!(link.line.stream.peek(&mut [0; 1]).unwrap(), 0);
        let owner = owner();
        {
            let mut state = owner.lock().unwrap();
            state.server.state.accepted("a");
            state.server.link = Some(link);
            state.server.stop = Some((json!(1), Instant::now()));
        }
        assert_eq!(listen(&owner, 1, reader, LIMIT), Ok(()));
        let told = String::from_utf8_lossy(&owner.lock().unwrap().server.writer).into_owned();
        assert!(told.contains(r#""phase":"lost""#), "{told}");
    }

    #[test]
    fn only_a_limit_before_the_next_look_wakes_the_side_that_waits() {
        let owner = owner();
        let (link, _, _peer) = pair();
        let line = link.line.clone();
        {
            let mut state = owner.lock().unwrap();
            state.server.phase = super::super::Phase::Ready;
            state.server.link = Some(link);
        }
        let looks = std::sync::atomic::AtomicUsize::new(0);
        let seen = || looks.load(std::sync::atomic::Ordering::SeqCst);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let end = line.read(&mut [0; 8], || {
                    let next = owner.due().map_err(|_| io::ErrorKind::ConnectionAborted)?;
                    looks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Ok(next)
                });
                // The end of the link: Unix has no bytes, Windows an error.
                assert!(!matches!(end, Ok(1..)));
            });
            until(|| seen() == 1);
            for id in 1..=3 {
                owner
                    .client(&call(id, "run_task", json!({"text":"x","mode":"dry"})))
                    .unwrap();
                until(|| seen() == 2);
                // The alarm of the first request serves the later ones.
                std::thread::sleep(Duration::from_millis(30));
                assert_eq!(seen(), 2);
                owner.lock().unwrap().server.run = None;
            }
            owner.close().unwrap();
        });
        assert_eq!(seen(), 2);
    }

    #[test]
    fn an_old_alarm_gives_way_to_the_limit_that_is_left() {
        let owner = owner();
        assert_eq!(owner.due(), Ok(None));
        let (soon, later) = (Instant::now() + TIMEOUT, Instant::now() + 2 * TIMEOUT);
        let set = |alarm, stop: Option<Instant>| {
            let mut state = owner.lock().unwrap();
            state.alarm = alarm;
            state.server.stop = stop.map(|at| (json!(1), at));
        };
        for (alarm, stop, next) in [
            (None, Some(later), Some(later)),
            (Some(soon), Some(later), Some(soon)),
            (Some(later), Some(soon), Some(soon)),
            (Some(soon), None, Some(soon)),
            (Some(Instant::now()), Some(later), Some(later)),
            (Some(Instant::now()), None, None),
        ] {
            set(alarm, stop);
            assert_eq!(owner.due(), Ok(next));
        }
    }

    #[test]
    fn capture_cancellation_uses_the_outstanding_step_only_on_capable_links() {
        use super::super::drive::Request;
        for enabled in [false, true] {
            for expired in [false, true] {
                let (mut link, _, mut peer) = pair();
                link.cancel_capture = enabled;
                let (open, _requests) = std::sync::mpsc::sync_channel(1);
                let mut server = Server::new(open, Vec::new(), Scrubber::fixture());
                server.link = Some(link);
                server.state.accepted("t6");
                server.drive.accept("t6", "act");
                server.app(json!({"dir":"event","type":"thinking","task":"t6"})).unwrap();
                server.drive_call(&json!(7), Request::Observe("Display".into())).unwrap();
                server.cancel(&json!(8)).unwrap();
                if expired {
                    server.expire_drive(server.drive.deadline().unwrap()).unwrap();
                } else {
                    server.cancel(&json!(7)).unwrap();
                }
                server.cancel(&json!(7)).unwrap();
                drop(server);

                let mut wire = String::new();
                peer.read_to_string(&mut wire).unwrap();
                let mut frames = wire.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
                let step = frames.next().unwrap();
                assert_eq!(step["type"], "step");
                assert_eq!(step.get("cancel_capture").map(|v| v == true), enabled.then_some(true));
                if enabled {
                    let cancel = include_str!("../../../protocol/mcp-frame.jsonl").lines().nth(2).unwrap();
                    let mut expected: Value = serde_json::from_str(cancel).unwrap();
                    expected["id"] = step["id"].clone();
                    assert_eq!(frames.next(), Some(expected));
                }
                assert_eq!(frames.next(), None);
            }
        }
    }

    #[test]
    fn hello_preserves_buffered_events_and_rearms_on_fragments() {
        for cap in [1, 7, 4096, 8192] {
            let line = format!("{}{}\nnext\n", r#"{"type":"hello"}"#, " ".repeat(4096 - 17));
            let mut reader = BufReader::with_capacity(cap, line.as_bytes());
            let mut reads = 0;
            read_hello(&mut reader, || {
                reads += 1;
                Ok(())
            })
            .unwrap();
            assert_eq!(reads, 4096_usize.div_ceil(cap));
            let mut rest = String::new();
            reader.read_to_string(&mut rest).unwrap();
            assert_eq!(rest, "next\n");
            let oversized = format!(" {line}");
            assert_eq!(
                read_hello(&mut BufReader::with_capacity(cap, oversized.as_bytes()), || Ok(())),
                Err(REFUSED)
            );
        }
        assert_eq!(read_hello(&mut &b"{}"[..], || Ok(())), Err(REFUSED));
        assert_eq!(read_hello(&mut &b"{}\n"[..], || Err(UNAVAILABLE)), Err(UNAVAILABLE));
    }

    #[test]
    fn ambiguous_hello_is_refused() {
        let mut wire = &b"{\"type\":\"refused\",\"type\":\"hello\"}\n"[..];
        assert_eq!(read_hello(&mut wire, || Ok(())), Err(REFUSED));
        for invalid in [
            r#"{"type":"hello","dir":null}"#,
            r#"{"type":"hello"}{}"#,
            r#"{"type":"other"}"#,
        ] {
            assert_eq!(check_hello(format!("{invalid}\n").as_bytes()), Err(REFUSED));
        }
        assert_eq!(check_hello(format!("{}\n", crate::remote::HELLO).as_bytes()), Ok(false));
        let enabled = include_str!("../../../protocol/mcp-frame.jsonl").lines().next().unwrap();
        let line = format!("{enabled}\n");
        let mut reader = BufReader::with_capacity(2, line.as_bytes());
        assert_eq!(read_hello(&mut reader, || Ok(())), Ok(true));
        assert_eq!(check_hello(br#"{"type":"hello","cancel_capture":"true"}"#), Ok(false));
    }

    #[test]
    fn endpoint_checks_one_byte_past_the_limit_even_on_short_reads() {
        let data = [1; 4097];
        let mut buf = [0; 4097];
        for size in [0, 1, 4096] {
            let parts = (&data[..size / 2]).chain(&data[size / 2..size]);
            assert_eq!(read_endpoint(parts, &mut buf).unwrap(), &data[..size]);
        }
        assert!(read_endpoint(&data[..], &mut buf).is_err());
    }

    #[test]
    fn the_system_is_asked_for_the_folder_only_when_the_usual_one_does_not_answer() {
        let path = |name: &str| Some(PathBuf::from(name));
        for (usual, known, answers, tried, found) in [
            (path("usual"), None, "usual", vec!["usual"], Ok("usual")),
            (path("usual"), path("usual"), "", vec!["usual"], Err("usual")),
            (path("usual"), path("moved"), "moved", vec!["usual", "moved"], Ok("moved")),
            (path("usual"), path("moved"), "", vec!["usual", "moved"], Err("moved")),
            (None, path("moved"), "moved", vec!["moved"], Ok("moved")),
            (None, None, "", vec![], Err(UNAVAILABLE)),
        ] {
            let mut seen = Vec::new();
            let known = || {
                assert_ne!(answers, "usual");
                known
            };
            let result = find(usual, known, |file| {
                assert!(file.ends_with("mcp.json"));
                let folder = file.parent().unwrap().to_str().unwrap();
                seen.push(folder.to_owned());
                let problem = if folder == "usual" { "usual" } else { "moved" };
                (folder == answers).then_some(()).ok_or(problem)
            });
            assert_eq!(result.map(|((), folder)| folder), found.map(PathBuf::from));
            assert_eq!(seen, tried);
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_usual_folder_is_the_one_of_the_system() {
        let system = dirs::data_dir().unwrap();
        // Not where somebody moved it.
        if system.starts_with(dirs::home_dir().unwrap()) && usual_folder().is_some() {
            assert!(usual_folder() == Some(system.join(APP)));
        }
        // The settings are looked for in the same place.
        assert!(dirs::config_dir() == Some(system));
    }

    #[test]
    fn isolated_profile_keeps_its_own_endpoint() {
        assert!(explicit_path(None, None).is_none());
        assert!(explicit_path(None, Some(PathBuf::new())).is_none());
        let home = PathBuf::from("test-profile");
        let explicit = PathBuf::from("override.json");
        assert_eq!(
            explicit_path(Some(explicit.clone()), Some(home.clone())),
            Some(explicit)
        );
        assert_eq!(explicit_path(None, Some(home.clone())), Some(home.join("mcp.json")));
        assert_eq!(explicit_path(Some(PathBuf::new()), Some(home)), Some(PathBuf::new()));
    }

    #[test]
    fn buffered_and_fragmented_frames_obey_the_same_limit_and_backpressure() {
        for cap in [1, 2, 3, 8, 4096] {
            let mut reader = BufReader::with_capacity(cap, &b"a\nabc\nfour\nc\n"[..]);
            let mut out = Vec::new();
            frames(&mut reader, 4, |v| {
                out.push(v.to_vec());
                Ok::<_, ()>(())
            })
            .unwrap();
            assert_eq!(out, [b"a\n".to_vec(), b"abc\n".to_vec()]);
            let mut reader = BufReader::with_capacity(cap, &b"x\ny\npartial"[..]);
            let mut n = 0;
            assert!(frames(&mut reader, 12, |_| {
                n += 1;
                Err(())
            })
            .is_err());
            assert_eq!(n, 1);
            let mut reader = BufReader::with_capacity(cap, &b"x\ny\npartial"[..]);
            let mut n = 0;
            frames(&mut reader, 12, |_| {
                n += 1;
                Ok::<_, ()>(())
            })
            .unwrap();
            assert_eq!(n, 2);
        }
    }

    #[test]
    fn only_complete_bounded_frames_cross_the_pipe() {
        let mut data = &b"o\n1234\n"[..];
        let mut buffer = Vec::with_capacity(1024 * 32);
        assert_eq!(line(&mut data, 2, &mut buffer).unwrap(), b"o\n");
        assert!(buffer.capacity() <= 8192);
        assert!(line(&mut data, 4, &mut buffer).is_none());
        assert!(line(&mut &b"{}"[..], 100, &mut buffer).is_none());
    }
}
