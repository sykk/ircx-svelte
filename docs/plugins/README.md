# Writing a plugin

A plugin is a folder holding:

- `plugin.json`: what it is, the `/commands` it adds and the permissions it wants
- `plugin.wasm`: a WebAssembly component built for the
  [`ircx:plugin@0.1.0`](../../crates/plugins/wit/plugin.wit) world

Install it from **Settings → Plugins → Install from folder**, or copy the folder into the
plugins folder (**Open plugins folder** there):

```
~/.local/share/io.github.sykk.ircx/plugins/                    (Linux)
%APPDATA%\io.github.sykk.ircx\plugins\                          (Windows)
~/Library/Application Support/io.github.sykk.ircx/plugins/      (macOS)
```

It starts turned off. **Permissions** shows what it asks for; **Allow and turn on**
grants exactly that.

## plugin.json

```json
{
  "name": "Dice",
  "version": "1.0.0",
  "description": "Rolls dice for everyone in the conversation to see.",
  "author": "you",
  "api": "0.1",
  "permissions": ["messages:send"],
  "commands": [
    { "name": "roll", "usage": "[dice, like 2d6]", "description": "Rolls dice and says the result" }
  ]
}
```

`api` is the plugin API version it was built for; ircx refuses others. Command names are
up to 32 lowercase letters, digits and dashes. Built-in commands (`/join`, `/msg`, …)
always win, so pick a name ircx doesn't use.

| Permission | Lets it |
|---|---|
| `messages:read` | Get `on-message` for every message arriving or sent (not history) |
| `messages:send` | `send-message` and `send-notice` as you |
| `messages:transform` | Get `on-outgoing` for what you send, and change or stop it |
| `irc:raw` | `send-raw` any IRC line as you |
| `storage` | `storage-get` / `storage-set` its own data (keys ≤ 200 bytes, values ≤ 64 KiB) |

Without a permission, the matching call returns an error and the matching hook isn't
called. `log` and `show` (a line only you see) need none.

## Where it can act

Besides permissions, the user chooses where a plugin acts: everywhere (the default), or
only in some conversations and whole networks. Outside those places:

- `on-message` isn't called, and `on-outgoing` isn't called for text sent there.
- Its /commands are refused with a message saying so, and `on-command` isn't called.
- `send-message` and `send-notice` to a target there return an error, and `show` there
  does nothing. A network's server buffer counts as in scope only when the whole network is.
- `send-raw` works only on a network that's in scope, whole or through one of its
  conversations, since a raw line can't be held to one conversation.

So handle errors from sending, even with `messages:send` granted. The choice can change
while the plugin runs, and applies at once.

## Writing one in Rust

[`plugins/dice`](../../plugins/dice) is a complete example. In short:

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
wit-bindgen = "0.64"
```

```rust
wit_bindgen::generate!({ path: "path/to/crates/plugins/wit", world: "plugin" });
use ircx::plugin::host;

struct MyPlugin;

impl Guest for MyPlugin {
    fn init() -> Result<(), String> { Ok(()) }
    fn on_message(m: Message) {}
    fn on_command(c: Context, name: String, args: String) -> Result<(), String> {
        host::show(c.network, &c.buffer, &format!("/{name} {args}"));
        Ok(())
    }
    fn on_outgoing(_: Context, _: String, _: String) -> Outgoing { Outgoing::Keep }
}

export!(MyPlugin);
```

Build it and put it together:

```bash
rustup target add wasm32-wasip2
```

```bash
cargo build --release --target wasm32-wasip2 --manifest-path plugins/dice/Cargo.toml
```

```bash
mkdir -p dice && cp plugins/dice/plugin.json dice/ && cp plugins/dice/target/wasm32-wasip2/release/dice.wasm dice/plugin.wasm
```

Any language that builds WASI 0.2 components works the same way: implement the `plugin`
world's exports.

## Limits

Each call gets a fuel budget (about 200 million instructions) and the plugin 64 MiB of
memory, with no files, network or environment. A plugin that runs out, traps or panics is
stopped and shows why in Settings → Plugins; it stays off until turned on again. A call can
make at most 50 requests (messages, raw lines, shown lines). Warnings and errors it logs
appear under **Problems** in its Permissions view.
