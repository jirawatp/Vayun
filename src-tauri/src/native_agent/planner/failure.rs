//! Why a model request failed, in a sentence a person can act on. The texts
//! and their order are failure.py's. A provider's own words choose between
//! them and are then dropped: they can repeat the request or part of a key.
//! So a few phrases are matched here that failure.py shows as they come.
use super::UNAVAILABLE;
use regex::Regex;
use std::sync::LazyLock;

pub(super) const TOO_LARGE: &str = "The model request was too large (HTTP 413). Start a new task for the remaining steps or choose a provider that accepts larger requests in Settings → Models.";
const NO_CREDIT: &str = "Your model account is out of credits.";
const KEY_REFUSED: &str = "The model key was refused. Paste a new one from the tray icon: Setup and keys…";
const BUSY: &str = "The model is busy right now. Try again in a moment.";
const CONTEXT_FULL: &str = "The task's conversation grew longer than the model can read at once. Start a new task for the rest, or choose a model with a larger context window in Settings → Models.";
const NOT_AVAILABLE: &str = "That model isn't available. Pick another in Settings → Models.";
const NOT_OFFERED: &str =
    "The provider doesn't offer that model, or its address is wrong (404). Check both in Settings → Models.";
pub(super) const TIMED_OUT: &str =
    "The model did not answer in time. Try again, or pick a faster model in Settings → Models.";
pub(super) const NOT_CONNECTED: &str = "Could not connect securely to the model provider.";
/// Plain http to another computer promised no security to lose.
pub(super) const NOT_REACHED: &str =
    "Could not connect to your model server. Check that it runs and its address in Settings → Models.";
pub(super) const NOT_RUNNING: &str =
    "No model server answers on this PC. Start it, wait until it has loaded the model, then try again.";

static KNOWN: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    [
        (
            r"more credits|insufficient (credits|funds|balance)|payment required|credit balance is too low|insufficient_quota",
            NO_CREDIT,
        ),
        (
            r"no auth credentials|user not found|invalid.{0,20}api key|incorrect api key|unauthori[sz]ed|api key (not valid|expired)|api_key_invalid",
            KEY_REFUSED,
        ),
        (r"rate.?limit|too many tokens.{0,40}(wait|per (minute|hour|day))", BUSY),
        (
            r"context.?(length|window)|context (size|limit)|maximum (context|prompt length)|(prompt|input) (is )?too long|too many tokens|range of input length|exceeded model token limit|\b(prompt|input)\b[^.]{0,60}exceeds (the )?max(imum)? (length|number of tokens)",
            CONTEXT_FULL,
        ),
        (
            r"no endpoints found|model.{0,20}not (found|exist)",
            NOT_AVAILABLE,
        ),
    ]
    .into_iter()
    .filter_map(|(pattern, sentence)| Some((Regex::new(&format!("(?i){pattern}")).ok()?, sentence)))
    .collect()
});

/// A request that got no response. A connection that takes too long is no slow model.
pub(super) fn of(error: &reqwest::Error, unreachable: &'static str) -> &'static str {
    if error.is_connect() {
        unreachable
    } else if error.is_timeout() {
        TIMED_OUT
    } else {
        UNAVAILABLE
    }
}

/// The status decides where it says enough. The body can only pick one of the sentences above.
pub(super) fn sentence(status: u16, body: &[u8]) -> &'static str {
    match status {
        413 => return TOO_LARGE,
        402 => return NO_CREDIT,
        401 => return KEY_REFUSED,
        429 => {
            let said = String::from_utf8_lossy(body);
            let credit = KNOWN.first().is_some_and(|(pattern, _)| pattern.is_match(&said));
            return if credit { NO_CREDIT } else { BUSY };
        }
        _ => {}
    }
    let said = String::from_utf8_lossy(body);
    if let Some((_, sentence)) = KNOWN.iter().find(|(pattern, _)| pattern.is_match(&said)) {
        return sentence;
    }
    match status {
        400 | 422 => "The model provider rejected the request format for this model.",
        403 => "The model provider denied access (HTTP 403).",
        404 => NOT_OFFERED,
        408 | 504 => TIMED_OUT,
        500..=599 => "The model provider reported a server error.",
        _ => UNAVAILABLE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Names of servers that never get an address, so that a connection only runs out of time.
    struct Silent;

    impl reqwest::dns::Resolve for Silent {
        fn resolve(&self, _: reqwest::dns::Name) -> reqwest::dns::Resolving {
            Box::pin(std::future::pending())
        }
    }

    #[test]
    fn a_connection_that_runs_out_of_time_is_no_slow_model() {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .no_proxy()
            .dns_resolver(std::sync::Arc::new(Silent))
            .connect_timeout(std::time::Duration::from_millis(20))
            .build()
            .unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let error = runtime
            .block_on(client.get("http://models.example.test/v1").send())
            .unwrap_err();
        assert!(error.is_timeout() && error.is_connect());
        assert_eq!(of(&error, NOT_CONNECTED), NOT_CONNECTED);
    }

    #[test]
    fn a_provider_error_becomes_one_fixed_sentence_and_never_its_own_words() {
        for (status, body, expected) in [
            (402, "", NO_CREDIT),
            (401, "", KEY_REFUSED),
            (429, "slow down", BUSY),
            (429, r#"{"error":{"message":"insufficient credits"}}"#, NO_CREDIT),
            (413, "invalid api key", TOO_LARGE),
            (404, "", NOT_OFFERED),
            (404, "The model `x` does not exist, model x not found", NOT_AVAILABLE),
            (400, "This model's maximum context length is 4096 tokens", CONTEXT_FULL),
            (400, "Prompt is too long: 9000 tokens", CONTEXT_FULL),
            (403, "Incorrect API key provided: abc", KEY_REFUSED),
            (400, "API key not valid. Please pass a valid API key.", KEY_REFUSED),
            (
                400,
                "Your credit balance is too low to access the API. Go to Plans & Billing.",
                NO_CREDIT,
            ),
            (429, r#"{"error":{"code":"insufficient_quota"}}"#, NO_CREDIT),
            (504, "", TIMED_OUT),
            (301, "https://elsewhere.invalid", UNAVAILABLE),
        ] {
            assert_eq!(sentence(status, body.as_bytes()), expected, "{status} {body}");
        }
        let echoed = "synthetic goal text";
        for status in [400, 403, 404, 418, 500, 503] {
            assert!(!sentence(status, echoed.as_bytes()).contains(echoed));
        }
        assert_eq!(sentence(500, &[0xff, 0xfe]), sentence(502, b""));
        assert_eq!(KNOWN.len(), 5);
    }
}
