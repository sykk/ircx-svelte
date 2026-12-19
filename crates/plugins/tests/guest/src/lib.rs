// The generated bindings pass a whole message as arguments.
#![allow(clippy::too_many_arguments)]

wit_bindgen::generate!({ path: "../../wit", world: "plugin" });

use ircx::plugin::host;
use ircx::plugin::types::LogLevel;

struct TestPlugin;

impl Guest for TestPlugin {
    fn init() -> Result<(), String> {
        host::log(LogLevel::Info, "test plugin started");
        Ok(())
    }

    fn on_message(m: Message) {
        if !m.own && m.text == "ping" {
            let _ = host::send_message(m.network, &m.buffer, &format!("pong, {}", m.nick));
        }
    }

    fn on_command(c: Context, name: String, args: String) -> Result<(), String> {
        match name.as_str() {
            "say" => host::send_message(c.network, &c.buffer, &args),
            "raw" => host::send_raw(c.network, &args),
            "tell" => {
                let (target, text) = args.split_once(' ').unwrap_or((&args, ""));
                host::send_message(c.network, target, text)
            }
            "count" => {
                let n: u64 = host::storage_get("count")?
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0)
                    + 1;
                host::storage_set("count", Some(&n.to_string()))?;
                host::show(c.network, &c.buffer, &format!("count is {n}"));
                Ok(())
            }
            "warn" => {
                host::log(LogLevel::Warn, &args);
                Ok(())
            }
            "spin" => {
                let mut x: u64 = args.len() as u64;
                loop {
                    x = std::hint::black_box(x.wrapping_mul(31).wrapping_add(7));
                }
            }
            "crash" => panic!("asked to crash"),
            "fail" => Err(format!("can't do {args}")),
            _ => Err(format!("unknown command {name}")),
        }
    }

    fn on_outgoing(_c: Context, _target: String, text: String) -> Outgoing {
        if text.contains("secret") {
            Outgoing::Drop
        } else if text.contains(":shrug:") {
            Outgoing::Replace(text.replace(":shrug:", r"¯\_(ツ)_/¯"))
        } else {
            Outgoing::Keep
        }
    }
}

export!(TestPlugin);
