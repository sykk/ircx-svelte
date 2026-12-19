//! /roll 2d6: rolls dice and says the result in the conversation.

// The generated bindings pass a whole message as arguments.
#![allow(clippy::too_many_arguments)]

wit_bindgen::generate!({ path: "../../crates/plugins/wit", world: "plugin" });

use std::cell::Cell;

use ircx::plugin::host;

struct Dice;

thread_local! {
    static SEED: Cell<u64> = const { Cell::new(0) };
}

/// xorshift, seeded from the clock: fair enough for dice.
fn random(below: u64) -> u64 {
    SEED.with(|s| {
        let mut x = s.get();
        if x == 0 {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(1);
            x = now | 1;
        }
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        s.set(x);
        x % below
    })
}

/// "2d6" → (2, 6). "d20" is one die; nothing at all is 1d6.
fn parse(spec: &str) -> Result<(u64, u64), String> {
    let spec = spec.trim().to_ascii_lowercase();
    if spec.is_empty() {
        return Ok((1, 6));
    }
    let bad = || format!("\"{spec}\" isn't dice. Try 2d6 or d20.");
    let (count, sides) = spec.split_once('d').ok_or_else(bad)?;
    let count = if count.is_empty() {
        1
    } else {
        count.parse().map_err(|_| bad())?
    };
    let sides: u64 = sides.parse().map_err(|_| bad())?;
    if !(1..=20).contains(&count) || !(2..=1000).contains(&sides) {
        return Err("Roll 1 to 20 dice of 2 to 1000 sides.".into());
    }
    Ok((count, sides))
}

impl Guest for Dice {
    fn init() -> Result<(), String> {
        Ok(())
    }

    fn on_message(_: Message) {}

    fn on_command(c: Context, _name: String, args: String) -> Result<(), String> {
        let (count, sides) = parse(&args)?;
        let rolls: Vec<u64> = (0..count).map(|_| random(sides) + 1).collect();
        let total: u64 = rolls.iter().sum();
        let shown: Vec<String> = rolls.iter().map(u64::to_string).collect();
        let text = if count == 1 {
            format!("rolls d{sides}: {total}")
        } else {
            format!("rolls {count}d{sides}: {} = {total}", shown.join(" + "))
        };
        if c.buffer == "*server*" {
            host::show(c.network, &c.buffer, &text);
            Ok(())
        } else {
            host::send_message(c.network, &c.buffer, &text)
        }
    }

    fn on_outgoing(_: Context, _: String, _: String) -> Outgoing {
        Outgoing::Keep
    }
}

export!(Dice);
