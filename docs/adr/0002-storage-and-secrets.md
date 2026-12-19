# 2. SQLite for history, the OS keyring for passwords

Date: 2026-12-18 · Status: accepted

## Decision

- **One SQLite database** (`chat-store`) holds saved networks, buffers and every message
  except server-buffer noise. FTS5 indexes the formatting-free text and nicks.
- **Writes are batched** on a dedicated thread (one transaction per ~200 ms or 500
  messages); reads use a second connection. WAL mode lets both run at once.
- **Buffer keys are folded with RFC 1459 rules** everywhere (core, store and UI), so
  storage doesn't depend on a server's CASEMAPPING being known yet.
- **Passwords never touch the database.** They go to the OS keyring (Secret Service,
  Keychain, Credential Manager). If the keyring is unavailable, they're kept in memory for
  the session and the user is told.
- **The UI loads history on demand**: when a buffer is first opened, and in pages as you
  scroll up, always asking for messages older than the oldest one shown, so live and stored
  lines never duplicate.

- **App-wide settings** (highlight words, hushed nicks, notification choices, quiet hours,
  close-to-tray) live as one JSON value in an `app_settings` table (schema v2). Highlight
  words apply on every network, as in ircx-old.

## Consequences

- Removing a network deletes its history (foreign-key cascade, FTS kept in sync by triggers).
- Schema changes need a migration step in `chat-store` (`PRAGMA user_version`).
