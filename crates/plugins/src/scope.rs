//! Where a plugin may act: everywhere, or only in some conversations and
//! networks.

use serde::{Deserialize, Serialize};

use crate::NetworkId;

/// The conversation name for a server's own messages, as the core calls it.
pub const SERVER_BUFFER: &str = "*server*";

/// Where a plugin may act. Outside it, the plugin isn't told about
/// messages, its /commands are refused, it doesn't change what you send,
/// and what it asks to send or show there is refused.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Scope {
    #[default]
    Everywhere,
    /// Only these places. Empty means nowhere.
    Only { places: Vec<Place> },
}

/// A conversation, or with no `buffer` a whole network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    pub network: NetworkId,
    #[serde(default)]
    pub buffer: Option<String>,
}

impl Scope {
    /// Whether the plugin may act in this conversation. A network's server
    /// buffer needs the whole network.
    pub fn allows(&self, network: NetworkId, buffer: &str) -> bool {
        let Self::Only { places } = self else {
            return true;
        };
        let key = fold(buffer);
        places.iter().any(|p| {
            p.network == network
                && match &p.buffer {
                    None => true,
                    Some(b) => buffer != SERVER_BUFFER && fold(b) == key,
                }
        })
    }

    /// Whether the plugin may act anywhere on this network (raw lines can't
    /// be held to one conversation).
    pub fn allows_network(&self, network: NetworkId) -> bool {
        match self {
            Self::Everywhere => true,
            Self::Only { places } => places.iter().any(|p| p.network == network),
        }
    }

    /// Trims names, drops blank ones (they mean the whole network) and
    /// repeats, and conversations already covered by their whole network.
    pub fn normalized(self) -> Self {
        let Self::Only { places } = self else {
            return self;
        };
        let mut out: Vec<Place> = Vec::new();
        for mut p in places {
            p.buffer = p
                .buffer
                .map(|b| b.trim().to_owned())
                .filter(|b| !b.is_empty() && b != SERVER_BUFFER);
            let covered = out.iter().any(|o| {
                o.network == p.network
                    && match (&o.buffer, &p.buffer) {
                        (None, _) => true,
                        (Some(a), Some(b)) => fold(a) == fold(b),
                        (Some(_), None) => false,
                    }
            });
            if covered {
                continue;
            }
            if p.buffer.is_none() {
                out.retain(|o| o.network != p.network);
            }
            out.push(p);
        }
        Self::Only { places: out }
    }

    /// The same scope without the places on `network` (it was removed).
    pub fn without_network(self, network: NetworkId) -> Self {
        match self {
            Self::Everywhere => Self::Everywhere,
            Self::Only { mut places } => {
                places.retain(|p| p.network != network);
                Self::Only { places }
            }
        }
    }
}

/// RFC 1459 case folding, as the core and the UI fold conversation names.
fn fold(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '[' => '{',
            ']' => '}',
            '\\' => '|',
            '~' => '^',
            c => c.to_ascii_lowercase(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(network: NetworkId, buffer: Option<&str>) -> Place {
        Place {
            network,
            buffer: buffer.map(str::to_owned),
        }
    }

    #[test]
    fn everywhere_allows_everything() {
        assert!(Scope::Everywhere.allows(1, "#a"));
        assert!(Scope::Everywhere.allows(9, SERVER_BUFFER));
        assert!(Scope::Everywhere.allows_network(9));
    }

    #[test]
    fn only_some_places() {
        let s = Scope::Only {
            places: vec![place(1, Some("#Rust[s]")), place(2, None)],
        };
        assert!(s.allows(1, "#rust{S}"), "case-folded the IRC way");
        assert!(!s.allows(1, "#go"));
        assert!(!s.allows(1, SERVER_BUFFER), "one channel isn't the network");
        assert!(s.allows(2, "#anything") && s.allows(2, "alice") && s.allows(2, SERVER_BUFFER));
        assert!(!s.allows(3, "#rust[s]"));
        assert!(s.allows_network(1) && s.allows_network(2) && !s.allows_network(3));
        assert!(
            !Scope::Only { places: vec![] }.allows(1, "#a"),
            "empty is nowhere"
        );
    }

    #[test]
    fn normalizing() {
        let s = Scope::Only {
            places: vec![
                place(1, Some(" #a ")),
                place(1, Some("#A")),
                place(1, Some("")),
                place(2, Some("#b")),
                place(2, Some(SERVER_BUFFER)),
                place(2, Some("#c")),
                place(3, Some("#d")),
            ],
        }
        .normalized();
        assert_eq!(
            s,
            Scope::Only {
                places: vec![place(1, None), place(2, None), place(3, Some("#d"))]
            },
            "a whole network covers its conversations; the server buffer means the network"
        );
        assert_eq!(
            s.without_network(1),
            Scope::Only {
                places: vec![place(2, None), place(3, Some("#d"))]
            }
        );
        let json = serde_json::to_value(Scope::Everywhere).unwrap();
        assert_eq!(json, serde_json::json!({"kind": "everywhere"}));
    }
}
