//! A made-up proxy on this PC, which writes down what it is told, and the rule itself. Nothing here leaves the PC: the
//! proxy never connects on.
use super::*;
use std::cell::RefCell;
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{sleep, spawn, JoinHandle};
use std::time::{Duration, Instant};

thread_local!(pub(super) static PRETEND: RefCell<Settings> = RefCell::default());

/// This PC has these settings until it is dropped, for the thread of one test.
pub(crate) struct Pretend;

impl Drop for Pretend {
    fn drop(&mut self) {
        PRETEND.take();
    }
}

fn variables(set: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let set: Vec<(String, String)> = set.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect();
    move |name| {
        set.iter()
            .find(|(known, _)| known == name)
            .map(|(_, value)| value.clone())
    }
}

pub(crate) fn pretend(set: &[(&str, &str)], windows: Manual) -> Pretend {
    PRETEND.set(Settings::read(variables(set), || windows));
    Pretend
}

/// One CONNECT, and the first bytes that were to be passed on.
pub(crate) struct Seen {
    pub(crate) head: String,
    pub(crate) inside: Vec<u8>,
}

impl Seen {
    /// What a proxy may learn: where to, and nothing of what is said there.
    pub(crate) fn holds_only_tls_for(&self, host: &str, secrets: &[&str]) {
        assert!(
            self.head.starts_with(&format!("CONNECT {host}:443 HTTP/1.1\r\n")),
            "{}",
            self.head
        );
        assert_eq!(self.inside.get(..2), Some(&[0x16, 3][..]), "no TLS handshake");
        let all = [self.head.as_bytes(), &self.inside].concat();
        let holds = |text: &str| all.windows(text.len()).any(|part| part == text.as_bytes());
        assert!(holds(host), "the handshake is with the service itself");
        for secret in secrets {
            assert!(!holds(secret), "the proxy could read what is only for the service");
        }
    }
}

/// Answers every CONNECT, and asks for a login first if it was told to.
pub(crate) struct Fake {
    pub(crate) port: u16,
    over: Arc<AtomicBool>,
    server: JoinHandle<Vec<Seen>>,
}

fn head(stream: &mut TcpStream) -> Option<String> {
    let (mut seen, mut byte) = (Vec::new(), [0]);
    while !seen.ends_with(b"\r\n\r\n") {
        if seen.len() > 16 * 1024 || stream.read(&mut byte).ok()? == 0 {
            return None;
        }
        seen.push(byte[0]);
    }
    String::from_utf8(seen).ok()
}

/// The first TLS record, or whatever came instead of one.
fn record(stream: &mut TcpStream) -> Vec<u8> {
    let (mut seen, mut part) = (Vec::new(), [0; 4096]);
    while seen.len() < 5 || seen.len() < 5 + usize::from(u16::from_be_bytes([seen[3], seen[4]])) {
        match stream.read(&mut part) {
            Ok(count) if count > 0 => seen.extend(&part[..count]),
            _ => break,
        }
    }
    seen
}

impl Fake {
    pub(crate) fn start(asks: bool) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let over = Arc::new(AtomicBool::new(false));
        let stop = over.clone();
        let server = spawn(move || {
            let (mut all, began) = (Vec::new(), Instant::now());
            while !stop.load(Ordering::Acquire) && began.elapsed() < Duration::from_secs(60) {
                let Ok((mut stream, _)) = listener.accept() else {
                    sleep(Duration::from_millis(5));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                while let Some(head) = head(&mut stream) {
                    let known = head.to_ascii_lowercase().contains("proxy-authorization:");
                    if asks && !known {
                        let inside = Vec::new();
                        all.push(Seen { head, inside });
                        let answer = "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"test\"\r\nContent-Length: 0\r\n\r\n";
                        if stream.write_all(answer.as_bytes()).is_err() {
                            break;
                        }
                        continue;
                    }
                    let answered = stream.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n");
                    let inside = answered.map(|()| record(&mut stream)).unwrap_or_default();
                    all.push(Seen { head, inside });
                    break;
                }
            }
            all
        });
        Self { port, over, server }
    }

    pub(crate) fn address(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Ends it, and tells what it saw.
    pub(crate) fn finish(self) -> Vec<Seen> {
        // A connection still waiting is taken first.
        sleep(Duration::from_millis(50));
        self.over.store(true, Ordering::Release);
        self.server.join().unwrap()
    }
}

/// Writes down each name that this PC looks up itself, and knows none.
#[derive(Clone, Default)]
struct Names(Arc<Mutex<Vec<String>>>);

impl reqwest::dns::Resolve for Names {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        self.0.lock().unwrap().push(name.as_str().to_owned());
        Box::pin(async { Err(std::io::Error::from(ErrorKind::NotFound).into()) })
    }
}

/// One request with a key and words in it. Gives the names looked up, and why it failed if it did.
fn post(url: &str) -> (Vec<String>, Result<u16, reqwest::Error>) {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let names = Names::default();
    let client = honour(reqwest::Client::builder())
        .dns_resolver(Arc::new(names.clone()))
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let request = client.post(url).bearer_auth(KEY).body(WORDS);
    let answer = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async { request.send().await });
    let looked_up = names.0.lock().unwrap().clone();
    (looked_up, answer.map(|answer| answer.status().as_u16()))
}

const KEY: &str = "made-up-key-of-a-service";
const WORDS: &str = "made up words of a person";

fn told(way: Way) -> String {
    match way {
        Way::Direct => "direct".into(),
        Way::Through(proxy) => proxy.place(),
        Way::Blocked => "blocked".into(),
    }
}

fn windows(server: &str, except: &str) -> Manual {
    let set = |text: &str| (!text.is_empty()).then(|| text.to_owned());
    Manual {
        server: set(server),
        except: set(except),
        script: false,
    }
}

#[test]
fn a_hosted_request_gives_the_proxy_a_host_name_and_a_sealed_connection() {
    let fake = Fake::start(false);
    let _here = pretend(&[("HTTPS_PROXY", &fake.address())], Manual::default());
    let (looked_up, answer) = post("https://api.service.test/v1/chat");
    // The fake one hangs up, so the request fails, but as a connection and not as anything the service said.
    let error = answer.unwrap_err();
    assert!(error.is_connect());
    assert!(looked_up.is_empty(), "the proxy looks the name up, not this PC");
    let seen = fake.finish();
    assert_eq!(seen.len(), 1);
    seen[0].holds_only_tls_for("api.service.test", &[KEY, WORDS, "Bearer", "/v1/chat"]);
}

#[test]
fn a_login_goes_to_the_proxy_alone_and_into_no_error() {
    let fake = Fake::start(true);
    let address = format!("http://some%40one:p%C3%A4ss%3Aword%21@127.0.0.1:{}", fake.port);
    let _here = pretend(&[("HTTPS_PROXY", &address)], Manual::default());
    let error = post("https://api.service.test/v1").1.unwrap_err();
    let seen = fake.finish();
    let sent = seen.last().unwrap();
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let basic = format!("Basic {}", STANDARD.encode("some@one:päss:word!"));
    assert!(sent.head.contains(&basic), "{} came", seen.len());
    sent.holds_only_tls_for("api.service.test", &[KEY, WORDS]);
    let text = format!("{error} {error:?}");
    for secret in ["päss:word!", "p%C3%A4ss", "some@one", "some%40one", &basic] {
        assert!(!text.contains(secret));
    }
    let hidden = crate::mcp_native::scrub::Scrubber::fixture().text("it is päss:word!");
    assert_eq!(hidden, "it is [redacted]");
}

#[test]
fn a_proxy_that_refuses_ends_the_request() {
    let fake = Fake::start(true);
    let _here = pretend(&[("HTTPS_PROXY", &fake.address())], Manual::default());
    let (looked_up, answer) = post("https://api.service.test/v1");
    assert!(answer.unwrap_err().is_connect() && looked_up.is_empty());
    assert!(fake.finish().iter().all(|seen| seen.inside.is_empty()));
}

/// Answers one request of any kind, and gives its first bytes.
fn server() -> (u16, JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let served = spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut part = vec![0; 4096];
        let count = stream.read(&mut part).unwrap();
        part.truncate(count);
        let _ = stream.write_all(b"HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n");
        part
    });
    (port, served)
}

#[test]
fn this_pc_and_plain_http_are_never_reached_through_a_proxy() {
    let fake = Fake::start(false);
    let all = [
        ("HTTPS_PROXY", fake.address()),
        ("HTTP_PROXY", fake.address()),
        ("ALL_PROXY", fake.address()),
    ];
    let all: Vec<_> = all.iter().map(|(name, value)| (*name, value.as_str())).collect();
    let _here = pretend(&all, Manual::default());
    let (port, served) = server();
    assert_eq!(post(&format!("http://127.0.0.1:{port}/v1")).1.unwrap(), 204);
    assert!(served.join().unwrap().starts_with(b"POST /v1 HTTP/1.1"));
    let (port, served) = server();
    assert!(post(&format!("https://127.0.0.1:{port}/v1")).1.is_err());
    assert_eq!(served.join().unwrap()[..2], [0x16, 3], "TLS straight to this PC");
    // A proxy would read a plain request. This one goes to the other computer itself, which has no address here.
    let (looked_up, answer) = post("http://models.lan.test:8000/v1");
    assert!(answer.is_err());
    assert_eq!(looked_up, ["models.lan.test"]);
    assert!(fake.finish().is_empty());
}

#[test]
fn a_proxy_that_cannot_be_used_is_not_gone_around() {
    for unusable in [
        "socks5://127.0.0.1:1080",
        "http://",
        "http://one two:80",
        "http://user:pa/ss@proxy.test:8080",
        "http://user:12#34@proxy.test:8080",
        "http://user:%zz@proxy.test:8080",
        "http://user:%0d%0aX@proxy.test:8080",
        "http://a%3Ab:c@proxy.test:8080",
        "http://proxy.test:0",
        "ftp://proxy.test",
        &format!("http://{}.test", "a".repeat(LONGEST)),
    ] {
        let _here = pretend(&[("HTTPS_PROXY", unusable)], Manual::default());
        let url = Url::parse("https://api.service.test/v1").unwrap();
        assert_eq!(told(way("api.service.test", 443)), "blocked", "{unusable}");
        assert_eq!(trouble(&url), Some(UNUSABLE));
        assert_eq!(socket_trouble("api.service.test"), Some(UNUSABLE));
        let (looked_up, answer) = post(url.as_str());
        assert!(answer.unwrap_err().is_connect());
        assert!(looked_up.is_empty(), "it went straight there");
        assert!(matches!(report(), Some(Report::Unusable("HTTPS_PROXY"))));
        // This PC is still within reach.
        assert_eq!(trouble(&Url::parse("https://localhost:8443/v1").unwrap()), None);
    }
}

#[test]
fn the_environment_comes_first_as_python_had_it() {
    let system = windows("system.test:3128", "");
    for (set, expected) in [
        (&[("HTTPS_PROXY", "http://a.test:1")][..], "a.test:1"),
        (&[("https_proxy", "http://a.test:1")], "a.test:1"),
        // The lower-case spelling wins, also to switch one off.
        (&[("HTTPS_PROXY", "a.test:1"), ("https_proxy", "b.test:2")], "b.test:2"),
        (&[("HTTPS_PROXY", "a.test:1"), ("https_proxy", "")], "system.test:3128"),
        (&[("ALL_PROXY", "a.test:1")], "a.test:1"),
        (&[("ALL_PROXY", "a.test:1"), ("HTTPS_PROXY", "b.test:2")], "b.test:2"),
        (&[("HTTPS_PROXY", " b.test ")], "b.test:80"),
        (&[("HTTPS_PROXY", "https://b.test")], "b.test:443"),
        (&[("HTTPS_PROXY", "http://[fd00::1]:8080/")], "[fd00::1]:8080"),
        // One for plain http alone still says that the environment decides.
        (&[("HTTP_PROXY", "a.test:1")], "direct"),
        (&[("HTTPS_PROXY", "  ")], "system.test:3128"),
        (&[], "system.test:3128"),
        (&[("NO_PROXY", "*")], "direct"),
        (&[("NO_PROXY", "other.test")], "system.test:3128"),
        (&[("HTTPS_PROXY", "a.test:1"), ("no_proxy", ".service.test")], "direct"),
    ] {
        let settings = Settings::read(variables(set), || system.clone());
        assert_eq!(told(settings.way("api.service.test", 443)), expected, "{set:?}");
    }
    // Windows is not even asked where the environment decides.
    let decided = variables(&[("HTTPS_PROXY", "a.test:1")]);
    Settings::read(decided, || panic!("not asked"));
}

#[test]
fn no_proxy_takes_names_with_what_is_below_them_and_whole_addresses() {
    for (list, host, port, expected) in [
        ("service.test", "service.test", 443, true),
        ("service.test", "api.service.test", 443, true),
        (".service.test", "service.test", 443, true),
        ("*.service.test", "api.service.test", 443, true),
        ("service.test", "myservice.test", 443, false),
        ("service.test", "service.test.other", 443, false),
        ("a.test, SERVICE.test ,b.test", "api.service.test", 443, true),
        ("service.test:443", "api.service.test", 443, true),
        ("service.test:8443", "api.service.test", 443, false),
        ("service.test:many", "service.test", 443, false),
        ("https://service.test", "service.test", 443, true),
        ("a.test,*", "service.test", 443, true),
        ("", "service.test", 443, false),
        (",, .", "service.test", 443, false),
        ("10.0.0.1", "10.0.0.1", 443, true),
        ("0.0.1", "10.0.0.1", 443, false),
        ("10.0.0.0/8", "10.0.0.1", 443, false),
        ("[fd00::1]:443", "fd00::1", 443, true),
        ("fd00::1", "fd00:0::1", 443, true),
        ("fd00::1", "fd00::2", 443, false),
    ] {
        assert_eq!(no_proxy(list, host, port), expected, "{list} {host}");
    }
}

#[test]
fn the_proxy_and_the_exceptions_set_in_windows_are_taken() {
    let way = |server: &str, except: &str, host: &str| {
        let manual = windows(server, except);
        told(Settings::read(|_| None, || manual).way(host, 443))
    };
    let host = "api.service.test";
    for (server, expected) in [
        ("proxy.test:3128", "proxy.test:3128"),
        ("http://proxy.test:3128", "proxy.test:3128"),
        ("http=a.test:1;https=b.test:2;ftp=c.test:3", "b.test:2"),
        ("http=a.test:1 https=b.test:2", "b.test:2"),
        // Windows goes direct for a kind it has no address for, and to SOCKS if there is one.
        ("http=a.test:1", "direct"),
        ("http=a.test:1;socks=c.test:1080", "blocked"),
        ("socks=c.test:1080;https=b.test:2", "b.test:2"),
        ("", "direct"),
    ] {
        assert_eq!(way(server, "", host), expected, "{server}");
    }
    for (except, host, direct) in [
        ("*.service.test", host, true),
        ("*.service.test", "service.test", false),
        ("service.test", host, false),
        ("api.*.test;other", host, true),
        ("10.*", "10.1.2.3", true),
        ("<local>", "intranet", true),
        ("<local>", host, false),
        ("<local>", "fd00::1", false),
        ("a.test;<local>;API.service.TEST", host, true),
        ("https://api.service.test", host, true),
        ("http://api.service.test", host, false),
        ("api.service.test:8443", host, false),
        ("api.service.test:443", host, true),
        ("*", host, true),
    ] {
        let expected = if direct { "direct" } else { "proxy.test:80" };
        assert_eq!(way("proxy.test", except, host), expected, "{except} {host}");
    }
    // They belong to the proxy of Windows and say nothing about one of the environment.
    let set = Settings::read(variables(&[("ALL_PROXY", "a.test:1")]), || windows("", "*"));
    assert_eq!(told(set.way(host, 443)), "a.test:1");
}

#[test]
fn this_pc_goes_by_many_names_and_none_of_them_needs_a_proxy() {
    let set = variables(&[("HTTPS_PROXY", "a.test:1"), ("COMPUTERNAME", "DESK-1")]);
    let settings = Settings::read(set, Manual::default);
    for here in [
        "localhost",
        "LOCALHOST.",
        "models.localhost",
        "127.0.0.1",
        "127.9.9.9",
        "0.0.0.0",
        "[::1]",
        "::1",
        "[::ffff:127.0.0.1]",
        "desk-1",
        "Desk-1.local",
    ] {
        assert_eq!(told(settings.way(here, 443)), "direct", "{here}");
    }
    for other in ["localhost.test", "desk-1.test", "desk-10", "192.0.2.1", "[2001:db8::1]"] {
        assert_eq!(told(settings.way(other, 443)), "a.test:1", "{other}");
    }
}

#[test]
fn the_setup_check_hears_where_a_proxy_is_set() {
    assert!(report().is_none());
    let secret = "http://someone:made-up-password@proxy.test:8080";
    let _here = pretend(&[("ALL_PROXY", secret)], Manual::default());
    let Some(Report::Through { from, tls }) = report() else {
        panic!("a proxy is set")
    };
    assert_eq!((from, tls), ("ALL_PROXY", false));
    let _here = pretend(&[("ALL_PROXY", secret), ("NO_PROXY", "*")], Manual::default());
    assert!(report().is_none(), "nothing goes there");
    let script = Manual {
        script: true,
        ..Manual::default()
    };
    let _here = pretend(&[], script.clone());
    assert!(matches!(report(), Some(Report::Script)));
    assert_eq!(told(way("api.service.test", 443)), "direct");
    let _here = pretend(
        &[],
        Manual {
            server: Some("a.test:1".into()),
            ..script
        },
    );
    assert!(matches!(
        report(),
        Some(Report::Through {
            from: "Windows proxy settings",
            ..
        })
    ));
    let _here = pretend(&[("HTTPS_PROXY", "https://a.test")], Manual::default());
    assert_eq!(socket_trouble("api.service.test"), Some(NO_TLS_TO_IT));
    assert_eq!(socket_trouble("127.0.0.1"), None);
}
