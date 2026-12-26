//! Bounded stdio and authenticated local socket. Readers dispatch one complete frame at a time.
//! A new connection can never inherit a queued reply from a previous one.
use serde::Deserialize;
use serde_json::{json, Value};
use socket2::{Domain, Socket, Type};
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
        let mut buffer = Vec::new();
        while let Some(bytes) = line(&mut source, LIMIT, &mut buffer) {
            if tx.send(Input::Client(bytes)).is_err() {
                return;
            }
        }
        let _ = tx.send(Input::Eof);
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
struct Endpoint {
    port: u16,
    token: String,
}

fn endpoint_path(file: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    // Match the desktop app. A missing override must not silently select
    // another running profile. An explicitly empty file path fails closed.
    file.or_else(|| home.filter(|s| !s.as_os_str().is_empty()).map(|p| p.join("mcp.json")))
        .or_else(|| dirs::data_dir().map(|p| p.join("com.jirawatp.vayun/mcp.json")))
}

fn endpoint() -> Option<Endpoint> {
    let path = endpoint_path(
        std::env::var_os("VAYUN_MCP_FILE").map(PathBuf::from),
        std::env::var_os(crate::dev_home::VARIABLE).map(PathBuf::from),
    )?;
    let file = std::fs::File::open(path).ok()?;
    let mut data = Vec::with_capacity(4097);
    file.take(4097).read_to_end(&mut data).ok()?;
    let ep: Endpoint = serde_json::from_slice(&data).ok()?;
    (data.len() <= 4096 && ep.port != 0 && !ep.token.is_empty()).then_some(ep)
}

pub(super) struct Link {
    socket: Arc<TcpStream>,
    pub(super) generation: u64,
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
    let socket = Socket::new(Domain::IPV4, Type::STREAM, None).ok()?;
    socket.set_tcp_nodelay(true).ok()?;
    Some(socket)
}

/// One reader for the lifetime of this process. No polling while idle. The
/// stdin reader remains available for EOF and cancellation during authentication.
pub(super) fn connector(tx: Sender, drive: bool, requests: Receiver<u64>) -> io::Result<()> {
    let mut socket = prepare();
    std::thread::Builder::new().spawn(move || {
        while let Ok(generation) = requests.recv() {
            let deadline = Instant::now() + TIMEOUT;
            let (link, mut reader) = match Link::open(generation, socket.take(), deadline) {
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
            let mut buffer = Vec::new();
            while let Some(bytes) = line(&mut reader, if drive { DRIVE_REPLY } else { LIMIT }, &mut buffer) {
                if tx.send(Input::App(generation, bytes)).is_err() {
                    return;
                }
            }
            if tx.send(Input::Closed(generation)).is_err() {
                return;
            }
        }
    })?;
    Ok(())
}

impl Link {
    fn open(
        generation: u64,
        socket: Option<Socket>,
        deadline: Instant,
    ) -> Result<(Self, BufReader<Reader>), &'static str> {
        let ep = endpoint().ok_or(UNAVAILABLE)?;
        let addr = std::net::SocketAddr::from((Ipv4Addr::LOCALHOST, ep.port));
        let socket = socket.or_else(prepare).ok_or(UNAVAILABLE)?;
        socket
            .connect_timeout(&addr.into(), remaining(deadline)?)
            .map_err(|_| UNAVAILABLE)?;
        let link = Self {
            socket: Arc::new(socket.into()),
            generation,
        };
        let socket = link.socket.as_ref();
        socket
            .set_write_timeout(Some(remaining(deadline)?))
            .map_err(|_| UNAVAILABLE)?;
        write(socket, &json!({"token":ep.token})).map_err(|_| UNAVAILABLE)?;
        let mut reader = BufReader::new(Reader(link.socket.clone()));
        let mut hello = Vec::with_capacity(128);
        while !hello.ends_with(b"\n") {
            socket
                .set_read_timeout(Some(remaining(deadline)?))
                .map_err(|_| UNAVAILABLE)?;
            let bytes = reader.fill_buf().map_err(|_| REFUSED)?;
            let end = bytes.iter().position(|b| *b == b'\n').map_or(bytes.len(), |i| i + 1);
            if end == 0 || hello.len() + end > 4096 {
                return Err(REFUSED);
            }
            hello.extend_from_slice(&bytes[..end]);
            reader.consume(end);
        }
        let hello: Value = serde_json::from_slice(&hello).map_err(|_| REFUSED)?;
        if hello.get("dir").is_some() || hello["type"] != "hello" || Instant::now() >= deadline {
            return Err(REFUSED);
        }
        socket.set_read_timeout(None).map_err(|_| UNAVAILABLE)?;
        Ok((link, reader))
    }

    pub(super) fn send(&self, message: &impl serde::Serialize) -> io::Result<()> {
        write(self.socket.as_ref(), message)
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
    fn isolated_profile_keeps_its_own_endpoint() {
        let home = PathBuf::from("test-profile");
        let explicit = PathBuf::from("override.json");
        assert_eq!(
            endpoint_path(Some(explicit.clone()), Some(home.clone())),
            Some(explicit)
        );
        assert_eq!(endpoint_path(None, Some(home.clone())), Some(home.join("mcp.json")));
        assert_eq!(endpoint_path(Some(PathBuf::new()), Some(home)), Some(PathBuf::new()));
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
