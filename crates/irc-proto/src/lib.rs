//! IRC and IRCv3 wire format: parsing and serializing lines.
//!
//! This crate does no I/O. It turns a single line (without the trailing
//! `\r\n`) into a [`Message`] and back again.

pub mod caps;
pub mod casemap;
pub mod format;
pub mod isupport;
mod message;
pub mod modes;
mod source;
pub mod split;
mod tags;

pub use message::{Message, ParseError};
pub use source::Source;
pub use tags::Tags;

/// Maximum bytes of the non-tag part of a line, including `\r\n` (RFC 1459).
pub const MAX_LINE_BODY: usize = 512;
/// Maximum bytes of the tag section, including the leading `@` and trailing space.
pub const MAX_TAG_SECTION: usize = 8191;
