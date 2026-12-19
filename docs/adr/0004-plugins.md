# 4. Plugins: WebAssembly components with granted permissions

Date: 2026-12-19 · Status: accepted

## Decision

A plugin is a WebAssembly component (`crates/plugins/wit/plugin.wit`, package
`ircx:plugin@0.1.0`) run by wasmtime, with `plugin.json` saying what it is, which
`/commands` it adds and which permissions it wants. It runs in a sandbox: WASI with nothing
in it (no files, network, environment or arguments), 64 MiB of memory, and a fuel budget per
call. Anything it does outside its own memory is a host function, and each one checks the
permissions the user granted.

- **Start off, grant on.** Installing a plugin grants nothing. Turning it on grants exactly
  what its manifest asks for; turning it off clears that. An update that asks for more
  stays off until it's allowed again.
- **One thread.** Plugins run on a thread of their own, so a slow plugin never blocks the
  async runtime. What a plugin asks ircx to do is queued and carried out after the call
  returns, on another thread, so a plugin never re-enters the core and can't deadlock it.
- **Failures stop the plugin, not ircx.** Running out of fuel, a trap or a panic stops that
  plugin (shown in Settings → Plugins) until it's turned on again.
- **Messages a plugin sends aren't fed back through plugins' rewrites**, and history
  (messages from before you were there) isn't delivered at all.
- **Built-in commands win.** Only `/commands` ircx doesn't know reach plugins.

## Why WebAssembly and not ircx-old's QuickJS

ircx-old ran JavaScript plugins in QuickJS. That works, but ties plugins to one language
and to an interpreter we embed and keep safe. Components let plugins be written in
anything that compiles to them (Rust, C, Go, JS via componentize), the interface is
typed and versioned in WIT, and wasmtime's sandbox and fuel metering are maintained by
people whose job that is.

Costs: wasmtime adds noticeably to build time and binary size, and plugin authors need a
toolchain (`rustup target add wasm32-wasip2`). Compiling a plugin when it's turned on
takes a moment; that happens off the UI's path.

## Later

- Finer grants: ircx-old let a permission be limited to some channels. Here a permission
  covers every network and channel for now.
- More hooks: raw lines, timers, notification rules, link previews, rendering. Each is a
  new WIT function and, if it reaches anything new, a new permission.
- A plugin SDK crate wrapping the WIT bindings, and a plugin catalogue.
