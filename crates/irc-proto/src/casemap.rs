//! Case-insensitive comparison of nicks and channel names (`CASEMAPPING`).

/// How the server folds case. Servers that don't say use `rfc1459`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CaseMapping {
    /// Only `A-Z` fold to `a-z`.
    Ascii,
    /// ASCII plus `[]\~` fold to `{}|^`.
    #[default]
    Rfc1459,
    /// ASCII plus `[]\` fold to `{}|` (no `~`).
    Rfc1459Strict,
}

impl CaseMapping {
    /// Parses the `CASEMAPPING` token. Unknown values (e.g. `rfc7613`) fall
    /// back to ASCII, which is correct for the ASCII range they all share.
    pub fn from_token(token: Option<&str>) -> Self {
        match token {
            Some("ascii") => Self::Ascii,
            Some("rfc1459") | None => Self::Rfc1459,
            Some("rfc1459-strict") => Self::Rfc1459Strict,
            Some(_) => Self::Ascii,
        }
    }

    pub fn fold_char(self, c: char) -> char {
        match (self, c) {
            (_, 'A'..='Z') => c.to_ascii_lowercase(),
            (Self::Rfc1459 | Self::Rfc1459Strict, '[') => '{',
            (Self::Rfc1459 | Self::Rfc1459Strict, ']') => '}',
            (Self::Rfc1459 | Self::Rfc1459Strict, '\\') => '|',
            (Self::Rfc1459, '~') => '^',
            _ => c,
        }
    }

    /// The folded form, for use as a map key.
    pub fn fold(self, s: &str) -> String {
        s.chars().map(|c| self.fold_char(c)).collect()
    }

    pub fn eq(self, a: &str, b: &str) -> bool {
        a.len() == b.len()
            && a.chars()
                .zip(b.chars())
                .all(|(x, y)| self.fold_char(x) == self.fold_char(y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folding() {
        let m = CaseMapping::Rfc1459;
        assert_eq!(m.fold("Nick[A]\\~"), "nick{a}|^");
        assert!(m.eq("FOO[1]", "foo{1}"));
        assert!(!CaseMapping::Ascii.eq("a[", "a{"));
        assert_eq!(CaseMapping::Rfc1459Strict.fold("~["), "~{");
        assert_eq!(CaseMapping::from_token(Some("rfc7613")), CaseMapping::Ascii);
    }
}
