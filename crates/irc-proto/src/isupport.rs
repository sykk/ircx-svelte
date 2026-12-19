//! `RPL_ISUPPORT` (005) tokens: the server's advertised features and limits.

use std::collections::HashMap;

use crate::Message;
use crate::casemap::CaseMapping;

#[derive(Debug, Clone, Default)]
pub struct ISupport {
    tokens: HashMap<String, Option<String>>,
}

impl ISupport {
    /// Merges the tokens from one `005` reply. Servers send several.
    /// The first param is our nick and the last is the "are supported" text.
    pub fn apply(&mut self, msg: &Message) {
        let n = msg.params.len();
        if n < 3 {
            return;
        }
        for token in &msg.params[1..n - 1] {
            if let Some(name) = token.strip_prefix('-') {
                self.tokens.remove(name);
            } else if let Some((k, v)) = token.split_once('=') {
                self.tokens.insert(k.to_owned(), Some(unescape(v)));
            } else {
                self.tokens.insert(token.clone(), None);
            }
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.tokens.get(key).map(|v| v.as_deref().unwrap_or(""))
    }

    pub fn network(&self) -> Option<&str> {
        self.get("NETWORK").filter(|n| !n.is_empty())
    }

    /// Characters that start a channel name. Defaults to `#&`.
    pub fn chantypes(&self) -> &str {
        self.get("CHANTYPES").unwrap_or("#&")
    }

    pub fn is_channel(&self, target: &str) -> bool {
        target
            .chars()
            .next()
            .is_some_and(|c| self.chantypes().contains(c))
    }

    pub fn casemapping(&self) -> CaseMapping {
        CaseMapping::from_token(self.get("CASEMAPPING"))
    }

    /// The four `CHANMODES` groups: list modes, always-arg, arg-when-set, no-arg.
    pub fn chanmodes(&self) -> [String; 4] {
        let raw = self.get("CHANMODES").unwrap_or("beI,k,l,imnpst");
        let mut groups = raw.split(',').map(str::to_owned);
        std::array::from_fn(|_| groups.next().unwrap_or_default())
    }

    /// Whether the server supports WHOX (`WHO <mask> %fields`).
    pub fn whox(&self) -> bool {
        self.get("WHOX").is_some()
    }

    /// `(modes, prefixes)` from `PREFIX=(ov)@+`. Defaults to op and voice.
    pub fn prefix(&self) -> (String, String) {
        self.get("PREFIX")
            .and_then(|p| p.strip_prefix('('))
            .and_then(|p| p.split_once(')'))
            .map(|(m, p)| (m.to_owned(), p.to_owned()))
            .unwrap_or_else(|| ("ov".into(), "@+".into()))
    }
}

/// ISUPPORT values escape bytes as `\xHH`.
fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut rest = v;
    while let Some(i) = rest.find("\\x") {
        out.push_str(&rest[..i]);
        let hex = rest.get(i + 2..i + 4);
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(b) => {
                out.push(b as char);
                rest = &rest[i + 4..];
            }
            None => {
                out.push_str("\\x");
                rest = &rest[i + 2..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applies_and_removes() {
        let mut is = ISupport::default();
        is.apply(
            &Message::parse(":s 005 me NETWORK=My\\x20Net PREFIX=(qov)~@+ EXCEPTS :are supported")
                .unwrap(),
        );
        assert_eq!(is.network(), Some("My Net"));
        assert_eq!(is.prefix(), ("qov".into(), "~@+".into()));
        assert_eq!(is.get("EXCEPTS"), Some(""));
        assert!(is.is_channel("#rust"));
        assert!(!is.is_channel("nick"));

        is.apply(&Message::parse(":s 005 me -EXCEPTS CHANTYPES=# :are supported").unwrap());
        assert_eq!(is.get("EXCEPTS"), None);
        assert!(!is.is_channel("&local"));
    }
}
