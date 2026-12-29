//! For tests: a model server on this PC, and pictures of windows that do not exist.
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{
    cell::Cell,
    io::{ErrorKind, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    thread::{sleep, spawn, JoinHandle},
    time::{Duration, Instant},
};

thread_local! {
    /// Where the Ollama of a test of the whole path listens. A task worker
    /// gets it from the thread that starts it.
    pub(crate) static PORT: Cell<Option<u16>> = const { Cell::new(None) };
}

pub(crate) struct Sent {
    pub(super) head: String,
    pub(crate) body: Value,
}

/// What a server that keeps its connections open does with one request.
pub(super) enum Then {
    /// Answers, and the connection stays.
    Stay(String),
    /// Answers, and hangs up without a word once the connection was quiet for this long, as servers do.
    Leave(String, Duration),
    /// Reads all of it and hangs up without an answer.
    Drop,
}

/// What came in at a server that keeps its connections open.
#[derive(Default)]
pub(super) struct Line {
    /// Each request with the number of its connection, from 0.
    pub(super) sent: Vec<(usize, Sent)>,
    pub(super) connections: usize,
    /// Bytes of the requests and of the answers, heads included.
    pub(super) bytes: [usize; 2],
    /// Connections that the other side never closed.
    pub(super) left: usize,
}

impl Line {
    /// The connection of each request. Nothing but the requests came in, and no connection was left behind.
    pub(super) fn used(&self) -> Vec<usize> {
        let size = |sent: &Sent| sent.head.len() + length(&sent.head);
        assert_eq!(
            self.bytes[0],
            self.sent.iter().map(|(_, sent)| size(sent)).sum::<usize>()
        );
        assert_eq!(self.left, 0);
        self.sent.iter().map(|(number, _)| *number).collect()
    }
}

pub(super) fn accept(listener: &TcpListener, wait: Duration) -> Option<TcpStream> {
    let end = Instant::now() + wait;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
                return Some(stream);
            }
            Err(_) if Instant::now() > end => return None,
            Err(_) => sleep(Duration::from_millis(5)),
        }
    }
}

pub(super) fn head(stream: &mut TcpStream) -> (String, Vec<u8>) {
    let (mut seen, mut part) = (Vec::new(), [0; 16 * 1024]);
    loop {
        if let Some(at) = seen.windows(4).position(|four| four == b"\r\n\r\n") {
            let rest = seen.split_off(at + 4);
            return (String::from_utf8(seen).unwrap(), rest);
        }
        let count = stream.read(&mut part).unwrap();
        assert_ne!(count, 0, "no whole head");
        seen.extend(&part[..count]);
    }
}

pub(super) fn listen() -> (TcpListener, u16) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

fn length(head: &str) -> usize {
    head.to_lowercase()
        .lines()
        .find_map(|line| line.strip_prefix("content-length: ")?.parse().ok())
        .unwrap()
}

/// Like `serve`, with connections that stay open. It ends a moment after the last answer, once the other side has closed
/// all of them.
pub(super) fn keep(replies: Vec<Then>) -> (u16, JoinHandle<Line>) {
    let (listener, port) = listen();
    let server = spawn(move || {
        let mut line = Line::default();
        let mut open: Vec<Option<(TcpStream, Vec<u8>)>> = Vec::new();
        let mut replies = replies.into_iter();
        let (mut busy, mut part) = (Instant::now(), vec![0; 64 * 1024]);
        loop {
            if let Ok((stream, _)) = listener.accept() {
                stream.set_nonblocking(true).unwrap();
                line.connections += 1;
                open.push(Some((stream, Vec::new())));
                busy = Instant::now();
            }
            let still = open.iter().flatten().count();
            let over = replies.len() == 0 && still == 0;
            if busy.elapsed() > Duration::from_millis(if over { 200 } else { 20_000 }) {
                line.left = still;
                return line;
            }
            for (number, place) in open.iter_mut().enumerate() {
                let Some((stream, seen)) = place else { continue };
                match stream.read(&mut part) {
                    Ok(count @ 1..) => {
                        line.bytes[0] += count;
                        seen.extend(&part[..count]);
                    }
                    Err(error) if error.kind() == ErrorKind::WouldBlock => continue,
                    _ => {
                        *place = None;
                        continue;
                    }
                }
                busy = Instant::now();
                let Some(at) = seen.windows(4).position(|four| four == b"\r\n\r\n") else {
                    continue;
                };
                let head = String::from_utf8(seen[..at + 4].to_vec()).unwrap();
                if seen.len() < at + 4 + length(&head) {
                    continue;
                }
                let body = serde_json::from_slice(&seen[at + 4..]).unwrap();
                seen.clear();
                line.sent.push((number, Sent { head, body }));
                let then = replies.next().expect("one request too many");
                if let Then::Stay(reply) | Then::Leave(reply, _) = &then {
                    let size = reply.len();
                    let answer = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {size}\r\n\r\n{reply}"
                    );
                    stream.set_nonblocking(false).unwrap();
                    stream.write_all(answer.as_bytes()).unwrap();
                    stream.set_nonblocking(true).unwrap();
                    line.bytes[1] += answer.len();
                }
                if let Then::Leave(_, quiet) = &then {
                    sleep(*quiet);
                }
                if !matches!(then, Then::Stay(_)) {
                    // A driver that starts now inherits this socket, so to drop it would not hang up.
                    let _ = stream.shutdown(Shutdown::Both);
                    *place = None;
                }
            }
            sleep(Duration::from_millis(1));
        }
    });
    (port, server)
}

/// Gives one reply to each request, in order, and makes sure that no other request comes.
pub(crate) fn serve(replies: Vec<(&'static str, String)>) -> (u16, JoinHandle<Vec<Sent>>) {
    let (listener, port) = listen();
    let server = spawn(move || {
        let mut all = Vec::new();
        for (status, reply) in replies {
            let Some(mut stream) = accept(&listener, Duration::from_secs(20)) else {
                return all;
            };
            let (head, mut body) = head(&mut stream);
            let size = length(&head);
            let mut part = vec![0; 64 * 1024];
            while body.len() < size {
                let count = stream.read(&mut part).unwrap();
                assert_ne!(count, 0, "no whole body");
                body.extend(&part[..count]);
            }
            let body = serde_json::from_slice(&body).unwrap();
            all.push(Sent { head, body });
            let size = reply.len();
            let answer = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {size}\r\nconnection: close\r\n\r\n{reply}"
            );
            stream.write_all(answer.as_bytes()).unwrap();
        }
        assert!(
            accept(&listener, Duration::from_millis(200)).is_none(),
            "one request too many"
        );
        all
    });
    (port, server)
}

pub(crate) fn says(provider: &str, content: &Value) -> (&'static str, String) {
    let text = content.to_string();
    let reply = if provider == "anthropic" {
        json!({"type":"message","role":"assistant","stop_reason":"end_turn","content":[{"type":"text","text":text}]})
    } else {
        json!({"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":text}}]})
    };
    ("200 OK", reply.to_string())
}

/// A window of plain bars. Its PNG is small.
pub(super) fn window(size: [u32; 2]) -> String {
    drawn(size, |x, y| (x / 40 * 30 + y / 40 * 20) as u8)
}

/// A window with fine grain everywhere. Its PNG is large and a JPEG of it is not.
pub(super) fn busy(size: [u32; 2]) -> String {
    let mut state = 0x2545_f491_u32;
    drawn(size, move |x, _| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (x % 200) as u8 + (state >> 28) as u8
    })
}

fn drawn([width, height]: [u32; 2], mut at: impl FnMut(u32, u32) -> u8) -> String {
    let mut data = Vec::new();
    for y in 0..height {
        for x in 0..width {
            data.extend([at(x, y), at(x, y), at(x, y)]);
        }
    }
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().unwrap().write_image_data(&data).unwrap();
    STANDARD.encode(file)
}
