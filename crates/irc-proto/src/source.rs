use std::fmt;

/// The prefix of a message: a server name or `nick!user@host`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// Nickname, or the server name when there is no user/host.
    pub name: String,
    pub user: Option<String>,
    pub host: Option<String>,
}

impl Source {
    pub fn parse(raw: &str) -> Self {
        let (rest, host) = match raw.split_once('@') {
            Some((r, h)) => (r, Some(h.to_owned())),
            None => (raw, None),
        };
        let (name, user) = match rest.split_once('!') {
            Some((n, u)) => (n.to_owned(), Some(u.to_owned())),
            None => (rest.to_owned(), None),
        };
        Self { name, user, host }
    }

    /// The nickname, if this source looks like a user rather than a server.
    pub fn nick(&self) -> &str {
        &self.name
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)?;
        if let Some(u) = &self.user {
            write!(f, "!{u}")?;
        }
        if let Some(h) = &self.host {
            write!(f, "@{h}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_and_partial() {
        let s = Source::parse("nick!user@host.example");
        assert_eq!(s.name, "nick");
        assert_eq!(s.user.as_deref(), Some("user"));
        assert_eq!(s.host.as_deref(), Some("host.example"));
        assert_eq!(s.to_string(), "nick!user@host.example");

        let s = Source::parse("irc.example.net");
        assert_eq!(s.name, "irc.example.net");
        assert!(s.user.is_none() && s.host.is_none());

        let s = Source::parse("nick@host");
        assert_eq!((s.name.as_str(), s.host.as_deref()), ("nick", Some("host")));
    }
}
