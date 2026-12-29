//! A realtime socket behind a proxy, on real WinHTTP with a made-up proxy on this computer. No service is reached.
use super::quiet::{alone, wine};
use super::*;
use crate::proxy::tests::{pretend, Fake, Pretend};
use std::net::{Ipv4Addr, TcpListener};

const SECRET: &str = "synthetic-key-of-a-service";

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

fn open(endpoint: &Endpoint) -> Option<TransportFault> {
    let key = Credential::new(SECRET.into()).unwrap();
    connect(endpoint, &key, soon(), &|| false, &Bell::default()).err()
}

fn through(address: &str) -> Pretend {
    pretend(&[("HTTPS_PROXY", address)], Default::default())
}

#[test]
fn a_socket_goes_through_the_proxy_as_tls_to_the_service_and_never_shows_it_the_key() {
    let _alone = alone();
    let fake = Fake::start(false);
    let _here = through(&fake.address());
    let endpoint = Endpoint::gemini();
    // It hangs up after the first bytes.
    assert_eq!(open(&endpoint), Some(TransportFault::Failed));
    let seen = fake.finish();
    if wine() {
        // Its CONNECT would hold the key, so the proxy is not even asked.
        assert!(seen.is_empty());
        assert_eq!(proxy_trouble(endpoint.host()), Some(EXPOSED));
        eprintln!("Not checked: a socket through a proxy. Wine shows it the key.");
        return;
    }
    assert!(!seen.is_empty(), "the proxy was never asked");
    assert_eq!(proxy_trouble(endpoint.host()), Some(proxy::NOT_THROUGH));
    for seen in &seen {
        seen.holds_only_tls_for(endpoint.host(), &[SECRET, "x-goog-api-key", "/ws/"]);
        assert!(!seen.head.to_ascii_lowercase().contains("proxy-authorization"));
    }
}

/// Past the check of what the CONNECT holds, for Wine. The "key" is made up.
fn past(host: &str) -> Option<TransportFault> {
    let Way::Through(proxy) = proxy::way(host, HTTPS_PORT) else {
        panic!("a proxy is set")
    };
    let place = Place {
        host: host.into(),
        port: HTTPS_PORT,
        flags: FLAG_SECURE,
        answer: Duration::from_secs(5),
        proxy: Some(proxy),
    };
    let key = Credential::new(SECRET.into()).unwrap();
    connect_to(place, &Endpoint::openai(), &key, soon(), &|| false, &Bell::default()).err()
}

#[test]
fn what_follows_the_connect_is_tls() {
    let _alone = alone();
    let fake = Fake::start(false);
    let _here = through(&fake.address());
    assert_eq!(past("service.test"), Some(TransportFault::Failed));
    let seen = fake.finish();
    seen.first()
        .expect("the proxy was never asked")
        .holds_only_tls_for("service.test", &[]);
}

#[test]
fn a_proxy_gets_its_own_login_and_its_refusal_is_no_word_about_the_key() {
    let _alone = alone();
    let fake = Fake::start(true);
    let here = through(&format!("http://someone:made-up%21@127.0.0.1:{}", fake.port));
    assert_eq!(past("service.test"), Some(TransportFault::Failed));
    let seen = fake.finish();
    let last = seen.last().expect("the proxy was never asked");
    if wine() {
        eprintln!("Not checked: the login. Wine sends none with a CONNECT.");
    } else {
        // "someone:made-up!"
        assert!(last.head.contains("Basic c29tZW9uZTptYWRlLXVwIQ=="));
        last.holds_only_tls_for("service.test", &[SECRET]);
    }
    drop(here);
    // Without a login the proxy says no. Nobody's key was refused, and the Windows account is not tried.
    let fake = Fake::start(true);
    let _here = through(&fake.address());
    assert_eq!(past("service.test"), Some(TransportFault::Failed));
    let seen = fake.finish();
    assert!(!seen.is_empty() && seen.iter().all(|seen| seen.inside.is_empty()));
}

#[test]
fn a_proxy_that_a_socket_cannot_use_is_not_gone_around() {
    let _alone = alone();
    for (unusable, why) in [
        ("socks5://127.0.0.1:9", proxy::UNUSABLE),
        ("https://127.0.0.1:9", proxy::NO_TLS_TO_IT),
    ] {
        let _here = through(unusable);
        let began = Instant::now();
        assert_eq!(open(&Endpoint::openai()), Some(TransportFault::Failed));
        assert!(began.elapsed() < Duration::from_secs(1), "nothing was tried");
        assert_eq!(proxy_trouble(Endpoint::openai().host()), Some(why));
    }
    assert_eq!(proxy_trouble(Endpoint::openai().host()), None);
    // Nor may one ever see a socket without TLS, which only a test can ask for.
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let place = Place {
        host: "service.test".into(),
        port: HTTPS_PORT,
        flags: 0,
        answer: Duration::from_secs(1),
        proxy: Some(Proxy::here(listener.local_addr().unwrap().port())),
    };
    let key = Credential::new(SECRET.into()).unwrap();
    let opened = connect_to(place, &Endpoint::openai(), &key, soon(), &|| false, &Bell::default());
    assert_eq!(opened.err(), Some(TransportFault::Failed));
    assert!(listener.accept().is_err());
}
