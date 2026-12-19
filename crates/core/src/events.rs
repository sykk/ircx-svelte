//! Events the core sends to frontends. Serialized as JSON with a `type` field.

use serde::{Deserialize, Serialize};

use crate::settings::NetworkInfo;

/// Name of the per-network buffer that holds server messages.
pub const SERVER_BUFFER: &str = "*server*";

/// A saved network's id (its database row id).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NetworkId(pub i64);

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum CoreEvent {
    /// A network was added or its settings changed.
    NetworkUpdated {
        network: NetworkInfo,
    },
    NetworkRemoved {
        network: NetworkId,
    },
    Status {
        network: NetworkId,
        status: Status,
    },
    NetworkName {
        network: NetworkId,
        name: String,
    },
    /// Our own nick on this network.
    Nick {
        network: NetworkId,
        nick: String,
    },
    Joined {
        network: NetworkId,
        channel: String,
    },
    /// We left a channel (part or kick). On disconnect no `Parted` is sent;
    /// every channel of a network that isn't connected counts as not joined.
    Parted {
        network: NetworkId,
        channel: String,
    },
    /// A watched (MONITOR) nick came online or went offline.
    Presence {
        network: NetworkId,
        nick: String,
        online: bool,
    },
    /// The server's TLS certificate failed verification. Connecting stopped;
    /// the user can trust this exact certificate with `trust_certificate`.
    UntrustedCertificate {
        network: NetworkId,
        fingerprint: String,
        reason: String,
    },
    /// Everything in `buffer` up to `time` (ms) has been read, here or on
    /// another client (IRCv3 read markers).
    ReadMarker {
        network: NetworkId,
        buffer: String,
        time: i64,
    },
    /// Someone reacted to a message with an emoji, or took a reaction back.
    Reaction {
        network: NetworkId,
        buffer: String,
        /// The message reacted to.
        msgid: String,
        nick: String,
        emoji: String,
        remove: bool,
        own: bool,
        time: i64,
    },
    /// What the connection supports that the UI offers: replies and
    /// reactions need client tags (`message-tags`, not denied by
    /// CLIENTTAGDENY). Sent on registration and when caps change.
    Features {
        network: NetworkId,
        replies: bool,
        reactions: bool,
        typing: bool,
        /// Messages can be deleted (`draft/message-redaction`).
        redaction: bool,
        /// Several lines can go as one message (`draft/multiline`), within
        /// these limits.
        multiline: Option<MultilineLimits>,
        /// The connection is a soju account that can list and manage its
        /// networks (`soju.im/bouncer-networks`).
        bouncer: bool,
    },
    /// A message was deleted (by its sender, or a channel operator).
    Redacted {
        network: NetworkId,
        buffer: String,
        msgid: String,
        /// Who deleted it.
        by: String,
        reason: Option<String>,
    },
    /// The server refused to delete a message.
    RedactFailed {
        network: NetworkId,
        buffer: String,
        msgid: String,
        /// The server's explanation.
        reason: String,
    },
    /// The server answered a request for older messages
    /// ([`crate::Core::fetch_older`]); they arrived just before as `Line`s.
    /// `more` is false once the server has nothing older.
    OlderHistory {
        network: NetworkId,
        buffer: String,
        count: usize,
        more: bool,
    },
    /// Someone's typing state in a buffer changed (IRCv3 `+typing`).
    /// The UI expires `Active` after 6s and `Paused` after 30s on its own.
    Typing {
        network: NetworkId,
        buffer: String,
        nick: String,
        state: TypingState,
    },
    /// Plugins were turned on or off, or one stopped: ask for the list
    /// again.
    PluginsChanged,
    /// Show this buffer (e.g. after `/query nick`).
    BufferOpened {
        network: NetworkId,
        buffer: String,
    },
    BufferClosed {
        network: NetworkId,
        buffer: String,
    },
    /// The server confirmed you're away, or back (RPL_NOWAWAY / RPL_UNAWAY).
    OwnAway {
        network: NetworkId,
        away: bool,
        text: String,
    },
    /// The full member list of a channel, sorted for display.
    Users {
        network: NetworkId,
        channel: String,
        users: Vec<User>,
    },
    Topic {
        network: NetworkId,
        channel: String,
        topic: String,
    },
    Line(Line),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Status {
    Disconnected {
        error: Option<String>,
    },
    Connecting,
    Connected {
        nick: String,
    },
    /// Waiting to try again after the connection dropped.
    Reconnecting {
        attempt: u32,
        delay_ms: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub nick: String,
    /// Mode prefixes such as `@` or `@+` (with multi-prefix), highest first.
    pub prefix: String,
    pub away: bool,
    pub account: Option<String>,
}

impl User {
    pub(crate) fn new(nick: impl Into<String>) -> Self {
        Self {
            nick: nick.into(),
            prefix: String::new(),
            away: false,
            account: None,
        }
    }
}

/// The server's limits for one multiline message (`draft/multiline`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MultilineLimits {
    /// Total bytes of text, line breaks included.
    pub max_bytes: usize,
    /// How many IRC messages one batch may hold.
    pub max_lines: usize,
}

impl MultilineLimits {
    /// Parses a cap value like `max-bytes=4096,max-lines=100`. `max-bytes`
    /// is required; without `max-lines`, the line count is bounded by bytes.
    pub fn parse(value: &str) -> Option<Self> {
        let mut max_bytes = None;
        let mut max_lines = None;
        for item in value.split(',') {
            match item.split_once('=') {
                Some(("max-bytes", v)) => max_bytes = v.parse().ok(),
                Some(("max-lines", v)) => max_lines = v.parse().ok(),
                _ => {}
            }
        }
        let max_bytes = max_bytes.filter(|b| *b > 0)?;
        Some(Self {
            max_bytes,
            max_lines: max_lines.filter(|l| *l > 0).unwrap_or(max_bytes),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TypingState {
    Active,
    Paused,
    Done,
}

impl TypingState {
    pub fn as_str(self) -> &'static str {
        match self {
            TypingState::Active => "active",
            TypingState::Paused => "paused",
            TypingState::Done => "done",
        }
    }
}

/// One line to show in a buffer.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    pub network: NetworkId,
    /// Channel name, query nick, or [`SERVER_BUFFER`].
    pub buffer: String,
    /// Milliseconds since the Unix epoch (from `server-time` when available).
    pub time: i64,
    pub kind: LineKind,
    pub nick: Option<String>,
    /// Text with IRC formatting codes kept; the UI renders them.
    pub text: String,
    /// True if we sent it.
    pub own: bool,
    /// Mentions our nick, or is a private message to us.
    pub highlight: bool,
    /// The IRCv3 `msgid` tag, for replies and reactions.
    pub msgid: Option<String>,
    /// The msgid of the message this replies to (`+draft/reply`).
    #[serde(default)]
    pub reply_to: Option<String>,
    /// Fetched with chat history (sent while we weren't there): shown and
    /// stored, but never notified.
    #[serde(default)]
    pub history: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LineKind {
    Message,
    Notice,
    Action,
    Join,
    Part,
    Kick,
    Quit,
    Nick,
    Mode,
    Topic,
    Invite,
    Server,
    Error,
}

impl LineKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Notice => "notice",
            Self::Action => "action",
            Self::Join => "join",
            Self::Part => "part",
            Self::Kick => "kick",
            Self::Quit => "quit",
            Self::Nick => "nick",
            Self::Mode => "mode",
            Self::Topic => "topic",
            Self::Invite => "invite",
            Self::Server => "server",
            Self::Error => "error",
        }
    }

    /// Messages people wrote, as opposed to joins, server notes and so on.
    pub fn is_chat(self) -> bool {
        matches!(self, Self::Message | Self::Notice | Self::Action)
    }
}
