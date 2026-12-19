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
}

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
    pub(crate) fn normalized(mut self) -> Self {
        self.appearance = self.appearance.normalized();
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
    }
}
