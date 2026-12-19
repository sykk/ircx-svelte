//! Frames a byte stream into IRC [`Message`]s.

use bytes::{BufMut, BytesMut};
use irc_proto::{MAX_LINE_BODY, MAX_TAG_SECTION, Message};
use tokio_util::codec::{Decoder, Encoder};

/// Longest line we accept before discarding it.
const MAX_LINE: usize = MAX_TAG_SECTION + MAX_LINE_BODY;

#[derive(Debug, Default)]
pub struct IrcCodec {
    /// True while skipping the rest of an over-long line.
    discarding: bool,
}

impl Decoder for IrcCodec {
    type Item = Message;
    type Error = std::io::Error;

    fn decode(&mut self, buf: &mut BytesMut) -> Result<Option<Message>, Self::Error> {
        loop {
            let Some(pos) = buf.iter().position(|&b| b == b'\n') else {
                if buf.len() > MAX_LINE {
                    tracing::warn!("discarding over-long line");
                    buf.clear();
                    self.discarding = true;
                }
                return Ok(None);
            };
            let line = buf.split_to(pos + 1);
            if std::mem::take(&mut self.discarding) {
                continue;
            }
            // IRC has no fixed encoding. Most servers send UTF-8; replace
            // invalid bytes for now (a latin-1 fallback can come later).
            let text = String::from_utf8_lossy(&line);
            match Message::parse(&text) {
                Ok(msg) => return Ok(Some(msg)),
                Err(irc_proto::ParseError::Empty) => continue,
                Err(e) => {
                    tracing::warn!(error = %e, line = %text.trim_end(), "skipping bad line");
                    continue;
                }
            }
        }
    }
}

impl Encoder<Message> for IrcCodec {
    type Error = std::io::Error;

    fn encode(&mut self, msg: Message, buf: &mut BytesMut) -> Result<(), Self::Error> {
        let line = msg.to_string();
        if line.contains(['\r', '\n', '\0']) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "message contains CR, LF or NUL",
            ));
        }
        buf.reserve(line.len() + 2);
        buf.put_slice(line.as_bytes());
        buf.put_slice(b"\r\n");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_lines_and_handles_partial_input() {
        let mut codec = IrcCodec::default();
        let mut buf = BytesMut::from(&b"PING :a\r\n\r\nPRIVMSG #c :hi\nNOTI"[..]);
        assert_eq!(codec.decode(&mut buf).unwrap().unwrap().command, "PING");
        assert_eq!(codec.decode(&mut buf).unwrap().unwrap().command, "PRIVMSG");
        assert!(codec.decode(&mut buf).unwrap().is_none());
        buf.extend_from_slice(b"CE * :x\r\n");
        assert_eq!(codec.decode(&mut buf).unwrap().unwrap().command, "NOTICE");
    }

    #[test]
    fn invalid_utf8_is_replaced() {
        let mut codec = IrcCodec::default();
        let mut buf = BytesMut::from(&b"PRIVMSG #c :caf\xe9\r\n"[..]);
        let msg = codec.decode(&mut buf).unwrap().unwrap();
        assert_eq!(msg.trailing(), Some("caf\u{fffd}"));
    }

    #[test]
    fn over_long_line_is_discarded() {
        let mut codec = IrcCodec::default();
        let mut buf = BytesMut::from(vec![b'A'; MAX_LINE + 1].as_slice());
        assert!(codec.decode(&mut buf).unwrap().is_none());
        buf.extend_from_slice(b"AAAA\r\nPING x\r\n");
        assert_eq!(codec.decode(&mut buf).unwrap().unwrap().command, "PING");
    }

    #[test]
    fn rejects_injected_newlines() {
        let mut codec = IrcCodec::default();
        let mut buf = BytesMut::new();
        let msg = Message::new("PRIVMSG", ["#c", "hi\r\nQUIT"]);
        assert!(codec.encode(msg, &mut buf).is_err());
    }
}
