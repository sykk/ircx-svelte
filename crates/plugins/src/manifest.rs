//! `plugin.json`: what a plugin is, what it may do, and its /commands.

use std::fmt;

use serde::{Deserialize, Serialize};

/// The plugin API (`wit/plugin.wit`) versions this host loads.
pub const API_VERSIONS: &[&str] = &["0.1"];

/// Something a plugin may do only once the user has allowed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Permission {
    /// See messages as they arrive or are sent.
    #[serde(rename = "messages:read")]
    MessagesRead,
    /// Send messages and notices.
    #[serde(rename = "messages:send")]
    MessagesSend,
    /// Change or stop messages you send.
    #[serde(rename = "messages:transform")]
    MessagesTransform,
    /// Send any IRC command.
    #[serde(rename = "irc:raw")]
    IrcRaw,
    /// Keep its own data.
    #[serde(rename = "storage")]
    Storage,
}

impl Permission {
    pub const ALL: [Permission; 5] = [
        Self::MessagesRead,
        Self::MessagesSend,
        Self::MessagesTransform,
        Self::IrcRaw,
        Self::Storage,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::MessagesRead => "messages:read",
            Self::MessagesSend => "messages:send",
            Self::MessagesTransform => "messages:transform",
            Self::IrcRaw => "irc:raw",
            Self::Storage => "storage",
        }
    }

    /// What granting it means, for the approval prompt.
    pub fn describe(self) -> &'static str {
        match self {
            Self::MessagesRead => "Read messages in every channel and conversation",
            Self::MessagesSend => "Send messages and notices as you",
            Self::MessagesTransform => "Change or stop messages you send",
            Self::IrcRaw => "Send any IRC command as you (kick, ban, change modes…)",
            Self::Storage => "Keep its own data on this computer",
        }
    }
}

impl fmt::Display for Permission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A /command a plugin adds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandSpec {
    /// Without the slash, e.g. "roll".
    pub name: String,
    /// What goes after it, e.g. "<dice, like 2d6>".
    #[serde(default)]
    pub usage: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    /// The plugin API version it was built for ("0.1").
    pub api: String,
    #[serde(default)]
    pub permissions: Vec<Permission>,
    #[serde(default)]
    pub commands: Vec<CommandSpec>,
}

impl Manifest {
    /// Reads and checks `plugin.json`. Errors say what to fix.
    pub fn parse(json: &str) -> Result<Self, String> {
        let mut m: Manifest =
            serde_json::from_str(json).map_err(|e| format!("plugin.json: {e}"))?;
        m.name = m.name.trim().to_owned();
        if m.name.is_empty() {
            return Err("plugin.json needs a \"name\".".into());
        }
        if !API_VERSIONS.contains(&m.api.as_str()) {
            return Err(format!(
                "Built for plugin API {}, but this ircx loads {}.",
                m.api,
                API_VERSIONS.join(", ")
            ));
        }
        m.permissions.sort();
        m.permissions.dedup();
        for c in &mut m.commands {
            c.name = c.name.trim().trim_start_matches('/').to_ascii_lowercase();
            let ok = !c.name.is_empty()
                && c.name.len() <= 32
                && c.name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
            if !ok {
                return Err(format!(
                    "\"{}\" can't be a command name: use up to 32 letters, digits and dashes.",
                    c.name
                ));
            }
        }
        let mut names: Vec<&str> = m.commands.iter().map(|c| c.name.as_str()).collect();
        names.sort();
        if let Some(w) = names.windows(2).find(|w| w[0] == w[1]) {
            return Err(format!("/{} is listed twice.", w[0]));
        }
        Ok(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_manifest() {
        let m = Manifest::parse(
            r#"{"name":" Dice ","api":"0.1","permissions":["storage","messages:read","storage"],
                "commands":[{"name":"/Roll","usage":"<dice>"}]}"#,
        )
        .unwrap();
        assert_eq!(m.name, "Dice");
        assert_eq!(
            m.permissions,
            [Permission::MessagesRead, Permission::Storage]
        );
        assert_eq!(m.commands[0].name, "roll");
    }

    #[test]
    fn refuses_what_it_cant_load() {
        let bad = [
            (r#"{"name":"x","api":"9.0"}"#, "plugin API 9.0"),
            (r#"{"name":"","api":"0.1"}"#, "needs a \"name\""),
            (
                r#"{"name":"x","api":"0.1","permissions":["files"]}"#,
                "unknown variant",
            ),
            (
                r#"{"name":"x","api":"0.1","commands":[{"name":"a b"}]}"#,
                "can't be a command",
            ),
            (
                r#"{"name":"x","api":"0.1","commands":[{"name":"a"},{"name":"A"}]}"#,
                "listed twice",
            ),
        ];
        for (json, want) in bad {
            let e = Manifest::parse(json).unwrap_err();
            assert!(e.contains(want), "{json}: {e}");
        }
    }
}
