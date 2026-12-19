//! SQLite storage for saved networks, buffers and message history, with
//! full-text search (FTS5).
//!
//! Message writes go to a dedicated thread that batches them into
//! transactions, so a busy channel never blocks the network code. Reads use a
//! separate connection (WAL mode lets both run at once).

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("the storage writer thread has stopped")]
    WriterGone,
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// A message to store. `buffer_key` is the case-folded buffer name.
#[derive(Debug, Clone)]
pub struct NewMessage {
    pub network: i64,
    pub buffer_key: String,
    pub buffer_name: String,
    /// Milliseconds since the Unix epoch.
    pub time: i64,
    pub kind: String,
    pub nick: Option<String>,
    /// Raw text, with IRC formatting codes.
    pub text: String,
    /// Text without formatting codes; this is what search indexes.
    pub plain: String,
    pub own: bool,
    pub highlight: bool,
    pub msgid: Option<String>,
    /// The msgid this message replies to (IRCv3 `+draft/reply`).
    pub reply_to: Option<String>,
}

/// Someone adding (or taking back) an emoji reaction to a message.
#[derive(Debug, Clone)]
pub struct NewReaction {
    pub network: i64,
    /// The message reacted to.
    pub msgid: String,
    pub nick: String,
    pub emoji: String,
    pub time: i64,
    pub remove: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reaction {
    pub nick: String,
    pub emoji: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredMessage {
    pub id: i64,
    pub network: i64,
    pub buffer: String,
    pub time: i64,
    pub kind: String,
    pub nick: Option<String>,
    pub text: String,
    pub own: bool,
    pub highlight: bool,
    pub msgid: Option<String>,
    pub reply_to: Option<String>,
    /// Deleted: the text is gone.
    pub redacted: bool,
    /// Reactions to this message, oldest first.
    pub reactions: Vec<Reaction>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BufferInfo {
    pub network: i64,
    pub key: String,
    pub name: String,
    /// Everything up to this time (ms) has been read.
    pub read_time: Option<i64>,
    /// Chat messages from others after `read_time`.
    pub unread: u32,
    /// How many of those mention you.
    pub highlights: u32,
}

enum Write {
    Message(NewMessage),
    Reaction(NewReaction),
    /// A message was deleted: (network, msgid).
    Redact(i64, String),
    Flush(mpsc::Sender<()>),
}

#[derive(Clone)]
pub struct Store {
    reader: Arc<Mutex<Connection>>,
    writer: mpsc::Sender<Write>,
}

const SCHEMA_VERSION: i32 = 6;
/// How long the writer waits to gather more messages into one transaction.
const BATCH_WINDOW: Duration = Duration::from_millis(200);
const BATCH_MAX: usize = 500;

impl Store {
    /// Opens (creating if needed) the database at `path`.
    pub fn open(path: &Path) -> Result<Self> {
        let reader = open_connection(path)?;
        migrate(&reader)?;
        let writer_conn = open_connection(path)?;
        Ok(Self::start(reader, writer_conn))
    }

    /// A throwaway database, for tests.
    pub fn in_memory() -> Result<Self> {
        // A shared in-memory database so the reader and writer see the same
        // data, named uniquely so stores opened at once (tests) stay apart.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let name = format!(
            "file:chatstore-{}-{}?mode=memory&cache=shared",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let flags = rusqlite::OpenFlags::default() | rusqlite::OpenFlags::SQLITE_OPEN_URI;
        let reader = Connection::open_with_flags(&name, flags)?;
        configure(&reader)?;
        migrate(&reader)?;
        let writer = Connection::open_with_flags(&name, flags)?;
        configure(&writer)?;
        Ok(Self::start(reader, writer))
    }

    fn start(reader: Connection, mut writer_conn: Connection) -> Self {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("chat-store-writer".into())
            .spawn(move || writer_loop(&mut writer_conn, rx))
            .expect("failed to start storage writer thread");
        Self {
            reader: Arc::new(Mutex::new(reader)),
            writer: tx,
        }
    }

    fn read<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T> {
        let conn = self.reader.lock().unwrap_or_else(|e| e.into_inner());
        Ok(f(&conn)?)
    }

    // ---- app settings ----

    /// An app-wide setting (opaque text, usually JSON).
    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        self.read(|c| {
            c.query_row(
                "SELECT value FROM app_settings WHERE key = ?1",
                [key],
                |r| r.get(0),
            )
            .optional()
        })
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.read(|c| {
            c.execute(
                "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [key, value],
            )
        })?;
        Ok(())
    }

    /// Removes every setting whose key starts with `prefix`.
    pub fn remove_settings_with_prefix(&self, prefix: &str) -> Result<()> {
        self.read(|c| {
            c.execute(
                "DELETE FROM app_settings WHERE substr(key, 1, length(?1)) = ?1",
                [prefix],
            )
        })?;
        Ok(())
    }

    pub fn remove_setting(&self, key: &str) -> Result<()> {
        self.read(|c| c.execute("DELETE FROM app_settings WHERE key = ?1", [key]))?;
        Ok(())
    }

    // ---- networks ----

    /// Saves a new network's settings (opaque JSON) and returns its id.
    pub fn add_network(&self, settings_json: &str) -> Result<i64> {
        self.read(|c| {
            c.execute(
                "INSERT INTO networks (settings, position) VALUES (?1, (SELECT COALESCE(MAX(position), 0) + 1 FROM networks))",
                [settings_json],
            )?;
            Ok(c.last_insert_rowid())
        })
    }

    pub fn update_network(&self, id: i64, settings_json: &str) -> Result<()> {
        self.read(|c| {
            c.execute(
                "UPDATE networks SET settings = ?2 WHERE id = ?1",
                params![id, settings_json],
            )
        })?;
        Ok(())
    }

    /// Deletes a network and all its history.
    pub fn remove_network(&self, id: i64) -> Result<()> {
        self.flush()?;
        self.read(|c| c.execute("DELETE FROM networks WHERE id = ?1", [id]))?;
        Ok(())
    }

    /// `(id, settings_json)` in sidebar order.
    pub fn networks(&self) -> Result<Vec<(i64, String)>> {
        self.read(|c| {
            let mut stmt = c.prepare("SELECT id, settings FROM networks ORDER BY position, id")?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })
    }

    // ---- buffers ----

    /// Buffers that have history and weren't closed, per network.
    pub fn open_buffers(&self) -> Result<Vec<BufferInfo>> {
        self.flush()?;
        self.read(|c| {
            let mut stmt = c.prepare(
                "SELECT b.network, b.key, b.name, b.read_time,
                    COUNT(m.id), COALESCE(SUM(m.highlight), 0)
                 FROM buffers b
                 LEFT JOIN messages m ON m.network = b.network AND m.buffer = b.key
                    AND m.time > COALESCE(b.read_time, 0)
                    AND m.own = 0 AND m.kind IN ('message', 'action', 'notice')
                 WHERE b.closed = 0
                 GROUP BY b.network, b.key
                 ORDER BY b.network, b.key",
            )?;
            stmt.query_map([], |r| {
                Ok(BufferInfo {
                    network: r.get(0)?,
                    key: r.get(1)?,
                    name: r.get(2)?,
                    read_time: r.get(3)?,
                    unread: r.get(4)?,
                    highlights: r.get(5)?,
                })
            })?
            .collect()
        })
    }

    /// Hides a buffer from [`Store::open_buffers`] until it gets a new message.
    pub fn close_buffer(&self, network: i64, key: &str) -> Result<()> {
        self.flush()?;
        self.read(|c| {
            c.execute(
                "UPDATE buffers SET closed = 1 WHERE network = ?1 AND key = ?2",
                params![network, key],
            )
        })?;
        Ok(())
    }

    pub fn read_time(&self, network: i64, key: &str) -> Result<Option<i64>> {
        self.read(|c| {
            c.query_row(
                "SELECT read_time FROM buffers WHERE network = ?1 AND key = ?2",
                params![network, key],
                |r| r.get(0),
            )
            .optional()
            .map(Option::flatten)
        })
    }

    /// Moves a buffer's read marker forward to `time` (never back).
    /// Returns whether it moved.
    pub fn set_read_time(&self, network: i64, key: &str, name: &str, time: i64) -> Result<bool> {
        let changed = self.read(|c| {
            c.execute(
                "INSERT INTO buffers (network, key, name, closed, read_time) VALUES (?1, ?2, ?3, 0, ?4)
                 ON CONFLICT (network, key) DO UPDATE SET read_time = excluded.read_time
                 WHERE buffers.read_time IS NULL OR buffers.read_time < excluded.read_time",
                params![network, key, name, time],
            )
        })?;
        Ok(changed > 0)
    }

    // ---- messages ----

    /// Queues a message to be written. Returns immediately.
    pub fn insert(&self, message: NewMessage) -> Result<()> {
        self.writer
            .send(Write::Message(message))
            .map_err(|_| StoreError::WriterGone)
    }

    /// Queues a reaction (or its removal), written in order with messages.
    pub fn react(&self, reaction: NewReaction) -> Result<()> {
        self.writer
            .send(Write::Reaction(reaction))
            .map_err(|_| StoreError::WriterGone)
    }

    /// Forgets a deleted message's text (it leaves search too) and its
    /// reactions. The row stays, marked redacted, so the conversation
    /// still shows where it was. Written in order with messages.
    pub fn redact(&self, network: i64, msgid: &str) -> Result<()> {
        self.writer
            .send(Write::Redact(network, msgid.to_owned()))
            .map_err(|_| StoreError::WriterGone)
    }

    /// Waits until every queued message is written.
    pub fn flush(&self) -> Result<()> {
        let (tx, rx) = mpsc::channel();
        self.writer
            .send(Write::Flush(tx))
            .map_err(|_| StoreError::WriterGone)?;
        rx.recv().map_err(|_| StoreError::WriterGone)
    }

    /// The `limit` most recent messages in a buffer older than `before` (ms),
    /// returned oldest first.
    pub fn backlog(
        &self,
        network: i64,
        key: &str,
        before: Option<i64>,
        limit: u32,
    ) -> Result<Vec<StoredMessage>> {
        self.flush()?;
        let mut rows = self.read(|c| {
            let mut stmt = c.prepare(
                "SELECT m.id, m.network, b.name, m.time, m.kind, m.nick, m.text, m.own, m.highlight, m.msgid, m.reply_to, m.redacted
                 FROM messages m JOIN buffers b ON b.network = m.network AND b.key = m.buffer
                 WHERE m.network = ?1 AND m.buffer = ?2 AND m.time < ?3
                 ORDER BY m.time DESC, m.id DESC LIMIT ?4",
            )?;
            stmt.query_map(params![network, key, before.unwrap_or(i64::MAX), limit], row_to_message)?
                .collect::<rusqlite::Result<Vec<_>>>()
        })?;
        rows.reverse();
        self.attach_reactions(network, &mut rows)?;
        Ok(rows)
    }

    fn attach_reactions(&self, network: i64, rows: &mut [StoredMessage]) -> Result<()> {
        self.read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT nick, emoji FROM reactions WHERE network = ?1 AND msgid = ?2 ORDER BY time, rowid",
            )?;
            for m in rows.iter_mut() {
                let Some(msgid) = &m.msgid else { continue };
                m.reactions = stmt
                    .query_map(params![network, msgid], |r| {
                        Ok(Reaction { nick: r.get(0)?, emoji: r.get(1)? })
                    })?
                    .collect::<rusqlite::Result<_>>()?;
            }
            Ok(())
        })
    }

    /// Full-text search over message text and nicks, newest first.
    /// Every word in `query` must match (prefix match on the last word).
    pub fn search(
        &self,
        query: &str,
        network: Option<i64>,
        key: Option<&str>,
        limit: u32,
    ) -> Result<Vec<StoredMessage>> {
        let Some(fts) = fts_query(query) else {
            return Ok(Vec::new());
        };
        self.flush()?;
        self.read(|c| {
            let mut stmt = c.prepare(
                "SELECT m.id, m.network, b.name, m.time, m.kind, m.nick, m.text, m.own, m.highlight, m.msgid, m.reply_to, m.redacted
                 FROM messages_fts f
                 JOIN messages m ON m.id = f.rowid
                 JOIN buffers b ON b.network = m.network AND b.key = m.buffer
                 WHERE messages_fts MATCH ?1
                   AND (?2 IS NULL OR m.network = ?2)
                   AND (?3 IS NULL OR m.buffer = ?3)
                 ORDER BY m.time DESC LIMIT ?4",
            )?;
            stmt.query_map(params![fts, network, key, limit], row_to_message)?.collect()
        })
    }

    /// The newest message time in a buffer, if any.
    /// The newest stored message of every buffer on a network, as
    /// `buffer key -> (time, msgid)`: where to resume chat history from.
    /// Messages with a server msgid win over newer ones without (those carry
    /// our clock, not the server's).
    pub fn latest_per_buffer(
        &self,
        network: i64,
    ) -> Result<HashMap<String, (i64, Option<String>)>> {
        self.flush()?;
        self.read(|c| {
            let mut stmt = c.prepare(
                "SELECT buffer, time, msgid FROM (
                    SELECT buffer, time, msgid,
                        ROW_NUMBER() OVER (PARTITION BY buffer ORDER BY msgid IS NULL, time DESC, id DESC) AS n
                    FROM messages WHERE network = ?1
                ) WHERE n = 1",
            )?;
            stmt.query_map([network], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
                .collect()
        })
    }

    pub fn last_time(&self, network: i64, key: &str) -> Result<Option<i64>> {
        self.flush()?;
        self.read(|c| {
            c.query_row(
                "SELECT MAX(time) FROM messages WHERE network = ?1 AND buffer = ?2",
                params![network, key],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()
            .map(Option::flatten)
        })
    }
}

fn row_to_message(r: &rusqlite::Row<'_>) -> rusqlite::Result<StoredMessage> {
    Ok(StoredMessage {
        id: r.get(0)?,
        network: r.get(1)?,
        buffer: r.get(2)?,
        time: r.get(3)?,
        kind: r.get(4)?,
        nick: r.get(5)?,
        text: r.get(6)?,
        own: r.get(7)?,
        highlight: r.get(8)?,
        msgid: r.get(9)?,
        reply_to: r.get(10)?,
        redacted: r.get(11)?,
        reactions: Vec::new(),
    })
}

/// Turns user input into an FTS5 query: each word quoted (so punctuation is
/// literal), all required, last word as a prefix.
fn fts_query(input: &str) -> Option<String> {
    let words: Vec<String> = input
        .split_whitespace()
        .map(|w| format!("\"{}\"", w.replace('"', "\"\"")))
        .collect();
    if words.is_empty() {
        return None;
    }
    let mut q = words.join(" ");
    q.push('*');
    Some(q)
}

fn open_connection(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    configure(&conn)?;
    Ok(conn)
}

fn configure(conn: &Connection) -> Result<()> {
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.busy_timeout(Duration::from_secs(5))?;
    Ok(())
}

fn migrate(conn: &Connection) -> Result<()> {
    let version: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version < 1 {
        conn.execute_batch(
            "BEGIN;
            CREATE TABLE networks (
                id INTEGER PRIMARY KEY,
                settings TEXT NOT NULL,
                position INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE buffers (
                network INTEGER NOT NULL REFERENCES networks(id) ON DELETE CASCADE,
                key TEXT NOT NULL,
                name TEXT NOT NULL,
                closed INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (network, key)
            );
            CREATE TABLE messages (
                id INTEGER PRIMARY KEY,
                network INTEGER NOT NULL REFERENCES networks(id) ON DELETE CASCADE,
                buffer TEXT NOT NULL,
                time INTEGER NOT NULL,
                kind TEXT NOT NULL,
                nick TEXT,
                text TEXT NOT NULL,
                plain TEXT NOT NULL,
                own INTEGER NOT NULL,
                highlight INTEGER NOT NULL,
                msgid TEXT
            );
            CREATE INDEX messages_by_buffer ON messages (network, buffer, time);
            CREATE VIRTUAL TABLE messages_fts USING fts5(
                plain, nick, content = 'messages', content_rowid = 'id',
                tokenize = 'unicode61 remove_diacritics 2'
            );
            CREATE TRIGGER messages_after_insert AFTER INSERT ON messages BEGIN
                INSERT INTO messages_fts (rowid, plain, nick) VALUES (new.id, new.plain, new.nick);
            END;
            CREATE TRIGGER messages_after_delete AFTER DELETE ON messages BEGIN
                INSERT INTO messages_fts (messages_fts, rowid, plain, nick)
                VALUES ('delete', old.id, old.plain, old.nick);
            END;
            PRAGMA user_version = 1;
            COMMIT;",
        )?;
    }
    if version < 2 {
        conn.execute_batch(
            "BEGIN;
            CREATE TABLE app_settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            PRAGMA user_version = 2;
            COMMIT;",
        )?;
    }
    if version < 3 {
        // Chat history can deliver a message we already have; a msgid is
        // unique per network, so keep the first copy and ignore repeats.
        conn.execute_batch(
            "BEGIN;
            DELETE FROM messages WHERE msgid IS NOT NULL AND id NOT IN (
                SELECT MIN(id) FROM messages WHERE msgid IS NOT NULL GROUP BY network, msgid
            );
            CREATE UNIQUE INDEX messages_by_msgid ON messages (network, msgid) WHERE msgid IS NOT NULL;
            PRAGMA user_version = 3;
            COMMIT;",
        )?;
    }
    if version < 4 {
        conn.execute_batch(
            "BEGIN;
            ALTER TABLE buffers ADD COLUMN read_time INTEGER;
            PRAGMA user_version = 4;
            COMMIT;",
        )?;
    }
    if version < 5 {
        conn.execute_batch(
            "BEGIN;
            ALTER TABLE messages ADD COLUMN reply_to TEXT;
            CREATE TABLE reactions (
                network INTEGER NOT NULL REFERENCES networks(id) ON DELETE CASCADE,
                msgid TEXT NOT NULL,
                nick TEXT NOT NULL,
                emoji TEXT NOT NULL,
                time INTEGER NOT NULL,
                PRIMARY KEY (network, msgid, nick, emoji)
            );
            PRAGMA user_version = 5;
            COMMIT;",
        )?;
    }
    if version < 6 {
        conn.execute_batch(
            "BEGIN;
            ALTER TABLE messages ADD COLUMN redacted INTEGER NOT NULL DEFAULT 0;
            PRAGMA user_version = 6;
            COMMIT;",
        )?;
    }
    debug_assert_eq!(SCHEMA_VERSION, 6, "add a migration step above");
    Ok(())
}

fn writer_loop(conn: &mut Connection, rx: mpsc::Receiver<Write>) {
    let mut batch = Vec::new();
    let mut waiters = Vec::new();
    while let Ok(first) = rx.recv() {
        let mut next = Some(first);
        // Gather whatever else arrives in a short window.
        let deadline = std::time::Instant::now() + BATCH_WINDOW;
        loop {
            match next.take() {
                Some(Write::Flush(w)) => {
                    waiters.push(w);
                    break; // flush right away
                }
                Some(w) => batch.push(w),
                None => {}
            }
            if batch.len() >= BATCH_MAX {
                break;
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                break;
            }
            match rx.recv_timeout(deadline - now) {
                Ok(w) => next = Some(w),
                Err(_) => break,
            }
        }
        if !batch.is_empty()
            && let Err(e) = write_batch(conn, &batch)
        {
            tracing::error!(error = %e, count = batch.len(), "failed to store messages");
        }
        batch.clear();
        for w in waiters.drain(..) {
            let _ = w.send(());
        }
    }
}

fn write_batch(conn: &mut Connection, batch: &[Write]) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    {
        let mut upsert_buffer = tx.prepare_cached(
            "INSERT INTO buffers (network, key, name, closed) VALUES (?1, ?2, ?3, 0)
             ON CONFLICT (network, key) DO UPDATE SET name = excluded.name, closed = 0",
        )?;
        let mut insert = tx.prepare_cached(
            "INSERT OR IGNORE INTO messages (network, buffer, time, kind, nick, text, plain, own, highlight, msgid, reply_to)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        )?;
        let mut react = tx.prepare_cached(
            "INSERT OR IGNORE INTO reactions (network, msgid, nick, emoji, time) VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        // Blanking `plain` needs the old text out of the search index first
        // (an external-content FTS table): delete it there, then update.
        let mut unindex = tx.prepare_cached(
            "INSERT INTO messages_fts (messages_fts, rowid, plain, nick)
             SELECT 'delete', id, plain, nick FROM messages
             WHERE network = ?1 AND msgid = ?2 AND redacted = 0",
        )?;
        let mut blank = tx.prepare_cached(
            "UPDATE messages SET text = '', plain = '', redacted = 1
             WHERE network = ?1 AND msgid = ?2 AND redacted = 0",
        )?;
        let mut drop_reactions =
            tx.prepare_cached("DELETE FROM reactions WHERE network = ?1 AND msgid = ?2")?;
        let mut unreact = tx.prepare_cached(
            "DELETE FROM reactions WHERE network = ?1 AND msgid = ?2 AND nick = ?3 AND emoji = ?4",
        )?;
        for w in batch {
            let m = match w {
                Write::Message(m) => m,
                Write::Reaction(r) => {
                    let result = if r.remove {
                        unreact.execute(params![r.network, r.msgid, r.nick, r.emoji])
                    } else {
                        react.execute(params![r.network, r.msgid, r.nick, r.emoji, r.time])
                    };
                    if let Err(e) = result {
                        tracing::debug!(error = %e, "skipping reaction for unknown network");
                    }
                    continue;
                }
                Write::Redact(network, msgid) => {
                    unindex.execute(params![network, msgid])?;
                    blank.execute(params![network, msgid])?;
                    drop_reactions.execute(params![network, msgid])?;
                    continue;
                }
                Write::Flush(_) => continue,
            };
            // A message for a network deleted meanwhile fails the foreign key; skip it.
            if let Err(e) = upsert_buffer.execute(params![m.network, m.buffer_key, m.buffer_name]) {
                tracing::debug!(error = %e, "skipping message for unknown network");
                continue;
            }
            insert.execute(params![
                m.network,
                m.buffer_key,
                m.time,
                m.kind,
                m.nick,
                m.text,
                m.plain,
                m.own,
                m.highlight,
                m.msgid,
                m.reply_to
            ])?;
        }
    }
    tx.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_id(buffer: &str, time: i64, msgid: Option<&str>) -> NewMessage {
        NewMessage {
            network: 1,
            buffer_key: buffer.into(),
            buffer_name: buffer.into(),
            time,
            kind: "message".into(),
            nick: Some("alice".into()),
            text: format!("at {time}"),
            plain: format!("at {time}"),
            own: false,
            highlight: false,
            msgid: msgid.map(Into::into),
            reply_to: None,
        }
    }

    #[test]
    fn repeated_msgids_are_stored_once_and_latest_is_known() {
        let store = Store::in_memory().unwrap();
        let net = store.add_network("{}").unwrap();
        assert_eq!(net, 1);
        store.insert(with_id("#a", 10, Some("x1"))).unwrap();
        store.insert(with_id("#a", 20, Some("x2"))).unwrap();
        store.insert(with_id("#a", 20, Some("x2"))).unwrap(); // from chat history again
        store.insert(with_id("#b", 5, None)).unwrap();
        store.insert(with_id("#b", 6, None)).unwrap();
        store.insert(with_id("#a", 30, None)).unwrap(); // our own quit, say
        assert_eq!(store.backlog(1, "#a", None, 10).unwrap().len(), 3);
        let latest = store.latest_per_buffer(1).unwrap();
        assert_eq!(latest["#a"], (20, Some("x2".to_owned())));
        assert_eq!(latest["#b"], (6, None));
    }

    #[test]
    fn read_markers_count_unread_and_only_move_forward() {
        let store = Store::in_memory().unwrap();
        store.add_network("{}").unwrap();
        let mut hl = with_id("#a", 30, Some("h"));
        hl.highlight = true;
        let mut own = with_id("#a", 40, Some("o"));
        own.own = true;
        for m in [
            with_id("#a", 10, Some("1")),
            with_id("#a", 20, Some("2")),
            hl,
            own,
        ] {
            store.insert(m).unwrap();
        }
        let a = |s: &Store| {
            s.open_buffers()
                .unwrap()
                .into_iter()
                .find(|b| b.key == "#a")
                .unwrap()
        };
        assert_eq!(
            (a(&store).read_time, a(&store).unread, a(&store).highlights),
            (None, 3, 1)
        );

        assert!(store.set_read_time(1, "#a", "#a", 20).unwrap());
        assert_eq!(
            (a(&store).read_time, a(&store).unread, a(&store).highlights),
            (Some(20), 1, 1)
        );
        assert!(
            !store.set_read_time(1, "#a", "#a", 15).unwrap(),
            "never moves back"
        );
        assert!(store.set_read_time(1, "#a", "#a", 40).unwrap());
        assert_eq!((a(&store).unread, a(&store).highlights), (0, 0));
        // A marker can arrive for a buffer with no messages yet.
        assert!(store.set_read_time(1, "bob", "Bob", 5).unwrap());
    }

    #[test]
    fn replies_and_reactions_come_back_with_the_backlog() {
        let store = Store::in_memory().unwrap();
        store.add_network("{}").unwrap();
        let mut reply = with_id("#a", 20, Some("r"));
        reply.reply_to = Some("p".into());
        store.insert(with_id("#a", 10, Some("p"))).unwrap();
        store.insert(reply).unwrap();
        let react = |nick: &str, emoji: &str, remove| NewReaction {
            network: 1,
            msgid: "p".into(),
            nick: nick.into(),
            emoji: emoji.into(),
            time: 30,
            remove,
        };
        store.react(react("bob", "👍", false)).unwrap();
        store.react(react("bob", "👍", false)).unwrap(); // repeated: kept once
        store.react(react("carol", "👍", false)).unwrap();
        store.react(react("carol", "🎉", false)).unwrap();
        store.react(react("carol", "🎉", true)).unwrap(); // taken back

        let lines = store.backlog(1, "#a", None, 10).unwrap();
        assert_eq!(lines[1].reply_to.as_deref(), Some("p"));
        let got: Vec<_> = lines[0]
            .reactions
            .iter()
            .map(|r| (r.nick.as_str(), r.emoji.as_str()))
            .collect();
        assert_eq!(got, [("bob", "👍"), ("carol", "👍")]);
        assert!(lines[1].reactions.is_empty());
    }

    #[test]
    fn redacted_messages_lose_their_text_search_and_reactions() {
        let store = Store::in_memory().unwrap();
        store.add_network("{}").unwrap();
        let mut secret = with_id("#a", 10, Some("s"));
        secret.text = "my password is hunter2".into();
        secret.plain = secret.text.clone();
        store.insert(secret).unwrap();
        store.insert(with_id("#a", 20, Some("k"))).unwrap();
        store
            .react(NewReaction {
                network: 1,
                msgid: "s".into(),
                nick: "bob".into(),
                emoji: "😬".into(),
                time: 15,
                remove: false,
            })
            .unwrap();
        assert_eq!(store.search("hunter2", None, None, 10).unwrap().len(), 1);

        store.redact(1, "s").unwrap();
        store.redact(1, "s").unwrap(); // again: no harm
        store.redact(1, "unknown").unwrap();
        let lines = store.backlog(1, "#a", None, 10).unwrap();
        assert_eq!(lines.len(), 2, "the row stays, in place");
        assert!(lines[0].redacted && lines[0].text.is_empty() && lines[0].reactions.is_empty());
        assert!(!lines[1].redacted && !lines[1].text.is_empty());
        assert!(store.search("hunter2", None, None, 10).unwrap().is_empty());
        // The index is still consistent: other messages are still found.
        assert_eq!(store.search("at", None, None, 10).unwrap().len(), 1);
    }

    #[test]
    fn app_settings_round_trip() {
        let store = Store::in_memory().unwrap();
        assert_eq!(store.setting("app").unwrap(), None);
        store.set_setting("app", "{\"a\":1}").unwrap();
        store.set_setting("app", "{\"a\":2}").unwrap();
        assert_eq!(store.setting("app").unwrap().as_deref(), Some("{\"a\":2}"));
    }

    fn msg(network: i64, buffer: &str, time: i64, nick: &str, text: &str) -> NewMessage {
        NewMessage {
            network,
            buffer_key: buffer.to_lowercase(),
            buffer_name: buffer.to_owned(),
            time,
            kind: "message".into(),
            nick: Some(nick.into()),
            text: text.into(),
            plain: text.into(),
            own: false,
            highlight: false,
            msgid: None,
            reply_to: None,
        }
    }

    #[test]
    fn networks_crud() {
        let s = Store::in_memory().unwrap();
        let a = s.add_network(r#"{"name":"a"}"#).unwrap();
        let b = s.add_network(r#"{"name":"b"}"#).unwrap();
        s.update_network(a, r#"{"name":"A"}"#).unwrap();
        assert_eq!(
            s.networks().unwrap(),
            [(a, r#"{"name":"A"}"#.into()), (b, r#"{"name":"b"}"#.into())]
        );
        s.remove_network(a).unwrap();
        assert_eq!(s.networks().unwrap().len(), 1);
    }

    #[test]
    fn backlog_pages_oldest_first() {
        let s = Store::in_memory().unwrap();
        let n = s.add_network("{}").unwrap();
        for i in 0..10 {
            s.insert(msg(n, "#Rust", 1000 + i, "bob", &format!("line {i}")))
                .unwrap();
        }
        s.insert(msg(n, "#other", 1005, "bob", "elsewhere"))
            .unwrap();

        let page = s.backlog(n, "#rust", None, 3).unwrap();
        assert_eq!(
            page.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
            ["line 7", "line 8", "line 9"]
        );
        assert_eq!(page[0].buffer, "#Rust");
        let older = s.backlog(n, "#rust", Some(page[0].time), 3).unwrap();
        assert_eq!(
            older.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
            ["line 4", "line 5", "line 6"]
        );
        assert_eq!(s.last_time(n, "#rust").unwrap(), Some(1009));
        assert_eq!(s.last_time(n, "#none").unwrap(), None);
    }

    #[test]
    fn full_text_search() {
        let s = Store::in_memory().unwrap();
        let n = s.add_network("{}").unwrap();
        s.insert(msg(
            n,
            "#rust",
            1,
            "alice",
            "Has anyone tried tokio-rustls?",
        ))
        .unwrap();
        s.insert(msg(n, "#rust", 2, "bob", "rustls works great"))
            .unwrap();
        s.insert(msg(n, "#go", 3, "carol", "Café talk")).unwrap();

        let hits = s.search("rustls", None, None, 10).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].nick.as_deref(), Some("bob")); // newest first
        assert_eq!(s.search("tok", None, None, 10).unwrap().len(), 1); // prefix
        assert_eq!(s.search("cafe", None, None, 10).unwrap().len(), 1); // diacritics
        assert_eq!(s.search("alice", None, None, 10).unwrap().len(), 1); // nick column
        assert_eq!(
            s.search("rustls", Some(n), Some("#go"), 10).unwrap().len(),
            0
        );
        assert!(s.search("\"unbalanced", None, None, 10).is_ok());
        assert!(s.search("   ", None, None, 10).unwrap().is_empty());
    }

    #[test]
    fn buffers_open_and_close() {
        let s = Store::in_memory().unwrap();
        let n = s.add_network("{}").unwrap();
        s.insert(msg(n, "bob", 1, "bob", "hi")).unwrap();
        s.flush().unwrap();
        assert_eq!(s.open_buffers().unwrap().len(), 1);
        s.close_buffer(n, "bob").unwrap();
        assert!(s.open_buffers().unwrap().is_empty());
        s.insert(msg(n, "bob", 2, "bob", "again")).unwrap();
        s.flush().unwrap();
        assert_eq!(s.open_buffers().unwrap().len(), 1);
    }

    #[test]
    fn removing_a_network_deletes_history_and_index() {
        let s = Store::in_memory().unwrap();
        let n = s.add_network("{}").unwrap();
        s.insert(msg(n, "#a", 1, "x", "findme")).unwrap();
        s.remove_network(n).unwrap();
        assert!(s.search("findme", None, None, 10).unwrap().is_empty());
        // Messages for the deleted network are dropped, not fatal.
        s.insert(msg(n, "#a", 2, "x", "late")).unwrap();
        s.flush().unwrap();
    }

    #[test]
    fn reopening_a_file_keeps_data() {
        let dir = std::env::temp_dir().join(format!("chatstore-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.db");
        let _ = std::fs::remove_file(&path);
        {
            let s = Store::open(&path).unwrap();
            let n = s.add_network("{}").unwrap();
            s.insert(msg(n, "#a", 1, "x", "persisted")).unwrap();
            s.flush().unwrap();
        }
        let s = Store::open(&path).unwrap();
        assert_eq!(s.search("persisted", None, None, 10).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
