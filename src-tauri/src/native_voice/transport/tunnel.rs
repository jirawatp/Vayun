//! Whether Windows keeps the headers of a request out of what a proxy can read.
//!
//! WinHTTP writes the CONNECT for a proxy itself, and nothing in its documentation says that the headers of the request
//! stay out of it. The key is in one of them. So it is asked once, with a made-up key and a "proxy" that is this very
//! process, before a real key takes that way.
use super::*;
use std::io::Read;
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::OnceLock;

pub(crate) const EXPOSED: &str = "Realtime connections cannot use a proxy on this version of Windows, because Windows would show it your key. Use another model or voice.";

/// The answer, once there is one. It cannot change while the app runs.
static SEALED: OnceLock<bool> = OnceLock::new();
const MADE_UP: &str = "vayun-made-up-key";
const WAIT: Duration = Duration::from_secs(2);

/// False also if there was no answer, and then the next connection asks again. An error is the end of the wait.
pub(super) fn sealed(deadline: Instant, cancelled: &dyn Fn() -> bool, bell: &Bell) -> Result<bool, TransportFault> {
    if let Some(known) = SEALED.get() {
        return Ok(*known);
    }
    let wait = aside::Wait {
        deadline,
        cancelled,
        bell,
    };
    let answer = wait.on(move |slot, asker| asker.done(ask(deadline, slot, &|| asker.may_go_on())))?;
    Ok(answer.is_some_and(|answer| *SEALED.get_or_init(|| answer)))
}

/// Whether it is known that a proxy would read the key.
pub(super) fn exposed() -> bool {
    SEALED.get() == Some(&false)
}

/// The start of a request up to its empty line. None if it does not come soon, or is far too long.
fn head(mut stream: TcpStream, until: Instant) -> Option<Vec<u8>> {
    let (mut seen, mut part) = (Vec::new(), [0; 1024]);
    while !seen.windows(4).any(|end| end == b"\r\n\r\n") {
        let left = until
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())?;
        stream.set_read_timeout(Some(left)).ok()?;
        let count = stream.read(&mut part).ok().filter(|count| *count > 0)?;
        seen.extend_from_slice(&part[..count]);
        if seen.len() > 16 * 1024 {
            return None;
        }
    }
    Some(seen)
}

fn ask(deadline: Instant, slot: Slot, check: &dyn Fn() -> Result<(), TransportFault>) -> Option<bool> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
    listener.set_nonblocking(true).ok()?;
    let port = listener.local_addr().ok()?.port();
    let until = deadline.min(Instant::now() + WAIT);
    let over = Arc::new(AtomicBool::new(false));
    let last = over.clone();
    let heard = std::thread::Builder::new()
        .name("vayun-proxy-check".into())
        .spawn(move || {
            while Instant::now() < until {
                // Read before the last look, so that a connection made just now is still taken.
                let over = last.load(Ordering::Acquire);
                if let Ok((stream, _)) = listener.accept() {
                    stream.set_nonblocking(false).ok()?;
                    return head(stream, until);
                }
                if over {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            None
        })
        .ok()?;
    let place = Place {
        // A name that can never exist. Only the "proxy" would look it up, and it does not.
        host: "vayun.invalid".into(),
        port: HTTPS_PORT,
        flags: FLAG_SECURE,
        answer: WAIT,
        proxy: Some(Proxy::here(port)),
    };
    // It always fails: this end hangs up once it has the CONNECT.
    let _ = Credential::new(MADE_UP.into()).map(|key| {
        let service = Endpoint::openai();
        let header = key_header(service.service(), &key);
        let check = || {
            check()?;
            (Instant::now() < until).then_some(()).ok_or(TransportFault::Timeout)
        };
        open(&place, &wide(service.path()), header, until, slot, &check)
    });
    over.store(true, Ordering::Release);
    let head = heard.join().ok()??;
    let holds = |text: &[u8]| head.windows(text.len()).any(|part| part == text);
    head.starts_with(b"CONNECT vayun.invalid:443 ")
        .then(|| !holds(MADE_UP.as_bytes()))
}

#[cfg(test)]
#[test]
fn windows_is_asked_with_a_made_up_key_whether_a_proxy_would_read_it() {
    let _alone = quiet::alone();
    let until = Instant::now() + Duration::from_secs(10);
    let ask = |until, check: &dyn Fn() -> Result<(), TransportFault>| ask(until, Slot::take().unwrap(), check);
    let answer = ask(until, &|| Ok(()));
    // Wine repeats every header of the request in its CONNECT.
    assert_eq!(answer, Some(!quiet::wine()));
    assert_eq!(sealed(until, &|| false, &Bell::default()), Ok(answer.unwrap()));
    assert_eq!(exposed(), !answer.unwrap());
    // No answer is none, not a yes.
    assert_eq!(ask(Instant::now(), &|| Ok(())), None);
    assert_eq!(ask(until, &|| Err(TransportFault::Closed)), None);
}
