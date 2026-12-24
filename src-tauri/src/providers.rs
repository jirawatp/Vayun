//! The one list of model providers. The bridge and the windows read the same file.

use std::sync::LazyLock;

use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provider {
    pub id: String,
    /// The variable that holds its key. Providers that run locally have none.
    pub key_variable: Option<String>,
    /// Its server, or none when the person gives the address.
    pub address: Option<String>,
}

pub static PROVIDERS: LazyLock<Vec<Provider>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../bridge/openskydive_bridge/providers.json"))
        .expect("providers.json lists the providers")
});

/// The variable that gives the bridge the address of a server of the person's own.
pub const ADDRESS_VARIABLE: &str = "VAYUN_API_BASE";

/// The variable a task cannot start without: the key, or the address of a server of the person's own, whose key is
/// optional. None for a provider that runs locally.
pub fn required_variable(id: &str) -> Option<&'static str> {
    let provider = find(id)?;
    if provider.address.is_none() {
        return Some(ADDRESS_VARIABLE);
    }
    provider.key_variable.as_deref()
}

pub fn find(id: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|provider| provider.id == id)
}
