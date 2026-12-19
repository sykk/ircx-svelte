# 1. Desktop-first, with a UI-independent core

Date: 2026-12-18 · Status: accepted

## Context

The goal is a desktop IRC client with full IRCv3 support, plugins, and later voice/video.
It's a solo project for now, but may take contributors later.

## Decision

- **Rust** for everything except the UI markup.
- **Three library crates**, each depending only on the one below it:
  `irc-proto` (wire format, no I/O) → `irc-client` (one connection) → `chat-core`
  (networks, state, commands, events).
- **Tauri + Svelte** for the UI. The UI talks to the core only through three commands and
  one serialized event stream, so the core stays testable and could run headless later.
- **No built-in bouncer.** People who want to stay connected use soju. Its
  `bouncer-networks` extension lives in the core (`crates/core/src/bouncer.rs`), not a
  plugin: it has to act during login (`BOUNCER BIND`) and create networks, which the
  planned plugin hooks (core events) can't.
- **Call media will run in Rust** (LiveKit SDK or webrtc-rs), not the webview, because
  WebKitGTK's WebRTC support on Linux is unreliable. A spike will check how to show
  video frames in the UI before Phase 4.

## Consequences

- Protocol logic is tested without a network (in-memory streams) and against a real Ergo
  server in CI.
- The JSON event shape is a contract between the core and the UI; change it on purpose.
- Plugins (Phase 3) will hook into the core's event bus, not into the UI.
