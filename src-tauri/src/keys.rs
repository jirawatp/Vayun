//! Where an API key comes from: the environment, then the login shell, then the system keychain.
//! Keys are never written to a file of ours.

use crate::mcp_native::scrub;
use crate::providers::{self, PROVIDERS};

pub const SERVICE: &str = "com.jirawatp.vayun";

pub trait KeyVault: Send + Sync {
    fn get(&self, variable: &str) -> Option<String>;
    fn set(&self, variable: &str, key: &str) -> Result<(), String>;
}

/// The variable that holds each provider's key. Providers that run locally need none.
pub fn key_variable(provider: &str) -> Option<&'static str> {
    providers::find(provider)?.key_variable.as_deref()
}

fn is_known(variable: &str) -> bool {
    PROVIDERS.iter().any(|provider| provider.key_variable.as_deref() == Some(variable))
}

/// Whether the value is a key (`KEY_VARIABLES` in model_config.py). A region and a workspace are looked up here too.
fn is_secret(variable: &str) -> bool {
    is_known(variable) || variable == crate::brain::NEEDS[0]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum KeySource {
    /// This process's environment or the login shell's.
    Environment,
    Keychain,
}

/// The key and where it was found: the environment first, then the keychain. A key found is hidden in all later text.
pub fn locate_key(
    variable: &str,
    shell: &dyn Fn(&str) -> Option<String>,
    vault: &dyn KeyVault,
) -> Option<(String, KeySource)> {
    let from_shell = shell(variable).map(|key| (key, KeySource::Environment));
    from_shell
        .or_else(|| vault.get(variable).map(|key| (key, KeySource::Keychain)))
        .filter(|(key, _)| !key.is_empty())
        .inspect(|(key, _)| {
            if is_secret(variable) {
                scrub::remember(key);
            }
        })
}

pub fn find_key(variable: &str, shell: &dyn Fn(&str) -> Option<String>, vault: &dyn KeyVault) -> Option<String> {
    locate_key(variable, shell, vault).map(|(key, _)| key)
}

pub fn store_key(vault: &dyn KeyVault, variable: &str, key: &str) -> Result<(), String> {
    if !is_known(variable) {
        return Err(format!("{variable} is not a key Vayun uses"));
    }
    let key = key.trim();
    if key.is_empty() {
        return Err("The key is empty".into());
    }
    scrub::remember(key);
    vault.set(variable, key)
}

/// The system keychain: Keychain on macOS, Credential Manager on Windows, Secret Service on Linux.
pub struct SystemVault;

impl KeyVault for SystemVault {
    fn get(&self, variable: &str) -> Option<String> {
        keyring::Entry::new(SERVICE, variable).ok()?.get_password().ok()
    }

    fn set(&self, variable: &str, key: &str) -> Result<(), String> {
        let entry = keyring::Entry::new(SERVICE, variable).map_err(|e| e.to_string())?;
        entry.set_password(key).map_err(|e| e.to_string())
    }
}

#[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
mod tests {
    use super::*;
    use keyring::credential::CredentialPersistence;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[test]
    fn the_default_keyring_backend_persists_keys() {
        // keyring falls back to an in-memory store on a platform it has no backend feature for.
        let persistence = keyring::default::default_credential_builder().persistence();
        assert!(matches!(persistence, CredentialPersistence::UntilDelete));
    }

    #[derive(Default)]
    struct MemoryVault(Mutex<HashMap<String, String>>);

    impl KeyVault for MemoryVault {
        fn get(&self, variable: &str) -> Option<String> {
            self.0.lock().unwrap().get(variable).cloned()
        }
        fn set(&self, variable: &str, key: &str) -> Result<(), String> {
            self.0.lock().unwrap().insert(variable.into(), key.into());
            Ok(())
        }
    }

    fn none(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn each_provider_keeps_its_own_key() {
        let vault = MemoryVault::default();
        let variables: Vec<_> = PROVIDERS.iter().filter_map(|provider| key_variable(&provider.id)).collect();
        for variable in &variables {
            store_key(&vault, variable, &format!("key for {variable}")).unwrap();
        }
        for variable in variables {
            assert_eq!(find_key(variable, &none, &vault), Some(format!("key for {variable}")));
        }
    }

    #[test]
    fn each_provider_names_its_key_variable() {
        let expected = [
            ("openrouter", Some("OPENROUTER_API_KEY")),
            ("anthropic", Some("ANTHROPIC_API_KEY")),
            ("openai", Some("OPENAI_API_KEY")),
            ("google", Some("GEMINI_API_KEY")),
            ("deepseek", Some("DEEPSEEK_API_KEY")),
            ("ollama", None),
            ("lmstudio", None),
            ("custom", Some("VAYUN_API_KEY")),
        ];
        for (provider, variable) in expected {
            assert_eq!(key_variable(provider), variable, "{provider}");
        }
    }

    #[test]
    fn a_key_that_was_looked_up_or_stored_is_hidden_from_then_on() {
        let vault = MemoryVault::default();
        let (stored, shell) = ("made up phrase", "other made up phrase");
        let text = format!("{shell}, {stored}");
        let shown = |text: &str| scrub::Scrubber::fixture().text(text);
        vault.set("OPENAI_API_KEY", stored).unwrap();
        assert_eq!(shown(&text), text);
        find_key("OPENAI_API_KEY", &none, &vault).unwrap();
        assert_eq!(shown(&text), "other [redacted], [redacted]");
        find_key("DASHSCOPE_API_KEY", &|_| Some(shell.into()), &vault).unwrap();
        assert_eq!(shown(&text), "[redacted], [redacted]");
        // Replacing a key hides both.
        store_key(&vault, "OPENAI_API_KEY", " third made up one ").unwrap();
        assert_eq!(shown("third made up one, made up phrase"), "[redacted], [redacted]");
    }

    #[test]
    fn a_region_or_a_workspace_is_not_hidden() {
        for (variable, value) in [
            ("DASHSCOPE_REGION", "singapore"),
            ("DASHSCOPE_WORKSPACE_ID", "made-up-workspace"),
        ] {
            let found = find_key(variable, &|_| Some(value.into()), &MemoryVault::default());
            assert_eq!(found.as_deref(), Some(value));
            assert_eq!(scrub::Scrubber::fixture().text(value), value);
        }
    }

    #[test]
    fn the_shell_wins_over_the_keychain() {
        let vault = MemoryVault::default();
        vault.set("OPENROUTER_API_KEY", "from-keychain").unwrap();
        let shell = |_: &str| Some("from-shell".to_string());
        assert_eq!(
            find_key("OPENROUTER_API_KEY", &shell, &vault),
            Some("from-shell".into())
        );
    }

    #[test]
    fn the_keychain_is_used_when_the_shell_has_nothing() {
        let vault = MemoryVault::default();
        vault.set("OPENROUTER_API_KEY", "from-keychain").unwrap();
        assert_eq!(
            find_key("OPENROUTER_API_KEY", &none, &vault),
            Some("from-keychain".into())
        );
    }

    #[test]
    fn where_the_key_was_found_is_named() {
        let vault = MemoryVault::default();
        vault.set("OPENROUTER_API_KEY", "from-keychain").unwrap();
        let shell = |_: &str| Some("from-shell".to_string());
        assert_eq!(
            locate_key("OPENROUTER_API_KEY", &shell, &vault),
            Some(("from-shell".into(), KeySource::Environment))
        );
        assert_eq!(
            locate_key("OPENROUTER_API_KEY", &none, &vault),
            Some(("from-keychain".into(), KeySource::Keychain))
        );
    }

    #[test]
    fn nothing_anywhere_is_none() {
        assert_eq!(find_key("OPENROUTER_API_KEY", &none, &MemoryVault::default()), None);
    }

    #[test]
    fn an_empty_stored_key_counts_as_none() {
        let vault = MemoryVault::default();
        vault.set("OPENROUTER_API_KEY", "").unwrap();
        assert_eq!(find_key("OPENROUTER_API_KEY", &none, &vault), None);
    }

    #[test]
    fn the_demo_provider_needs_no_key() {
        assert_eq!(key_variable("demo"), None);
    }

    #[test]
    fn only_known_variables_can_be_stored() {
        assert!(store_key(&MemoryVault::default(), "PATH", "x").is_err());
        assert!(store_key(&MemoryVault::default(), "OPENROUTER_API_KEY", "sk").is_ok());
    }

    #[test]
    fn an_empty_key_is_refused() {
        assert!(store_key(&MemoryVault::default(), "OPENROUTER_API_KEY", "  ").is_err());
    }
}
