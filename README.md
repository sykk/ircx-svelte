# ircclient (working name)

A modern desktop IRC client in Rust: full IRCv3, plugins, and (later) voice/video.

**Status: Phase 1 (daily driver).** Saved networks with passwords in the system keyring,
automatic reconnect, searchable history in SQLite, IRCv3 Tier 1 (away/account tracking,
WHOX, STS, mode tracking, standard replies), IRC colors and links, notifications for
highlights, and a tray icon. Tested against [Ergo](https://github.com/ergochat/ergo).

## Layout

```
crates/
  irc-proto/    Parse/serialize IRC lines, tags, CAP lists, ISUPPORT, formatting. No I/O.
  irc-client/   One connection: TCP/TLS, CAP LS 302, SASL PLAIN, STS, PING, nick collisions.
  store/        (chat-store) SQLite: saved networks, history, FTS5 search. Batched writes.
  core/         (chat-core) Networks, reconnects, keyring, channel state, /commands, event bus.
app/            Svelte UI (src/) + Tauri shell (src-tauri/)
scripts/        ergo.sh: local test server in Docker
docs/adr/       Architecture decisions
```

The UI only talks to `chat-core` through a handful of Tauri commands (see
`app/src-tauri/src/main.rs`) and a stream of JSON `CoreEvent`s (see `crates/core/src/events.rs`). Nothing in the core knows
about Tauri, so the same core could later run headless.

## Running

Local IRC server (Docker):

```bash
scripts/ergo.sh
```

Terminal client (no GUI needed):

```bash
cargo run -p chat-core --example cli -- 127.0.0.1 6667 tester '#test'
```

Desktop app (needs WebKitGTK and Node.js; on Arch/CachyOS:
`sudo pacman -S --needed webkit2gtk-4.1 nodejs npm`, plus `libayatana-appindicator`
for the tray icon):

```bash
cd app && npm install && npm run tauri dev
```

## Tests

```bash
cargo test                                                         # unit + fake-server tests
cargo test -p chat-core --test ergo -- --ignored --test-threads=1  # against local Ergo
cargo clippy --all-targets -- -D warnings
```

Data lives in the OS data folder (`~/.local/share/dev.ircclient.desktop` on Linux);
passwords live in the system keyring.

## Shortcuts

Tab completes nicks, channels and /commands · Alt+↑/↓ switches buffers · Ctrl+F searches ·
Shift+Enter adds a line · click a nick to mention, double-click to message.

## What's next

Phase 1 leftovers: SASL EXTERNAL/SCRAM, certificate pinning (instead of turning
verification off), MONITOR, per-network highlight words, settings UI for notifications.
Phase 2: chathistory, read markers, replies/reactions, typing, redaction, multiline, soju.
