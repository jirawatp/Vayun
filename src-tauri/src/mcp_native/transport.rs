//! Bounded stdio and authenticated local socket. Readers only enqueue frames.
//! A new connection can never inherit a queued reply from a previous one.
use serde::Deserialize;
use serde_json::{json, Value};
use socket2::{Domain, Socket, Type};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::SyncSender;
use std::sync::Arc;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(3);
const LIMIT: u64 = 256 * 1024;
// The SDK permits 8 MiB of content. Leave room for the surrounding step reply.
const DRIVE_REPLY: u64 = 8 * 1024 * 1024 + 64 * 1024;
pub(super) const UNAVAILABLE: &str = "Vayun is not running, or MCP is off in Settings";
const REFUSED: &str = "Vayun refused the connection. Restart it or re-enable MCP in Settings.";

pub(super) enum Input {
    Client(Vec<u8>),
    Eof,
    Opened(Result<Link, &'static str>),
    App(u64, Vec<u8>),
    Closed(u64),
}

pub(super) type Sender = SyncSender<Input>;

fn line(reader: &mut impl BufRead, max: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(max).read_until(b'\n', &mut bytes).ok()?;
    bytes.ends_with(b"\n").then_some(bytes)
}

pub(super) fn stdin(tx: Sender) -> io::Result<()> {
    std::thread::Builder::new().spawn(move || {
        let mut source = io::stdin().lock();
        while let Some(bytes) = line(&mut source, LIMIT) {
            if tx.send(Input::Client(bytes)).is_err() {
                return;
            }
        }
        let _ = tx.send(Input::Eof);
    })?;
    Ok(())
}

pub(super) fn write(mut writer: impl Write, message: &Value) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(message)?;
    bytes.push(b'\n');
    writer.write_all(&bytes)?;
    writer.flush()
}

#[derive(Deserialize)]
struct Endpoint {
    port: u16,
    token: String,
}

fn endpoint() -> Option<Endpoint> {
    let path = std::env::var_os("VAYUN_MCP_FILE")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::data_dir().map(|p| p.join("com.jirawatp.vayun/mcp.json")))?;
    let file = std::fs::File::open(path).ok()?;
    let mut data = Vec::new();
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
    Socket::new(Domain::IPV4, Type::STREAM, None).ok()
}

/// One reader for the lifetime of this process. No polling while idle. The
/// main loop remains available for EOF and cancellation during authentication.
pub(super) fn connector(tx: Sender, drive: bool) -> io::Result<SyncSender<u64>> {
    let (open, requests) = std::sync::mpsc::sync_channel(1);
    let mut socket = prepare();
    std::thread::Builder::new().spawn(move || {
        while let Ok(generation) = requests.recv() {
            let deadline = Instant::now() + TIMEOUT;
            let (link, mut reader) = match Link::open(generation, socket.take(), deadline) {
                Ok(pair) => pair,
                Err(reason) => {
                    let _ = tx.send(Input::Opened(Err(reason)));
                    continue;
                }
            };
            if tx.send(Input::Opened(Ok(link))).is_err() {
                return;
            }
            while let Some(bytes) = line(&mut reader, if drive { DRIVE_REPLY } else { LIMIT }) {
                if tx.send(Input::App(generation, bytes)).is_err() {
                    return;
                }
            }
            let _ = tx.send(Input::Closed(generation));
        }
    })?;
    Ok(open)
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
        socket.set_nodelay(true).map_err(|_| UNAVAILABLE)?;
        socket
            .set_write_timeout(Some(remaining(deadline)?))
            .map_err(|_| UNAVAILABLE)?;
        write(socket, &json!({"token":ep.token})).map_err(|_| UNAVAILABLE)?;
        let mut reader = BufReader::new(Reader(link.socket.clone()));
        let mut hello = Vec::new();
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

    pub(super) fn send(&self, message: &Value) -> io::Result<()> {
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
    fn only_complete_bounded_frames_cross_the_pipe() {
        let mut data = &b"o\n1234\n"[..];
        assert_eq!(line(&mut data, 2).unwrap(), b"o\n");
        assert!(line(&mut data, 4).is_none());
        assert!(line(&mut &b"{}"[..], 100).is_none());
    }
}
