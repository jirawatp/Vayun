//! Bounded stdio and authenticated local socket. Readers dispatch one complete frame at a time.
//! A new connection can never inherit a queued reply from a previous one.
use serde::Deserialize;
use socket2::{Domain, Socket, Type};
use std::borrow::Cow;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(3);
const LIMIT: u64 = 256 * 1024;
// The SDK permits 8 MiB of content. Leave room for the surrounding step reply.
const DRIVE_REPLY: u64 = 8 * 1024 * 1024 + 64 * 1024;
pub(super) const UNAVAILABLE: &str = "Vayun is not running, or MCP is off in Settings";
const REFUSED: &str = "Vayun refused the connection. Restart it or re-enable MCP in Settings.";

pub(super) enum Input<'a> {
    Client(&'a [u8]),
    Eof,
    Opened(Result<Link, &'static str>),
    App(u64, &'a [u8]),
    Closed(u64),
}

// Blocking readers must not keep the server (and therefore its socket and
// connection request sender) alive after stdin closes.
pub(super) struct Sender(std::sync::Weak<super::Dispatcher<io::Stdout>>);

impl Sender {
    pub(super) fn new(owner: &Arc<super::Dispatcher<io::Stdout>>) -> Self {
        Self(Arc::downgrade(owner))
    }

    fn send(&self, input: Input<'_>) -> Result<(), ()> {
        self.0.upgrade().ok_or(())?.send(input)
    }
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
fn frames(reader: &mut impl BufRead, max: u64, mut send: impl FnMut(&[u8]) -> Result<(), ()>) -> Result<(), ()> {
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

// A panic during dispatch poisons the mutex. Wake the timer even if it was
// waiting indefinitely, so the process fails closed instead of hanging.
impl Drop for Sender {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let Some(owner) = self.0.upgrade() else { return };
            let mut state = owner.state.lock().unwrap_or_else(|err| err.into_inner());
            state.finished = Some(Err(io::Error::other("MCP reader stopped")));
            owner.wake.notify_one();
        }
    }
}

pub(super) fn stdin(tx: Sender) -> io::Result<()> {
    std::thread::Builder::new().spawn(move || {
        let mut source = io::stdin().lock();
        if frames(&mut source, LIMIT, |bytes| tx.send(Input::Client(bytes))).is_ok() {
            let _ = tx.send(Input::Eof);
        }
    })?;
    Ok(())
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
pub(super) static OVERRIDE: std::sync::LazyLock<Option<PathBuf>> = std::sync::LazyLock::new(|| {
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

fn endpoint(data: &mut [u8; 4097]) -> Option<Endpoint<'_>> {
    let default;
    let path = match OVERRIDE.as_ref() {
        Some(path) => path,
        None => {
            default = dirs::data_dir()?.join("com.jirawatp.vayun/mcp.json");
            &default
        }
    };
    let file = timed!(ENDPOINT_OPEN, std::fs::File::open(path)).ok()?;
    let data = timed!(ENDPOINT_READ, read_endpoint(&file, data)).ok()?;
    let ep: Endpoint = timed!(ENDPOINT_JSON, serde_json::from_slice(data)).ok()?;
    (ep.port != 0 && !ep.token.is_empty()).then_some(ep)
}

pub(super) struct Link {
    socket: Arc<TcpStream>,
    pub(super) generation: u64,
    pub(super) cancel_capture: bool,
}

// Keep a single OS socket. Shutdown on the owning Link still wakes a blocked reader.
struct Reader(Arc<TcpStream>);
impl Read for Reader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.0.as_ref().read(bytes)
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

/// One reader for the lifetime of this process. No polling while idle. The
/// stdin reader remains available for EOF and cancellation during authentication.
pub(super) fn connector(tx: Sender, drive: bool, requests: Receiver<u64>) -> io::Result<()> {
    std::thread::Builder::new().spawn(move || {
        // Let discovery on stdin proceed while the connector initializes
        // Winsock. Only this reader ever owns or consumes the socket.
        let mut socket = prepare();
        while let Ok(generation) = requests.recv() {
            #[cfg(feature = "mcp-profiler")]
            super::profile::OPEN.finish(&super::profile::WAKE);
            let deadline = Instant::now() + TIMEOUT;
            let (link, mut reader) = match timed!(OPEN_TOTAL, Link::open(generation, socket.take(), deadline)) {
                Ok(pair) => pair,
                Err(reason) => {
                    if tx.send(Input::Opened(Err(reason))).is_err() {
                        return;
                    }
                    continue;
                }
            };
            if tx.send(Input::Opened(Ok(link))).is_err() {
                return;
            }
            let max = if drive { DRIVE_REPLY } else { LIMIT };
            if frames(&mut reader, max, |bytes| tx.send(Input::App(generation, bytes))).is_err() {
                return;
            }
            if tx.send(Input::Closed(generation)).is_err() {
                return;
            }
        }
    })?;
    Ok(())
}

impl Link {
    /// A connection that is already open and logged in.
    #[cfg(all(test, windows, feature = "native-runtime"))]
    pub(super) fn over(socket: TcpStream) -> Self {
        Self {
            socket: Arc::new(socket),
            generation: 1,
            cancel_capture: false,
        }
    }

    fn open(
        generation: u64,
        socket: Option<Socket>,
        deadline: Instant,
    ) -> Result<(Self, BufReader<Reader>), &'static str> {
        let mut data = [0; 4097];
        let ep = endpoint(&mut data).ok_or(UNAVAILABLE)?;
        let addr = std::net::SocketAddr::from((Ipv4Addr::LOCALHOST, ep.port));
        let socket = socket.or_else(prepare).ok_or(UNAVAILABLE)?;
        timed!(TCP, socket.connect_timeout(&addr.into(), remaining(deadline)?)).map_err(|_| UNAVAILABLE)?;
        let mut link = Self {
            socket: Arc::new(socket.into()),
            generation,
            cancel_capture: false,
        };
        let socket = link.socket.as_ref();
        socket
            .set_write_timeout(Some(remaining(deadline)?))
            .map_err(|_| UNAVAILABLE)?;
        #[derive(serde::Serialize)]
        struct Login<'a> {
            token: &'a str,
        }
        timed!(LOGIN, write(socket, &Login { token: &ep.token })).map_err(|_| UNAVAILABLE)?;
        drop(ep);
        let mut reader = BufReader::new(Reader(link.socket.clone()));
        link.cancel_capture = timed!(
            HELLO,
            read_hello(&mut reader, || {
                socket
                    .set_read_timeout(Some(remaining(deadline)?))
                    .map_err(|_| UNAVAILABLE)
            })
        )?;
        if Instant::now() >= deadline {
            return Err(REFUSED);
        }
        socket.set_read_timeout(None).map_err(|_| UNAVAILABLE)?;
        Ok((link, reader))
    }

    pub(super) fn send(&self, message: &impl serde::Serialize) -> io::Result<()> {
        write(self.socket.as_ref(), message)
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
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eof_retires_the_connection_even_while_a_reader_holds_the_dispatcher() {
        use super::super::{scrub::Scrubber, Dispatcher, Server};
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let socket = Arc::new(TcpStream::connect(listener.local_addr().unwrap()).unwrap());
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let (open, _requests) = std::sync::mpsc::sync_channel(1);
        let mut server = Server::new(open, Vec::new(), Scrubber::fixture());
        server.link = Some(Link {
            socket: socket.clone(),
            generation: 1,
            cancel_capture: false,
        });
        let dispatch = Dispatcher::new(server);
        assert!(dispatch.send(Input::Eof).is_err());
        dispatch.wait().unwrap();
        // The server and its reader still exist. EOF must shut down this socket now.
        assert!(dispatch.state.lock().unwrap().server.link.is_none());
        assert_eq!(peer.read(&mut [0; 1]).unwrap(), 0);
        assert!(dispatch.send(Input::Client(b"{}")).is_err());
    }

    #[test]
    fn capture_cancellation_uses_the_outstanding_step_only_on_capable_links() {
        use super::super::{drive::Request, scrub::Scrubber, Server};
        use serde_json::{json, Value};
        for enabled in [false, true] {
            for expired in [false, true] {
                let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
                let socket = Arc::new(TcpStream::connect(listener.local_addr().unwrap()).unwrap());
                let (mut peer, _) = listener.accept().unwrap();
                peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let (open, _requests) = std::sync::mpsc::sync_channel(1);
                let mut server = Server::new(open, Vec::new(), Scrubber::fixture());
                server.link = Some(Link { socket, generation: 1, cancel_capture: enabled });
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
                Ok(())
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
                Ok(())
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
