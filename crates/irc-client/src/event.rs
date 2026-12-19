use irc_proto::Message;

/// Something that happened on the connection.
#[derive(Debug, Clone)]
pub enum Event {
    /// Registration finished (`001`). `nick` is the nick the server gave us.
    Registered {
        nick: String,
    },
    /// The server told us its network name (`NETWORK=` in `005`).
    NetworkName(String),
    /// Capabilities that are now enabled.
    CapsEnabled(Vec<String>),
    /// Capabilities that were removed or disabled.
    CapsDisabled(Vec<String>),
    /// The values the server gave newly enabled capabilities, such as
    /// `("draft/multiline", "max-bytes=4096,max-lines=100")`. Sent just
    /// before the matching `CapsEnabled`.
    CapValues(Vec<(String, String)>),
    SaslSucceeded {
        account: Option<String>,
        /// The mechanism that worked, e.g. `SCRAM-SHA-256`.
        mechanism: String,
    },
    SaslFailed {
        reason: String,
    },
    /// Our own nick changed.
    NickChanged {
        old: String,
        new: String,
    },
    /// The server has a Strict Transport Security policy: reconnect with TLS
    /// on this port. The connection closes right after this event.
    StsUpgrade {
        port: u16,
    },
    /// Any message from the server (except PING/PONG/AUTHENTICATE).
    ///
    /// If the server doesn't support `echo-message`, our own PRIVMSG,
    /// NOTICE and TAGMSG are also reported here, with our nick as the source,
    /// so the UI can treat both cases the same way.
    Message(Message),
    /// The connection ended. `error` is `None` after a clean QUIT.
    Disconnected {
        error: Option<String>,
    },
}
