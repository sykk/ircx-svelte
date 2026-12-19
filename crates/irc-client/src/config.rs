use std::fmt;

use serde::{Deserialize, Serialize};

/// How to connect to one network.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    /// Verify the server's TLS certificate. Turn off only for servers with
    /// self-signed certificates you trust (certificate pinning comes later).
    #[serde(default = "yes")]
    pub tls_verify: bool,
    pub nick: String,
    /// Defaults to the nick.
    #[serde(default)]
    pub username: Option<String>,
    /// Defaults to the nick.
    #[serde(default)]
    pub realname: Option<String>,
    /// Server password (`PASS`). Most networks don't use this.
    #[serde(default)]
    pub server_password: Option<Secret>,
    #[serde(default)]
    pub sasl: Option<Sasl>,
    /// Channels to join once registered.
    #[serde(default)]
    pub channels: Vec<String>,
}

impl Config {
    pub fn new(host: impl Into<String>, port: u16, tls: bool, nick: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            port,
            tls,
            tls_verify: true,
            nick: nick.into(),
            username: None,
            realname: None,
            server_password: None,
            sasl: None,
            channels: Vec::new(),
        }
    }

    pub(crate) fn username(&self) -> &str {
        self.username.as_deref().unwrap_or(&self.nick)
    }

    pub(crate) fn realname(&self) -> &str {
        self.realname.as_deref().unwrap_or(&self.nick)
    }
}

fn yes() -> bool {
    true
}

/// SASL credentials. Only PLAIN for now.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sasl {
    pub username: String,
    pub password: Secret,
}

/// A string that is never printed by `Debug`.
#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

impl From<&str> for Secret {
    fn from(s: &str) -> Self {
        Self(s.to_owned())
    }
}

impl From<String> for Secret {
    fn from(s: String) -> Self {
        Self(s)
    }
}
