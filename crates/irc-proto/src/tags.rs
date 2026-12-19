use std::fmt;

/// IRCv3 message tags, kept in wire order.
///
/// A tag can have no value (`@draft/bot`) or a value (`@time=...`).
/// Values are stored unescaped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tags(Vec<(String, Option<String>)>);

impl Tags {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `Some(value)` if the tag is present. A present tag with no
    /// value returns `Some("")`, as the spec treats them the same.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .rev() // the spec says the last duplicate wins
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_deref().unwrap_or(""))
    }

    pub fn contains(&self, key: &str) -> bool {
        self.0.iter().any(|(k, _)| k == key)
    }

    /// Sets a tag, replacing any existing value.
    pub fn insert(&mut self, key: impl Into<String>, value: Option<String>) {
        let key = key.into();
        self.0.retain(|(k, _)| *k != key);
        self.0.push((key, value));
    }

    pub fn remove(&mut self, key: &str) {
        self.0.retain(|(k, _)| k != key);
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v.as_deref()))
    }

    /// Parses the tag section, without the leading `@`. The same format
    /// carries soju's network attributes.
    pub fn parse(raw: &str) -> Self {
        let tags = raw
            .split(';')
            .filter(|t| !t.is_empty())
            .map(|tag| match tag.split_once('=') {
                Some((k, "")) => (k.to_owned(), None),
                Some((k, v)) => (k.to_owned(), Some(unescape(v))),
                None => (tag.to_owned(), None),
            })
            .collect();
        Self(tags)
    }
}

impl fmt::Display for Tags {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, (k, v)) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(";")?;
            }
            f.write_str(k)?;
            if let Some(v) = v.as_deref().filter(|v| !v.is_empty()) {
                f.write_str("=")?;
                escape_into(v, f)?;
            }
        }
        Ok(())
    }
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(':') => out.push(';'),
            Some('s') => out.push(' '),
            Some('\\') => out.push('\\'),
            Some('r') => out.push('\r'),
            Some('n') => out.push('\n'),
            Some(other) => out.push(other), // unknown escape: drop the backslash
            None => {}                      // trailing backslash: drop it
        }
    }
    out
}

fn escape_into(value: &str, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    for c in value.chars() {
        match c {
            ';' => f.write_str("\\:")?,
            ' ' => f.write_str("\\s")?,
            '\\' => f.write_str("\\\\")?,
            '\r' => f.write_str("\\r")?,
            '\n' => f.write_str("\\n")?,
            c => fmt::Write::write_char(f, c)?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_round_trip() {
        let mut tags = Tags::new();
        tags.insert("+example", Some("a; b\\c\r\n".into()));
        let wire = tags.to_string();
        assert_eq!(wire, "+example=a\\:\\sb\\\\c\\r\\n");
        assert_eq!(Tags::parse(&wire), tags);
    }

    #[test]
    fn unknown_and_trailing_escapes() {
        assert_eq!(unescape("a\\bc\\"), "abc");
    }

    #[test]
    fn empty_value_equals_missing_value() {
        let tags = Tags::parse("a=;b");
        assert_eq!(tags.get("a"), Some(""));
        assert_eq!(tags.get("b"), Some(""));
        assert_eq!(tags.get("c"), None);
    }

    #[test]
    fn last_duplicate_wins() {
        let tags = Tags::parse("k=1;k=2");
        assert_eq!(tags.get("k"), Some("2"));
    }
}
