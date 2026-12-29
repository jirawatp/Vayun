//! The words of one sentence, asked of OpenRouter's transcription address over HTTPS ([`words::URL`], nothing else).
//!
//! * One request at a time, never retried or redirected. The key is only in its `Authorization` header. A proxy that is
//!   set passes the encrypted connection on ([`crate::proxy`]) and sees neither.
//! * It runs on the app's async runtime and is given up at its deadline, on [`Scribe::cancel`], when the connection's
//!   [`Cancel`] flag is set, or when its owner goes. After that no answer of it can come.
//! * Faults are kinds only: no error text, answer or key is kept or logged.
use std::future::{poll_fn, Future};
use std::pin::pin;
use std::sync::mpsc::{self, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::task::Poll;
use std::time::Duration;

use reqwest::header::{HeaderValue, AUTHORIZATION, CONTENT_TYPE};
use reqwest::{redirect, retry, Client, Method, Request, Url};
use tauri::async_runtime::JoinHandle;

use super::super::realtime::{
    connection::{Bell, Cancel, Credential, RingAtEnd, Scribe, TransportFault},
    voice::{words, TurnId},
};

const CONNECT: Duration = Duration::from_secs(4);

type Answer = Result<Vec<u8>, TransportFault>;

/// The transcription of one connection's sentences, with the key that opened it.
pub(super) struct Writer {
    key: Arc<Credential>,
    runner: Runner<TurnId>,
}

impl Writer {
    pub(super) fn new(key: Arc<Credential>, cancel: Cancel) -> Self {
        Self {
            key,
            runner: Runner::new(cancel),
        }
    }
}

impl Scribe for Writer {
    fn url(&self) -> &str {
        words::URL
    }

    fn start(&mut self, turn: TurnId, body: Vec<u8>, timeout: Duration) -> Result<(), TransportFault> {
        let client = client().ok_or(TransportFault::Failed)?;
        let request = request(&self.key, body).ok_or(TransportFault::Failed)?;
        self.runner.start(turn, timeout, ask(client, request))
    }

    fn poll(&mut self) -> Option<(TurnId, Answer)> {
        self.runner.poll()
    }

    fn cancel(&mut self) {
        self.runner.cancel();
    }

    fn rings(&self, bell: &Bell) -> bool {
        self.runner.cancel.bell().is(bell)
    }
}

/// One request in flight and where its answer comes. Dropping it ends the request.
struct Running<I> {
    id: I,
    answer: mpsc::Receiver<Answer>,
    task: JoinHandle<()>,
}

impl<I> Drop for Running<I> {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Runner<I> {
    cancel: Cancel,
    running: Option<Running<I>>,
}

impl<I: Copy> Runner<I> {
    fn new(cancel: Cancel) -> Self {
        Self { cancel, running: None }
    }

    /// An error means that `request` was never polled, so nothing was sent.
    fn start(
        &mut self,
        id: I,
        timeout: Duration,
        request: impl Future<Output = Answer> + Send + 'static,
    ) -> Result<(), TransportFault> {
        if self.running.is_some() {
            return Err(TransportFault::Failed);
        }
        if self.cancel.is_cancelled() {
            return Err(TransportFault::Closed);
        }
        let (tx, answer) = mpsc::sync_channel(1);
        let cancel = self.cancel.clone();
        // The bell is the last field: it rings when the answer is there, or when it is known that none will come.
        let out = (tx, RingAtEnd(cancel.bell().clone()));
        let task = tauri::async_runtime::spawn(async move {
            let out = out;
            let _ = out.0.try_send(within(timeout, &cancel, request).await);
        });
        self.running = Some(Running { id, answer, task });
        Ok(())
    }

    fn poll(&mut self) -> Option<(I, Answer)> {
        let answer = match self.running.as_ref()?.answer.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(TransportFault::Failed),
        };
        self.running.take().map(|ended| (ended.id, answer))
    }

    fn cancel(&mut self) {
        self.running = None;
    }
}

/// The whole request inside its deadline. It also ends on the stop flag, even while the connection's own thread waits
/// in a send.
async fn within(timeout: Duration, cancel: &Cancel, request: impl Future<Output = Answer>) -> Answer {
    let mut request = pin!(request);
    let watched = poll_fn(|cx| match cancel.poll_cancelled(cx) {
        Poll::Ready(()) => Poll::Ready(Err(TransportFault::Closed)),
        Poll::Pending => request.as_mut().poll(cx),
    });
    tokio::time::timeout(timeout, watched)
        .await
        .unwrap_or(Err(TransportFault::Timeout))
}

/// As `decision::client`, for HTTPS only. rustls offers nothing older than TLS 1.2.
fn client() -> Option<&'static Client> {
    static CLIENT: OnceLock<Option<Client>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            // Keep the provider another component installed.
            if rustls::crypto::CryptoProvider::get_default().is_none() {
                #[allow(deprecated)]
                let _ = rustls::crypto::ring::default_provider().install_default();
            }
            rustls::crypto::CryptoProvider::get_default()?;
            crate::proxy::honour(Client::builder())
                .https_only(true)
                .redirect(redirect::Policy::none())
                .retry(retry::never())
                .connect_timeout(CONNECT)
                .pool_max_idle_per_host(1)
                .pool_idle_timeout(Duration::from_secs(15))
                .build()
                .ok()
        })
        .as_ref()
}

fn request(key: &Credential, body: Vec<u8>) -> Option<Request> {
    let parts = ["Bearer ", key.secret()];
    let mut bearer = Vec::with_capacity(parts.iter().map(|part| part.len()).sum());
    for part in parts {
        bearer.extend_from_slice(part.as_bytes());
    }
    let value = HeaderValue::from_bytes(&bearer);
    bearer.fill(0);
    std::hint::black_box(&bearer);
    let mut value = value.ok()?;
    value.set_sensitive(true);
    let mut request = Request::new(Method::POST, Url::parse(words::URL).ok()?);
    let headers = request.headers_mut();
    headers.insert(AUTHORIZATION, value);
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    *request.body_mut() = Some(body.into());
    Some(request)
}

async fn ask(client: &'static Client, request: Request) -> Answer {
    let mut response = client.execute(request).await.map_err(|e| kind(&e))?;
    accepted(response.status().as_u16())?;
    if response.content_length().is_some_and(|n| n > words::MAX_ANSWER as u64) {
        return Err(TransportFault::TooLarge);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| kind(&e))? {
        add(&mut bytes, &chunk, words::MAX_ANSWER)?;
    }
    Ok(bytes)
}

fn kind(error: &reqwest::Error) -> TransportFault {
    if error.is_timeout() {
        TransportFault::Timeout
    } else {
        TransportFault::Failed
    }
}

fn accepted(status: u16) -> Result<(), TransportFault> {
    match status {
        200 => Ok(()),
        300..=399 => Err(TransportFault::Redirected),
        _ => Err(TransportFault::Refused),
    }
}

/// One more piece of an answer of at most `max` bytes.
fn add(bytes: &mut Vec<u8>, chunk: &[u8], max: usize) -> Result<(), TransportFault> {
    if chunk.len() > max.saturating_sub(bytes.len()) {
        return Err(TransportFault::TooLarge);
    }
    bytes.extend_from_slice(chunk);
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Synthetic requests only. The one socket goes to a made-up proxy on this PC.
    use super::*;
    use std::future::{pending, ready};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    const LONG: Duration = Duration::from_secs(60);

    fn answered(runner: &mut Runner<u8>) -> (u8, Answer) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(answer) = runner.poll() {
                return answer;
            }
            assert!(Instant::now() < deadline, "no answer came");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_request_is_answered_once_and_only_one_runs() {
        let mut runner = Runner::new(Cancel::default());
        assert_eq!(runner.poll(), None);
        runner.start(1, LONG, ready(Ok(b"{}".to_vec()))).unwrap();
        assert_eq!(answered(&mut runner), (1, Ok(b"{}".to_vec())));
        assert_eq!(runner.poll(), None);
        runner.start(2, LONG, pending()).unwrap();
        assert_eq!(runner.start(3, LONG, ready(Ok(vec![]))), Err(TransportFault::Failed));
        assert_eq!(runner.poll(), None, "the refused one never ran");
    }

    #[test]
    fn a_cancelled_request_never_answers_and_the_next_one_does() {
        let mut runner = Runner::new(Cancel::default());
        runner.start(1, LONG, ready(Ok(vec![1]))).unwrap();
        runner.cancel();
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(runner.poll(), None);
        runner.start(2, LONG, ready(Ok(vec![2]))).unwrap();
        assert_eq!(answered(&mut runner), (2, Ok(vec![2])));
    }

    #[test]
    fn a_deadline_a_stop_and_a_crash_each_end_the_request() {
        let cancel = Cancel::default();
        let mut runner = Runner::new(cancel.clone());
        runner.start(1, Duration::from_millis(40), pending()).unwrap();
        assert_eq!(answered(&mut runner), (1, Err(TransportFault::Timeout)));
        let crash = poll_fn(|_| -> Poll<Answer> { panic!("synthetic") });
        runner.start(2, LONG, crash).unwrap();
        assert_eq!(answered(&mut runner), (2, Err(TransportFault::Failed)));
        runner.start(3, LONG, pending()).unwrap();
        cancel.cancel();
        assert_eq!(answered(&mut runner), (3, Err(TransportFault::Closed)));
        assert_eq!(runner.start(4, LONG, pending()), Err(TransportFault::Closed));
    }

    #[test]
    fn the_connections_thread_is_woken_for_an_answer_a_deadline_and_a_crash() {
        let cancel = Cancel::default();
        let mut runner = Runner::new(cancel.clone());
        let later = |time| async move {
            tokio::time::sleep(Duration::from_millis(time)).await;
            Ok(vec![1])
        };
        runner.start(1, LONG, later(60)).unwrap();
        let began = Instant::now();
        let woken = |runner: &mut Runner<u8>| {
            cancel.bell().wait(LONG);
            assert!(began.elapsed() < LONG / 2, "nobody rang");
            runner.poll().expect("it rang before the answer was there")
        };
        assert_eq!(woken(&mut runner), (1, Ok(vec![1])));
        runner.start(2, Duration::from_millis(40), pending()).unwrap();
        assert_eq!(woken(&mut runner), (2, Err(TransportFault::Timeout)));
        let crash = async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            panic!("synthetic")
        };
        runner.start(3, LONG, crash).unwrap();
        assert_eq!(woken(&mut runner), (3, Err(TransportFault::Failed)));
    }

    #[test]
    fn a_request_that_waits_is_looked_at_once_and_still_ends_with_the_stop() {
        static LOOKS: AtomicUsize = AtomicUsize::new(0);
        let cancel = Cancel::default();
        let mut runner = Runner::new(cancel.clone());
        let waits = poll_fn(|_| {
            LOOKS.fetch_add(1, Ordering::AcqRel);
            Poll::Pending
        });
        runner.start(1, LONG, waits).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(LOOKS.load(Ordering::Acquire), 1, "it woke up for nothing");
        let began = Instant::now();
        cancel.cancel();
        assert_eq!(answered(&mut runner), (1, Err(TransportFault::Closed)));
        assert!(began.elapsed() < LONG / 2);
    }

    #[test]
    fn an_answer_is_bounded_and_only_a_plain_200_is_read() {
        let mut bytes = Vec::new();
        assert_eq!(add(&mut bytes, b"1234", 6), Ok(()));
        assert_eq!(add(&mut bytes, b"567", 6), Err(TransportFault::TooLarge));
        assert_eq!(add(&mut bytes, b"56", 6), Ok(()));
        assert_eq!(bytes, b"123456");
        assert_eq!(accepted(200), Ok(()));
        for status in [301, 302, 307, 308] {
            assert_eq!(accepted(status), Err(TransportFault::Redirected));
        }
        for status in [201, 204, 400, 401, 402, 429, 500] {
            assert_eq!(accepted(status), Err(TransportFault::Refused));
        }
    }

    #[test]
    fn a_proxy_passes_a_sentence_on_without_reading_it_or_the_key() {
        use crate::proxy::tests::{pretend, Fake};
        let fake = Fake::start(false);
        let _here = pretend(&[("HTTPS_PROXY", &fake.address())], Default::default());
        let key = Credential::new("synthetic-key-of-a-service".into()).unwrap();
        let request = request(&key, b"{\"input_audio\":\"synthetic sound\"}".to_vec()).unwrap();
        // The runtime of this thread, since only this thread has the made-up proxy.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let answer = runtime.block_on(ask(client().unwrap(), request));
        assert_eq!(answer, Err(TransportFault::Failed), "the made-up one hangs up");
        let seen = fake.finish();
        assert_eq!(seen.len(), 1, "sent once");
        seen[0].holds_only_tls_for("openrouter.ai", &[key.secret(), "synthetic sound", "Bearer"]);
    }

    #[test]
    fn the_key_goes_only_into_a_sensitive_header_to_the_one_address() {
        let secret = "x".repeat(16);
        let key = Credential::new(secret.clone()).unwrap();
        let request = request(&key, b"{}".to_vec()).unwrap();
        assert_eq!((request.method(), request.url().as_str()), (&Method::POST, words::URL));
        assert_eq!(request.url().scheme(), "https");
        let value = &request.headers()[AUTHORIZATION];
        assert_eq!(value.to_str().unwrap(), format!("Bearer {secret}"));
        assert!(value.is_sensitive());
        assert_eq!(request.headers()[CONTENT_TYPE], "application/json");
        assert_eq!(request.body().and_then(|body| body.as_bytes()), Some(&b"{}"[..]));
        assert!(!format!("{request:?}").contains(&secret));
    }
}
