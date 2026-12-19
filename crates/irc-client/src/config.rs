use std::fmt;

use serde::{Deserialize, Serialize};

/// How to connect to one network.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    /// Verify the server's TLS certificate. Prefer `tls_pin` for self-signed
    /// servers; turning this off accepts any certificate.
    #[serde(default = "yes")]
    pub tls_verify: bool,
    /// SHA-256 of a certificate the user chose to trust even though normal
    /// verification rejects it (lowercase hex, no separators).
    #[serde(default)]
    pub tls_pin: Option<String>,
    /// A PEM file holding a client certificate and its private key, sent
    /// during the TLS handshake (CertFP) and used for SASL EXTERNAL.
    #[serde(default)]
    pub client_cert: Option<std::path::PathBuf>,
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
    /// On a soju bouncer, the network this connection is for: sent as
    /// `BOUNCER BIND <id>` after logging in, before registration ends
    /// (`soju.im/bouncer-networks`).
    #[serde(default)]
    pub bouncer_network: Option<String>,
}

impl Config {
    pub fn new(host: impl Into<String>, port: u16, tls: bool, nick: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            port,
            tls,
            tls_verify: true,
            tls_pin: None,
            client_cert: None,
            nick: nick.into(),
            username: None,
            realname: None,
            server_password: None,
            sasl: None,
            channels: Vec::new(),
            bouncer_network: None,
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

/// SASL credentials, used with SCRAM-SHA-256 when the server offers it,
/// otherwise PLAIN.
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
