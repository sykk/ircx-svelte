use std::fmt;

use crate::{Source, Tags};

/// One IRC message (a single line, without `\r\n`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub tags: Tags,
    pub source: Option<Source>,
    /// Command or three-digit numeric, uppercased for commands.
    pub command: String,
    pub params: Vec<String>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ParseError {
    #[error("empty line")]
    Empty,
    #[error("line has no command")]
    MissingCommand,
    #[error("line contains NUL, CR or LF")]
    IllegalCharacter,
}

impl Message {
    /// Builds a message with no tags or source.
    pub fn new<I, S>(command: impl Into<String>, params: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            tags: Tags::new(),
            source: None,
            command: command.into(),
            params: params.into_iter().map(Into::into).collect(),
        }
    }

    pub fn with_tag(mut self, key: impl Into<String>, value: Option<String>) -> Self {
        self.tags.insert(key, value);
        self
    }

    /// Parses a line. A trailing `\r\n` or `\n` is tolerated and removed.
    pub fn parse(line: &str) -> Result<Self, ParseError> {
        let line = line.trim_end_matches(['\r', '\n']);
        if line.contains(['\0', '\r', '\n']) {
            return Err(ParseError::IllegalCharacter);
        }
        let mut rest = line.trim_start_matches(' ');
        if rest.is_empty() {
            return Err(ParseError::Empty);
        }

        let mut tags = Tags::new();
        if let Some(r) = rest.strip_prefix('@') {
            let (raw, r) = r.split_once(' ').ok_or(ParseError::MissingCommand)?;
            tags = Tags::parse(raw);
            rest = r.trim_start_matches(' ');
        }

        let mut source = None;
        if let Some(r) = rest.strip_prefix(':') {
            let (raw, r) = r.split_once(' ').ok_or(ParseError::MissingCommand)?;
            source = Some(Source::parse(raw));
            rest = r.trim_start_matches(' ');
        }

        let (command, mut rest) = match rest.split_once(' ') {
            Some((c, r)) => (c, r),
            None => (rest, ""),
        };
        if command.is_empty() {
            return Err(ParseError::MissingCommand);
        }

        let mut params = Vec::new();
        loop {
            rest = rest.trim_start_matches(' ');
            if rest.is_empty() {
                break;
            }
            if let Some(trailing) = rest.strip_prefix(':') {
                params.push(trailing.to_owned());
                break;
            }
            match rest.split_once(' ') {
                Some((p, r)) => {
                    params.push(p.to_owned());
                    rest = r;
                }
                None => {
                    params.push(rest.to_owned());
                    break;
                }
            }
        }

        Ok(Self {
            tags,
            source,
            command: command.to_ascii_uppercase(),
            params,
        })
    }

    pub fn param(&self, i: usize) -> Option<&str> {
        self.params.get(i).map(String::as_str)
    }

    /// The last parameter, which is usually the human-readable text.
    pub fn trailing(&self) -> Option<&str> {
        self.params.last().map(String::as_str)
    }

    /// The nickname from the source, if any.
    pub fn nick(&self) -> Option<&str> {
        self.source.as_ref().map(Source::nick)
    }

    /// Whether the command is a numeric reply such as `001`.
    pub fn is_numeric(&self) -> bool {
        self.command.len() == 3 && self.command.bytes().all(|b| b.is_ascii_digit())
    }
}

impl fmt::Display for Message {
    /// Serializes without the trailing `\r\n`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.tags.is_empty() {
            write!(f, "@{} ", self.tags)?;
        }
        if let Some(s) = &self.source {
            write!(f, ":{s} ")?;
        }
        f.write_str(&self.command)?;
        let n = self.params.len();
        for (i, p) in self.params.iter().enumerate() {
            let last = i + 1 == n;
            // The last param needs a ':' if it is empty, has spaces or starts with ':'.
            if last && (p.is_empty() || p.contains(' ') || p.starts_with(':')) {
                write!(f, " :{p}")?;
            } else {
                write!(f, " {p}")?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_command() {
        let m = Message::parse("PING :irc.example.net\r\n").unwrap();
        assert_eq!(m.command, "PING");
        assert_eq!(m.params, ["irc.example.net"]);
        assert!(m.source.is_none() && m.tags.is_empty());
    }

    #[test]
    fn full_line_with_tags_and_source() {
        let line =
            "@time=2026-12-18T12:00:00.000Z;+draft/reply=abc :nick!u@h PRIVMSG #chan :hello there";
        let m = Message::parse(line).unwrap();
        assert_eq!(m.tags.get("time"), Some("2026-12-18T12:00:00.000Z"));
        assert_eq!(m.tags.get("+draft/reply"), Some("abc"));
        assert_eq!(m.nick(), Some("nick"));
        assert_eq!(m.command, "PRIVMSG");
        assert_eq!(m.params, ["#chan", "hello there"]);
        assert_eq!(m.to_string(), line);
    }

    #[test]
    fn numeric_with_many_params() {
        let m = Message::parse(":srv 005 me CHANTYPES=# NETWORK=Test :are supported").unwrap();
        assert!(m.is_numeric());
        assert_eq!(
            m.params,
            ["me", "CHANTYPES=#", "NETWORK=Test", "are supported"]
        );
    }

    #[test]
    fn extra_spaces_are_tolerated() {
        let m = Message::parse(":srv   NOTICE   *   :hi").unwrap();
        assert_eq!(m.params, ["*", "hi"]);
    }

    #[test]
    fn empty_and_colon_trailing() {
        let m = Message::parse("TOPIC #c :").unwrap();
        assert_eq!(m.params, ["#c", ""]);
        assert_eq!(m.to_string(), "TOPIC #c :");

        let m = Message::new("PRIVMSG", ["#c", ":)"]);
        assert_eq!(m.to_string(), "PRIVMSG #c ::)");
        assert_eq!(Message::parse(&m.to_string()).unwrap(), m);
    }

    #[test]
    fn lowercase_command_is_uppercased() {
        assert_eq!(Message::parse("privmsg a b").unwrap().command, "PRIVMSG");
    }

    #[test]
    fn errors() {
        assert_eq!(Message::parse(""), Err(ParseError::Empty));
        assert_eq!(Message::parse("@a=b"), Err(ParseError::MissingCommand));
        assert_eq!(Message::parse(":src"), Err(ParseError::MissingCommand));
        assert_eq!(Message::parse("A\0B"), Err(ParseError::IllegalCharacter));
    }
}
