//! Saved network settings. Passwords are not stored here; see [`crate::secrets`].

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkSettings {
    /// Shown in the sidebar. Replaced by the server's NETWORK name if empty.
    #[serde(default)]
    pub name: String,
    pub host: String,
    pub port: u16,
    pub tls: bool,
    #[serde(default = "yes")]
    pub tls_verify: bool,
    pub nick: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub realname: Option<String>,
    /// SASL PLAIN account name. The password lives in the keyring.
    #[serde(default)]
    pub sasl_username: Option<String>,
    #[serde(default = "yes")]
    pub autoconnect: bool,
    /// Channels to join on connect. Kept up to date as you join and part.
    #[serde(default)]
    pub channels: Vec<String>,
}

fn yes() -> bool {
    true
}

impl NetworkSettings {
    pub fn new(host: impl Into<String>, port: u16, tls: bool, nick: impl Into<String>) -> Self {
        Self {
            name: String::new(),
            host: host.into(),
            port,
            tls,
            tls_verify: true,
            nick: nick.into(),
            username: None,
            realname: None,
            sasl_username: None,
            autoconnect: true,
            channels: Vec::new(),
        }
    }

    /// Trims whitespace and drops empty optional fields.
    pub(crate) fn normalized(mut self) -> Self {
        let clean = |o: Option<String>| o.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        self.name = self.name.trim().to_owned();
        self.host = self.host.trim().to_owned();
        self.nick = self.nick.trim().to_owned();
        self.username = clean(self.username);
        self.realname = clean(self.realname);
        self.sasl_username = clean(self.sasl_username);
        self.channels = self
            .channels
            .into_iter()
            .map(|c| c.trim().to_owned())
            .filter(|c| !c.is_empty())
            .collect();
        self
    }
}

/// What the UI sends when adding or editing a network.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkForm {
    pub settings: NetworkSettings,
    /// `None` leaves the saved password unchanged; `Some("")` removes it.
    #[serde(default)]
    pub sasl_password: Option<String>,
    #[serde(default)]
    pub server_password: Option<String>,
}

/// A saved network as the UI sees it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkInfo {
    pub id: crate::NetworkId,
    pub settings: NetworkSettings,
    pub has_sasl_password: bool,
    pub has_server_password: bool,
}
