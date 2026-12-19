//! A single IRC connection.
//!
//! [`Client::connect`] opens a TCP (optionally TLS) connection, registers
//! (CAP negotiation, SASL PLAIN, NICK/USER), answers PINGs and reports
//! everything that happens as an [`Event`] stream. Send messages through the
//! cloneable [`Client`] handle.
//!
//! Not yet handled (later phases): reconnect with backoff, SASL EXTERNAL /
//! SCRAM, self-signed certificate pinning, flood control.

pub mod codec;
mod config;
mod event;
mod session;
mod transport;

pub use config::{Config, Sasl, Secret};
pub use event::Event;
pub use irc_proto as proto;
pub use session::Client;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("TLS error: {0}")]
    Tls(String),
    #[error("invalid server name for TLS: {0}")]
    InvalidServerName(String),
    #[error("connection is closed")]
    Closed,
}
