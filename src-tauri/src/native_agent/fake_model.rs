//! For tests: a model server on this PC, and pictures of windows that do not exist.
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{
    cell::Cell,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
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
            let size = head
                .to_lowercase()
                .lines()
                .find_map(|line| line.strip_prefix("content-length: ")?.parse::<usize>().ok())
                .unwrap();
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
