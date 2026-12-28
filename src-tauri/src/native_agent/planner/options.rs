//! What a person may set for their model in the shell, read as model_config.py
//! reads it: the reply's size everywhere, effort and hosts on OpenRouter only.
use super::limits::REPLY_TOKENS;
use serde_json::{json, Value};

const EFFORTS: [&str; 6] = ["none", "minimal", "low", "medium", "high", "xhigh"];
/// Measured there to be faster and as good: this model's effort and the hosts to try first.
const FAST: (&str, &str, &str) = ("qwen/qwen4-35b-a3b", "minimal", "PrimeIntellect,Inworld,DeepInfra");
const MAX_HOSTS: usize = 16;

pub(super) struct Options {
    tokens: u64,
    effort: Option<&'static str>,
    hosts: Vec<String>,
}

impl Options {
    pub(super) fn new(provider: &str, model: &str, lookup: &dyn Fn(&str) -> Option<String>) -> Self {
        let set = |name: &str| lookup(name).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        let tokens = set("VAYUN_MAX_TOKENS")
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|&n| n > 0)
            .map_or(REPLY_TOKENS, u64::from);
        if provider != "openrouter" {
            return Self {
                tokens,
                effort: None,
                hosts: Vec::new(),
            };
        }
        let (effort, hosts) = if model == FAST.0 { (FAST.1, FAST.2) } else { ("", "") };
        let effort = set("VAYUN_REASONING").unwrap_or_else(|| effort.into()).to_lowercase();
        Self {
            tokens,
            effort: EFFORTS.into_iter().find(|known| *known == effort),
            hosts: set("VAYUN_HOSTS")
                .unwrap_or_else(|| hosts.into())
                .split(',')
                .map(str::trim)
                .filter(|host| {
                    (1..=64).contains(&host.len())
                        && !host.eq_ignore_ascii_case("default")
                        && host.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
                })
                .take(MAX_HOSTS)
                .map(str::to_owned)
                .collect(),
        }
    }

    pub(super) fn apply(&self, body: &mut Value) {
        body["max_tokens"] = json!(self.tokens);
        if let Some(effort) = self.effort {
            body["reasoning"] = json!({"effort":effort});
        }
        if !self.hosts.is_empty() {
            body["provider"] = json!({"order":self.hosts});
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(provider: &str, model: &str, set: &[(&str, &str)]) -> Value {
        let lookup = |name: &str| set.iter().find(|(key, _)| *key == name).map(|(_, v)| (*v).to_owned());
        let mut body = json!({});
        Options::new(provider, model, &lookup).apply(&mut body);
        body
    }

    #[test]
    fn a_reply_limit_is_a_positive_number_or_the_default() {
        assert_eq!(body("openai", "m", &[]), json!({"max_tokens":REPLY_TOKENS}));
        assert_eq!(
            body("custom", "m", &[("VAYUN_MAX_TOKENS", " 1200 ")]),
            json!({"max_tokens":1200})
        );
        for bad in ["0", "-4", "many", "1.5", "99999999999999"] {
            assert_eq!(
                body("ollama", "m", &[("VAYUN_MAX_TOKENS", bad)])["max_tokens"],
                REPLY_TOKENS
            );
        }
    }

    #[test]
    fn only_openrouter_is_asked_for_an_effort_or_for_hosts() {
        let set = [("VAYUN_REASONING", "High"), ("VAYUN_HOSTS", "A, default ,B b")];
        for provider in ["openai", "anthropic", "google", "deepseek", "custom", "lmstudio"] {
            assert_eq!(body(provider, "m", &set), json!({"max_tokens":REPLY_TOKENS}));
        }
        let asked = body("openrouter", "m", &set);
        assert_eq!(asked["reasoning"], json!({"effort":"high"}));
        assert_eq!(asked["provider"], json!({"order":["A","B b"]}));
        assert_eq!(body("openrouter", "m", &[]), json!({"max_tokens":REPLY_TOKENS}));
        let fast = body("openrouter", FAST.0, &[]);
        assert_eq!(fast["reasoning"]["effort"], "minimal");
        assert_eq!(fast["provider"]["order"].as_array().unwrap().len(), 3);
        let plain = [("VAYUN_REASONING", "default"), ("VAYUN_HOSTS", "default")];
        assert_eq!(body("openrouter", FAST.0, &plain), json!({"max_tokens":REPLY_TOKENS}));
    }
}
