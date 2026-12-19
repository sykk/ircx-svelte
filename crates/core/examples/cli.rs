//! A bare terminal frontend for the core, for trying things without the GUI.
//!
//!     cargo run -p chat-core --example cli -- 127.0.0.1 6667 tester '#test'
//!
//! Add `--tls` for TLS. For SASL, set `SASL_USER` and `SASL_PASS`.
//! Type messages to send them to the current buffer, `/switch <buffer>` to
//! change buffer, and any other `/command` (e.g. `/join #rust`, `/quit`).

use chat_core::{Core, CoreEvent, LineKind, NetworkForm, NetworkSettings, SERVER_BUFFER, Status};
use tokio::io::{AsyncBufReadExt, BufReader};

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let tls = args.iter().any(|a| a == "--tls");
    args.retain(|a| a != "--tls");
    let [host, port, nick, channels @ ..] = args.as_slice() else {
        eprintln!("usage: cli <host> <port> <nick> [#channel ...] [--tls]");
        std::process::exit(2);
    };

    let mut settings = NetworkSettings::new(
        host.as_str(),
        port.parse().expect("port must be a number"),
        tls,
        nick.as_str(),
    );
    settings.channels = channels.to_vec();
    settings.sasl_username = std::env::var("SASL_USER").ok();
    let form = NetworkForm {
        settings,
        sasl_password: std::env::var("SASL_PASS").ok(),
        server_password: None,
    };

    // Nothing is saved: this core keeps its history in memory.
    let core = Core::in_memory();
    let mut events = core.subscribe();
    let network = core.add_network(form).await.expect("invalid settings").id;
    let mut current = SERVER_BUFFER.to_owned();
    let mut quitting = false;
    let mut stdin_done = false;
    let mut stdin = BufReader::new(tokio::io::stdin()).lines();

    loop {
        tokio::select! {
            event = events.recv() => {
                let Ok(event) = event else { break };
                match event {
                    CoreEvent::Line(mut l) => {
                        l.text = chat_core::strip_formatting(&l.text);
                        let who = l.nick.as_deref().unwrap_or("");
                        let body = match l.kind {
                            LineKind::Message => format!("<{who}> {}", l.text),
                            LineKind::Notice => format!("-{who}- {}", l.text),
                            LineKind::Action => format!("* {who} {}", l.text),
                            LineKind::Error => format!("!! {}", l.text),
                            _ => format!("-- {}", l.text),
                        };
                        println!("[{}] {body}", l.buffer);
                    }
                    CoreEvent::Joined { channel, .. } => current = channel,
                    CoreEvent::Topic { channel, topic, .. } => println!("[{channel}] topic: {topic}"),
                    CoreEvent::Users { channel, users, .. } => println!("[{channel}] {} users", users.len()),
                    CoreEvent::Status { status: Status::Disconnected { .. }, .. } if quitting => break,
                    _ => {}
                }
            }
            line = stdin.next_line(), if !stdin_done => {
                let Ok(Some(line)) = line else {
                    stdin_done = true;
                    quitting = true;
                    let _ = core.disconnect(network, Some("stdin closed"));
                    continue;
                };
                if line.starts_with("/quit") || line.starts_with("/disconnect") {
                    quitting = true;
                }
                if let Some(buffer) = line.strip_prefix("/switch ") {
                    current = buffer.trim().to_owned();
                    println!("-- now talking in {current}");
                } else if let Err(e) = core.input(network, &current, &line) {
                    println!("!! {e}");
                }
            }
        }
    }
}
