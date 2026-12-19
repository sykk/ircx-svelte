//! A single IRC connection.
//!
//! [`Client::connect`] opens a TCP (optionally TLS) connection, registers
//! (CAP negotiation, SASL EXTERNAL/SCRAM-SHA-256/PLAIN, NICK/USER), answers PINGs and reports
//! everything that happens as an [`Event`] stream. Send messages through the
//! cloneable [`Client`] handle.
//!
//! Reconnecting is up to the caller (see chat-core). Not yet handled: flood control.

pub mod codec;
mod config;
mod event;
mod scram;
mod session;
mod transport;

pub use config::{Config, Sasl, Secret};
pub use event::Event;
pub use irc_proto as proto;
pub use session::Client;
pub use transport::fingerprint;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("TLS error: {0}")]
    Tls(String),
    /// Normal verification rejected the certificate and it isn't pinned.
    #[error("the server's certificate isn't trusted ({reason})")]
    UntrustedCert { fingerprint: String, reason: String },
    #[error("couldn't load the client certificate: {0}")]
    ClientCert(String),
    #[error("invalid server name for TLS: {0}")]
    InvalidServerName(String),
    #[error("connection is closed")]
    Closed,
}
