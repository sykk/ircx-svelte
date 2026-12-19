//! Helpers for IRCv3 capability negotiation (`CAP`).

/// One capability advertised in `CAP LS 302` or `CAP NEW`, e.g. `sasl=PLAIN,EXTERNAL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cap {
    pub name: String,
    pub value: Option<String>,
}

impl Cap {
    /// For comma-separated values such as `sasl=PLAIN,EXTERNAL`.
    pub fn values(&self) -> impl Iterator<Item = &str> {
        self.value
            .as_deref()
            .unwrap_or("")
            .split(',')
            .filter(|v| !v.is_empty())
    }
}

/// Parses a space-separated capability list.
pub fn parse_list(list: &str) -> Vec<Cap> {
    list.split(' ')
        .filter(|c| !c.is_empty())
        .map(|c| match c.split_once('=') {
            Some((n, v)) => Cap {
                name: n.to_owned(),
                value: Some(v.to_owned()),
            },
            None => Cap {
                name: c.to_owned(),
                value: None,
            },
        })
        .collect()
}

/// Splits names from a `CAP ACK` list, stripping a leading `-` (disabled caps).
/// Returns `(enabled, disabled)`.
pub fn parse_ack(list: &str) -> (Vec<String>, Vec<String>) {
    let mut on = Vec::new();
    let mut off = Vec::new();
    for c in list.split(' ').filter(|c| !c.is_empty()) {
        match c.strip_prefix('-') {
            Some(name) => off.push(name.to_owned()),
            None => on.push(c.to_owned()),
        }
    }
    (on, off)
}

/// The capabilities this client knows how to use. Requested when offered.
pub const SUPPORTED: &[&str] = &[
    "account-notify",
    "account-tag",
    "away-notify",
    "batch",
    "cap-notify",
    "chathistory",
    "chghost",
    "draft/chathistory",
    // Joins/parts in history as real events (dropped for now) rather than
    // as messages from a "HistServ" bot.
    "draft/event-playback",
    "draft/message-redaction",
    "draft/multiline",
    "draft/read-marker",
    "echo-message",
    "extended-join",
    "invite-notify",
    "labeled-response",
    "message-tags",
    "multi-prefix",
    "sasl",
    "server-time",
    "soju.im/bouncer-networks",
    "soju.im/bouncer-networks-notify",
    "setname",
    "userhost-in-names",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_with_values() {
        let caps = parse_list("multi-prefix sasl=PLAIN,EXTERNAL  draft/chathistory=100");
        assert_eq!(caps.len(), 3);
        assert_eq!(caps[0].value, None);
        assert_eq!(caps[1].values().collect::<Vec<_>>(), ["PLAIN", "EXTERNAL"]);
        assert_eq!(caps[2].name, "draft/chathistory");
    }

    #[test]
    fn ack_with_disabled() {
        let (on, off) = parse_ack("sasl -echo-message ");
        assert_eq!(on, ["sasl"]);
        assert_eq!(off, ["echo-message"]);
    }
}
