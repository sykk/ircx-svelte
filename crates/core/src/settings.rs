//! Saved network settings. Passwords are not stored here; see [`crate::secrets`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::NetworkId;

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
    /// SHA-256 (hex) of a certificate the user chose to trust.
    #[serde(default)]
    pub tls_pin: Option<String>,
    /// PEM file with a client certificate and key (CertFP, SASL EXTERNAL).
    #[serde(default)]
    pub client_cert: Option<String>,
    pub nick: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub realname: Option<String>,
    /// SASL account name (SCRAM-SHA-256 or PLAIN). The password lives in the keyring.
    #[serde(default)]
    pub sasl_username: Option<String>,
    #[serde(default = "yes")]
    pub autoconnect: bool,
    /// Channels to join on connect. Kept up to date as you join and part.
    #[serde(default)]
    pub channels: Vec<String>,
    /// Nicks to watch with MONITOR (online/offline notices).
    #[serde(default)]
    pub monitor: Vec<String>,
    /// Set on a network a soju bouncer provides. It connects with its
    /// account's server and login, bound to this network.
    #[serde(default)]
    pub bouncer: Option<BouncerLink>,
    /// What this network is told when you go away after being idle.
    /// `None` uses [`DEFAULT_AWAY_MESSAGE`].
    #[serde(default)]
    pub away_message: Option<String>,
}

/// The away message auto-away uses when a network has none of its own.
pub const DEFAULT_AWAY_MESSAGE: &str = "Away from the keyboard";

/// A network on a soju bouncer account (`soju.im/bouncer-networks`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BouncerLink {
    /// The bouncer account: the network whose server and login this uses.
    pub account: NetworkId,
    /// The network's id on the bouncer.
    pub netid: String,
    /// What the bouncer last said about it: name, host, port, tls,
    /// nickname, realname, state (connected, connecting, disconnected),
    /// error. Never the password.
    #[serde(default)]
    pub attrs: BTreeMap<String, String>,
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
            tls_pin: None,
            client_cert: None,
            nick: nick.into(),
            username: None,
            realname: None,
            sasl_username: None,
            autoconnect: true,
            channels: Vec::new(),
            monitor: Vec::new(),
            bouncer: None,
            away_message: None,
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
        self.tls_pin = clean(self.tls_pin).map(|p| p.replace(':', "").to_ascii_lowercase());
        self.client_cert = clean(self.client_cert);
        self.away_message = clean(self.away_message);
        self.channels = clean_list(self.channels);
        self.monitor = clean_list(self.monitor);
        self
    }
}

/// Trims items and drops empty ones and case-insensitive duplicates.
fn clean_list(v: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in v.into_iter().map(|c| c.trim().to_owned()) {
        if !item.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(&item)) {
            out.push(item);
        }
    }
    out
}

/// App-wide settings (the Notifications page).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    /// Words that highlight a message on every network, besides your nick.
    pub highlight_words: Vec<String>,
    /// Nicks whose messages never highlight (they're still shown).
    pub hushed_nicks: Vec<String>,
    pub notify_highlights: bool,
    pub notify_direct_messages: bool,
    pub notify_watched_online: bool,
    /// Local times ("22:00") between which no notifications are shown.
    pub quiet_hours: Option<QuietHours>,
    /// With a tray icon, closing the window keeps ircx running there.
    pub close_to_tray: bool,
    /// Let people see when you're typing to them (IRCv3 `+typing`).
    pub send_typing: bool,
    /// How the window looks (the Appearance page). Saved on its own with
    /// [`crate::Core::set_appearance`].
    pub appearance: Appearance,
    /// Minutes without using ircx before every network is told you're away.
    /// `None` never does.
    pub away_after: Option<u32>,
    /// Conversations and networks that don't follow the defaults above.
    /// Saved on their own with [`crate::Core::set_notify_level`].
    pub notify_rules: Vec<NotifyRule>,
}

/// How much one conversation (or a whole network) may interrupt you.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotifyLevel {
    /// Every live message from someone else.
    All,
    /// Highlights only, direct messages included only when they highlight.
    Highlights,
    /// No desktop notifications, and no highlight badge. Unread counts still rise.
    Mute,
}

/// A notification level for one conversation, or for a whole network when
/// `buffer` is `None`. A conversation's own rule wins over its network's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyRule {
    pub network: crate::NetworkId,
    #[serde(default)]
    pub buffer: Option<String>,
    pub level: NotifyLevel,
}

/// How the window looks. Only the UI reads these; the core keeps them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Appearance {
    /// "system", "dark", "light", or the folder name of an installed theme.
    pub theme: String,
    /// An accent swatch's name, or `None` for the theme's own.
    pub accent: Option<String>,
    /// "compact", "comfortable" or "spacious".
    pub density: String,
    /// "off", "short" (14:05) or "seconds" (14:05:09).
    pub timestamps: String,
    /// "system", "12h" or "24h".
    pub clock: String,
    pub nick_colors: bool,
    /// Colours, bold, italics and so on sent in messages.
    pub irc_formatting: bool,
    /// Message text size in px.
    pub text_size: u8,
    /// Whole-window scale in percent.
    pub scale: u16,
    pub compact_sidebar: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            accent: None,
            density: "comfortable".into(),
            timestamps: "short".into(),
            clock: "system".into(),
            nick_colors: true,
            irc_formatting: true,
            text_size: 14,
            scale: 100,
            compact_sidebar: false,
        }
    }
}

impl Appearance {
    /// Unknown choices go back to their defaults; sizes stay in range.
    pub(crate) fn normalized(mut self) -> Self {
        let d = Self::default();
        let pick = |v: String, allowed: &[&str], default: String| {
            if allowed.contains(&v.as_str()) {
                v
            } else {
                default
            }
        };
        self.density = pick(
            self.density,
            &["compact", "comfortable", "spacious"],
            d.density,
        );
        self.timestamps = pick(self.timestamps, &["off", "short", "seconds"], d.timestamps);
        self.clock = pick(self.clock, &["system", "12h", "24h"], d.clock);
        let theme = self.theme.trim();
        self.theme = if theme.is_empty() || theme.contains(['/', '\\']) || theme.starts_with('.') {
            d.theme
        } else {
            theme.to_owned()
        };
        self.accent = self
            .accent
            .map(|a| a.trim().to_owned())
            .filter(|a| !a.is_empty());
        self.text_size = self.text_size.clamp(11, 20);
        self.scale = self.scale.clamp(70, 200);
        self
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            highlight_words: Vec::new(),
            hushed_nicks: Vec::new(),
            notify_highlights: true,
            notify_direct_messages: true,
            notify_watched_online: true,
            quiet_hours: None,
            close_to_tray: true,
            send_typing: true,
            appearance: Appearance::default(),
            away_after: None,
            notify_rules: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuietHours {
    pub start: String,
    pub end: String,
}

impl QuietHours {
    /// Whether `now` ("HH:MM") falls in the range, which may wrap midnight.
    pub fn contains(&self, now: &str) -> bool {
        let (s, e) = (self.start.as_str(), self.end.as_str());
        if s <= e {
            s <= now && now < e
        } else {
            now >= s || now < e
        }
    }
}

impl AppSettings {
    /// The level set for this conversation, else for its network, else `None`
    /// (the defaults apply).
    pub fn notify_level(&self, network: crate::NetworkId, buffer: &str) -> Option<NotifyLevel> {
        let key = crate::buffer_key(buffer);
        let rule = |b: Option<&str>| {
            self.notify_rules
                .iter()
                .find(|r| {
                    r.network == network
                        && r.buffer.as_deref().map(crate::buffer_key).as_deref() == b
                })
                .map(|r| r.level)
        };
        rule(Some(&key)).or_else(|| rule(None))
    }

    /// Whether a line should become a desktop notification, going by the
    /// levels and defaults. Quiet hours and window focus are the caller's.
    pub fn wants_notification(&self, line: &crate::Line) -> bool {
        let Some(nick) = line.nick.as_deref() else {
            return false;
        };
        if line.own || line.history || !line.kind.is_chat() || line.buffer == crate::SERVER_BUFFER {
            return false;
        }
        let hushed = self
            .hushed_nicks
            .iter()
            .any(|h| crate::buffer_key(h) == crate::buffer_key(nick));
        match self.notify_level(line.network, &line.buffer) {
            Some(NotifyLevel::Mute) => false,
            Some(NotifyLevel::All) => !hushed,
            Some(NotifyLevel::Highlights) => line.highlight,
            None if !line.highlight => false,
            None if line.buffer.starts_with(['#', '&']) => self.notify_highlights,
            None => self.notify_direct_messages,
        }
    }

    pub(crate) fn normalized(mut self) -> Self {
        self.appearance = self.appearance.normalized();
        self.away_after = self.away_after.filter(|m| *m > 0).map(|m| m.min(24 * 60));
        // One rule per conversation (and per network); the last one set wins.
        let mut rules: Vec<NotifyRule> = Vec::new();
        for mut r in self.notify_rules.into_iter().rev() {
            r.buffer = r
                .buffer
                .map(|b| b.trim().to_owned())
                .filter(|b| !b.is_empty());
            let key = r.buffer.as_deref().map(crate::buffer_key);
            if !rules.iter().any(|o| {
                o.network == r.network && o.buffer.as_deref().map(crate::buffer_key) == key
            }) {
                rules.push(r);
            }
        }
        rules.reverse();
        self.notify_rules = rules;
        self.highlight_words = clean_list(self.highlight_words);
        self.hushed_nicks = clean_list(self.hushed_nicks);
        let hhmm = |t: &str| {
            let b = t.as_bytes();
            b.len() == 5
                && b[2] == b':'
                && t[..2].parse::<u8>().is_ok_and(|h| h < 24)
                && t[3..].parse::<u8>().is_ok_and(|m| m < 60)
        };
        if let Some(q) = &self.quiet_hours
            && (!hhmm(&q.start) || !hhmm(&q.end))
        {
            self.quiet_hours = None;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_hours_wrap_midnight() {
        let night = QuietHours {
            start: "22:00".into(),
            end: "07:00".into(),
        };
        assert!(night.contains("23:30") && night.contains("03:00") && !night.contains("12:00"));
        assert!(!night.contains("07:00"));
        let lunch = QuietHours {
            start: "12:00".into(),
            end: "13:00".into(),
        };
        assert!(lunch.contains("12:30") && !lunch.contains("13:30"));
    }

    #[test]
    fn app_settings_normalize() {
        let s = AppSettings {
            highlight_words: vec![" deploy ".into(), "Deploy".into(), "".into()],
            quiet_hours: Some(QuietHours {
                start: "25:00".into(),
                end: "07:00".into(),
            }),
            ..Default::default()
        }
        .normalized();
        assert_eq!(s.highlight_words, ["deploy"]);
        assert_eq!(s.quiet_hours, None);

        let never = AppSettings {
            away_after: Some(0),
            ..Default::default()
        };
        assert_eq!(never.normalized().away_after, None);
        let long = AppSettings {
            away_after: Some(100_000),
            ..Default::default()
        };
        assert_eq!(long.normalized().away_after, Some(24 * 60), "at most a day");
    }

    #[test]
    fn away_message_is_trimmed() {
        let mut s = NetworkSettings::new("irc.example", 6697, true, "me");
        s.away_message = Some("  ".into());
        assert_eq!(s.clone().normalized().away_message, None);
        s.away_message = Some(" lunch ".into());
        assert_eq!(s.normalized().away_message.as_deref(), Some("lunch"));
    }

    fn rule(network: i64, buffer: Option<&str>, level: NotifyLevel) -> NotifyRule {
        NotifyRule {
            network: crate::NetworkId(network),
            buffer: buffer.map(str::to_owned),
            level,
        }
    }

    fn line(buffer: &str, nick: &str, highlight: bool) -> crate::Line {
        crate::Line {
            network: crate::NetworkId(1),
            buffer: buffer.into(),
            time: 0,
            kind: crate::LineKind::Message,
            nick: Some(nick.into()),
            text: "hello".into(),
            own: false,
            highlight,
            msgid: None,
            reply_to: None,
            history: false,
        }
    }

    #[test]
    fn a_conversation_level_wins_over_its_network() {
        let s = AppSettings {
            notify_rules: vec![
                rule(1, None, NotifyLevel::Mute),
                rule(1, Some("#Rust"), NotifyLevel::All),
            ],
            ..Default::default()
        };
        let id = crate::NetworkId(1);
        assert_eq!(
            s.notify_level(id, "#rust"),
            Some(NotifyLevel::All),
            "case-folded"
        );
        assert_eq!(s.notify_level(id, "#other"), Some(NotifyLevel::Mute));
        assert_eq!(s.notify_level(crate::NetworkId(2), "#rust"), None);
    }

    #[test]
    fn levels_decide_notifications() {
        let mut s = AppSettings::default();
        // Defaults: highlights and direct messages (which always highlight).
        assert!(s.wants_notification(&line("#a", "bob", true)));
        assert!(!s.wants_notification(&line("#a", "bob", false)));
        assert!(s.wants_notification(&line("bob", "bob", true)));
        s.notify_highlights = false;
        assert!(!s.wants_notification(&line("#a", "bob", true)));

        s.notify_rules = vec![rule(1, Some("#a"), NotifyLevel::All)];
        assert!(
            s.wants_notification(&line("#a", "bob", false)),
            "every message"
        );
        assert!(
            !s.wants_notification(&line("#b", "bob", true)),
            "elsewhere, the defaults"
        );
        s.hushed_nicks = vec!["Bob".into()];
        assert!(
            !s.wants_notification(&line("#a", "bob", false)),
            "hushed still hushed"
        );
        s.hushed_nicks.clear();

        let mut own = line("#a", "me", false);
        own.own = true;
        assert!(!s.wants_notification(&own));
        let mut old = line("#a", "bob", true);
        old.history = true;
        assert!(!s.wants_notification(&old));
        let mut join = line("#a", "bob", false);
        join.kind = crate::LineKind::Join;
        assert!(!s.wants_notification(&join));

        s.notify_rules = vec![rule(1, None, NotifyLevel::Highlights)];
        s.notify_highlights = false;
        assert!(
            s.wants_notification(&line("#a", "bob", true)),
            "overrides the off default"
        );
        assert!(!s.wants_notification(&line("#a", "bob", false)));

        s.notify_rules = vec![rule(1, None, NotifyLevel::Mute)];
        s.notify_highlights = true;
        assert!(!s.wants_notification(&line("#a", "bob", true)));
        assert!(!s.wants_notification(&line("bob", "bob", true)));
    }

    #[test]
    fn notify_rules_normalize() {
        let s = AppSettings {
            notify_rules: vec![
                rule(1, Some("#a"), NotifyLevel::All),
                rule(1, Some(" #A "), NotifyLevel::Mute),
                rule(1, Some(""), NotifyLevel::Highlights),
                rule(2, Some("#a"), NotifyLevel::All),
            ],
            ..Default::default()
        }
        .normalized();
        assert_eq!(
            s.notify_rules,
            [
                rule(1, Some("#A"), NotifyLevel::Mute),
                rule(1, None, NotifyLevel::Highlights),
                rule(2, Some("#a"), NotifyLevel::All),
            ],
            "one per conversation, the last wins; an empty buffer means the network"
        );
        let json = serde_json::to_value(&s.notify_rules[1]).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"network": 1, "buffer": null, "level": "highlights"})
        );
    }
}
