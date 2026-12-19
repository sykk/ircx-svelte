# ircx

A modern desktop IRC client in Rust: full IRCv3, plugins, and (later) voice/video.

**Status: Phase 1 (daily driver).** Saved networks with passwords in the system keyring,
automatic reconnect, searchable history in SQLite, IRCv3 Tier 1 (away/account tracking,
WHOX, STS, MONITOR, mode tracking, standard replies), SASL SCRAM-SHA-256 / EXTERNAL /
PLAIN, client certificates (CertFP), trusting self-signed server certificates by
fingerprint, IRC colors and links, highlight words, notifications and a tray icon.

**Phase 2:** chat history: messages sent while you were away are fetched
when you reconnect or join (IRCv3 `chathistory`), without repeats or notifications, and
scrolling up past what's stored fetches older messages from the server. Read markers:
a "New messages" line shows where you left off, unread counts survive restarts, and reading
on one client marks it read on your others (IRCv3 `draft/read-marker`). Replies and reactions:
hover a message to reply to it (shown with a quote of what it answers) or react with an emoji;
click a reaction to add or take back yours (IRCv3 `+draft/reply`, `+draft/react`). Typing indicators:
"alice is typing…" above the input, and others see yours unless you turn it off in Settings
(IRCv3 `+typing`). Deleting messages: your own, or anyone's in a channel you
operate; the text is gone from the screen, the local store and search (IRCv3
`draft/message-redaction`). Multi-line messages: Shift+Enter lines and long
lines go as one message and arrive whole (IRCv3 `draft/multiline`); elsewhere they're
split as before. [soju](https://soju.im) bouncers: add your soju login once and each
network on it shows up on its own, kept in step as you add, change or delete them in
ircx (Settings → Networks) or anywhere else (`soju.im/bouncer-networks`).
Tested against [Ergo](https://github.com/ergochat/ergo) and soju.

**Phase 3 (customization):** themes. Settings → Appearance (laid out like ircx-old's) has
System, Dark and Light, installed themes, an accent colour, density, timestamps, nick
colours, IRC formatting, text size, window scale and a compact sidebar, all shown on a
sample conversation as you change them. Themes are folders of CSS custom properties;
see [docs/themes](docs/themes/README.md). Plugins: sandboxed WebAssembly components
that can add /commands, read and send messages, change what you send and keep data, each
only with the permissions you allow in Settings → Plugins; see
[docs/plugins](docs/plugins/README.md) and the [Dice](plugins/dice) example. Each plugin can
be allowed everywhere or only in the conversations and networks you choose. Notification
levels: each conversation, or a whole network, can notify for every message, highlights only,
or nothing (muted: no notifications or highlight badge, though unread counts still rise). Set
them from the bell in a conversation's header or in Settings → Notifications. Away after
idle: after the time you choose in Settings → Notifications, every network is told you're
away (with the away message in its own settings) and using ircx brings you back; an away
you set with `/away reason` is left alone, survives reconnects and ends with `/back`.

## Layout

```
crates/
  irc-proto/    Parse/serialize IRC lines, tags, CAP lists, ISUPPORT, formatting. No I/O.
  irc-client/   One connection: TCP/TLS, certificate pinning, client certs, CAP LS 302,
                SASL (SCRAM-SHA-256, EXTERNAL, PLAIN), STS, PING, nick collisions.
  store/        (chat-store) SQLite: saved networks, history, FTS5 search. Batched writes.
  plugins/      (chat-plugins) The wasmtime plugin host, its WIT interface and permissions.
  core/         (chat-core) Networks, reconnects, keyring, channel state, /commands, event bus.
app/            Svelte UI (src/) + Tauri shell (src-tauri/)
scripts/        ergo.sh, soju.sh: local test server and bouncer in Docker
docs/adr/       Architecture decisions
docs/themes/    How to write a theme, and an example
docs/plugins/   How to write a plugin
plugins/        Example plugins (built for wasm32-wasip2)
```

The UI only talks to `chat-core` through a handful of Tauri commands (see
`app/src-tauri/src/main.rs`) and a stream of JSON `CoreEvent`s (see `crates/core/src/events.rs`). Nothing in the core knows
about Tauri, so the same core could later run headless.

## Running

Local IRC server (Docker):

```bash
scripts/ergo.sh
```

It turns on message deletion, which Ergo leaves off by default, and turns off its per-IP
connection limits (every connection comes from the same Docker address) and fakelag (so
tests can send many messages quickly); run it again after
updating to pick up new settings (accounts and history are kept in the `ircx-ergo-data` volume).

A soju bouncer in front of it, on 127.0.0.1:6668 (builds soju from source the first time):

```bash
scripts/soju.sh
```

Log in as `ircx-test` / `ircx-test-password` (test-only; the bouncer starts empty each time),
then add networks from Settings → Networks → **Add network** (Ergo is `127.0.0.1`, port
6667, no TLS).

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
rustup target add wasm32-wasip2                                    # once: plugin tests build plugins
cargo test                                                         # unit + fake-server tests
cargo test -p chat-core --test ergo -- --ignored --test-threads=1  # against local Ergo
cargo test -p chat-core --test soju -- --ignored --test-threads=1  # against local soju
cargo clippy --all-targets -- -D warnings
```

Data lives in the OS data folder (`~/.local/share/io.github.sykk.ircx` on Linux);
passwords live in the system keyring.

## Shortcuts

Tab completes nicks, channels and /commands · Alt+↑/↓ switches buffers · Ctrl+F searches ·
Ctrl+, opens settings · Shift+Enter adds a line · click a nick to mention, double-click to
message · `/monitor +nick` watches someone (online dot in the sidebar).

## Client certificates (CertFP)

Make a certificate and point a network's **Client certificate** setting at it. Networks
that support it then log you in with SASL EXTERNAL, no password needed (register the
certificate with the network's NickServ first, e.g. `/msg NickServ CERT ADD`):

```bash
openssl req -x509 -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 1825 -subj /CN=ircx -keyout ircx.pem -out ircx.pem
```

## What's next

Phase 3, continued: more plugin hooks (raw lines, timers, notifications, link previews),
scripting, and a plugin SDK.
