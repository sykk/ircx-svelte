//! Splitting long text so each piece fits in one IRC line.

use crate::MAX_LINE_BODY;

/// Worst-case lengths of the `user` and `host` parts of our own prefix,
/// which the server adds when relaying our message to others.
const MAX_USER: usize = 10;
const MAX_HOST: usize = 63;

/// How many bytes of text fit in one `PRIVMSG`/`NOTICE` from `nick` to `target`,
/// leaving room for the `:nick!user@host` prefix the server prepends.
pub fn text_budget(command: &str, nick: &str, target: &str) -> usize {
    // ":nick!user@host CMD target :text\r\n"
    let overhead =
        1 + nick.len() + 1 + MAX_USER + 1 + MAX_HOST + 1 + command.len() + 1 + target.len() + 2 + 2;
    MAX_LINE_BODY.saturating_sub(overhead).max(32)
}

/// Splits `text` into pieces of at most `max_bytes`, breaking at spaces when
/// possible and never inside a UTF-8 character. The space at a break is
/// dropped: each piece is sent as its own message.
pub fn split_text(text: &str, max_bytes: usize) -> Vec<String> {
    split(text, max_bytes, false)
}

/// Like [`split_text`], but losing nothing: the space at a break stays at
/// the end of its piece, so the pieces joined give back `text` exactly
/// (for multiline continuations, which the receiver joins as-is).
pub fn split_text_exact(text: &str, max_bytes: usize) -> Vec<String> {
    split(text, max_bytes, true)
}

fn split(text: &str, max_bytes: usize, keep_spaces: bool) -> Vec<String> {
    let max_bytes = max_bytes.max(4); // room for any single char
    let mut pieces = Vec::new();
    let mut rest = text;
    while rest.len() > max_bytes {
        let mut cut = max_bytes;
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        // Prefer the last space in the window, if it isn't too early.
        let (piece, next) = match rest[..cut].rfind(' ') {
            Some(space) if space >= cut / 2 && keep_spaces => {
                (&rest[..space + 1], &rest[space + 1..])
            }
            Some(space) if space >= cut / 2 => (&rest[..space], &rest[space + 1..]),
            _ => (&rest[..cut], &rest[cut..]),
        };
        pieces.push(piece.to_owned());
        rest = next;
    }
    if !rest.is_empty() || pieces.is_empty() {
        pieces.push(rest.to_owned());
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_is_one_piece() {
        assert_eq!(split_text("hello", 10), ["hello"]);
    }

    #[test]
    fn breaks_at_spaces() {
        assert_eq!(split_text("aaa bbb ccc ddd", 8), ["aaa bbb", "ccc ddd"]);
    }

    #[test]
    fn exact_split_keeps_every_byte() {
        let text = "aaa bbb ccc ddd éé  x";
        for max in 4..text.len() {
            let pieces = split_text_exact(text, max);
            assert_eq!(pieces.concat(), text, "max {max}");
            assert!(
                pieces.iter().all(|p| p.len() <= max.max(4)),
                "max {max}: {pieces:?}"
            );
        }
        assert_eq!(
            split_text_exact("aaa bbb ccc ddd", 8),
            ["aaa bbb ", "ccc ddd"]
        );
    }

    #[test]
    fn hard_splits_long_words_on_char_boundaries() {
        let pieces = split_text("ééééé", 5); // each é is 2 bytes
        assert_eq!(pieces, ["éé", "éé", "é"]);
        assert!(pieces.iter().all(|p| p.len() <= 5));
    }

    #[test]
    fn budget_leaves_room_for_prefix() {
        let budget = text_budget("PRIVMSG", "alice", "#rust");
        let line = format!(
            ":alice!{}@{} PRIVMSG #rust :{}\r\n",
            "u".repeat(10),
            "h".repeat(63),
            "x".repeat(budget)
        );
        assert!(line.len() <= MAX_LINE_BODY);
    }
}
