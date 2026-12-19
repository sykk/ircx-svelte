//! mIRC-style formatting codes (bold, colors, ...).
//!
//! Phase 0 only strips them. Rendering them as styled spans comes later.

const BOLD: char = '\x02';
const COLOR: char = '\x03';
const HEX_COLOR: char = '\x04';
const RESET: char = '\x0f';
const MONOSPACE: char = '\x11';
const REVERSE: char = '\x16';
const ITALIC: char = '\x1d';
const STRIKE: char = '\x1e';
const UNDERLINE: char = '\x1f';

/// Removes all formatting codes, leaving plain text.
pub fn strip(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            BOLD | RESET | MONOSPACE | REVERSE | ITALIC | STRIKE | UNDERLINE => {}
            COLOR => skip_color(&mut chars, 2, |c| c.is_ascii_digit()),
            HEX_COLOR => skip_color(&mut chars, 6, |c| c.is_ascii_hexdigit()),
            c => out.push(c),
        }
    }
    out
}

/// Skips `FG[,BG]` after a color code, where each part has up to `max` chars.
fn skip_color(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    max: usize,
    valid: impl Fn(char) -> bool,
) {
    let take = |chars: &mut std::iter::Peekable<std::str::Chars<'_>>| {
        let mut n = 0;
        while n < max && chars.peek().is_some_and(|&c| valid(c)) {
            chars.next();
            n += 1;
        }
        n
    };
    if take(chars) == 0 {
        return;
    }
    // Only consume the comma if a background color follows it.
    let mut look = chars.clone();
    if look.next() == Some(',') && look.peek().is_some_and(|&c| valid(c)) {
        chars.next();
        take(chars);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_codes() {
        assert_eq!(strip("\x02bold\x02 \x1ditalic\x0f"), "bold italic");
        assert_eq!(strip("\x0304,12red on blue\x03 plain"), "red on blue plain");
        assert_eq!(strip("\x034,text"), ",text");
        assert_eq!(strip("\x03123"), "3");
        assert_eq!(strip("\x04FF0000hex"), "hex");
    }
}
