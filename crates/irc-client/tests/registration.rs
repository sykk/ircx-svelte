//! Drives a client against a scripted in-memory server.

use std::time::Duration;

use base64::Engine;
use futures::{SinkExt, StreamExt};
use irc_client::codec::IrcCodec;
use irc_client::proto::Message;
use irc_client::{Client, Config, Event, Sasl};
use tokio::io::DuplexStream;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_util::codec::Framed;

struct FakeServer(Framed<DuplexStream, IrcCodec>);

impl FakeServer {
    async fn send(&mut self, line: &str) {
        self.0.send(Message::parse(line).unwrap()).await.unwrap();
    }

    async fn expect(&mut self, command: &str) -> Message {
        let msg = tokio::time::timeout(Duration::from_secs(2), self.0.next())
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {command}"))
            .expect("client closed")
            .unwrap();
        assert_eq!(msg.command, command, "unexpected message: {msg}");
        msg
    }
}

fn start(config: Config) -> (Client, UnboundedReceiver<Event>, FakeServer) {
    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let (client, events) = Client::from_stream(client_io, config);
    (
        client,
        events,
        FakeServer(Framed::new(server_io, IrcCodec::default())),
    )
}

async fn next_event(events: &mut UnboundedReceiver<Event>, want: impl Fn(&Event) -> bool) -> Event {
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .expect("timed out waiting for event")
            .expect("event stream ended");
        if want(&ev) {
            return ev;
        }
    }
}

#[tokio::test]
async fn cap_negotiation_with_sasl_plain() {
    let mut config = Config::new("test", 6667, false, "alice");
    config.sasl = Some(Sasl {
        username: "alice".into(),
        password: "hunter2".into(),
    });
    config.channels = vec!["#test".into(), "#rust".into()];
    let (client, mut events, mut server) = start(config);

    let ls = server.expect("CAP").await;
    assert_eq!(ls.params, ["LS", "302"]);
    server.expect("NICK").await;
    let user = server.expect("USER").await;
    assert_eq!(user.params, ["alice", "0", "*", "alice"]);

    // Multi-line LS, including a cap we don't support.
    server
        .send(":srv CAP * LS * :multi-prefix sasl=PLAIN,EXTERNAL draft/unknown")
        .await;
    server.send(":srv CAP * LS :echo-message server-time").await;
    let req = server.expect("CAP").await;
    assert_eq!(
        req.params,
        ["REQ", "echo-message multi-prefix sasl server-time"]
    );

    server
        .send(":srv CAP alice ACK :echo-message multi-prefix sasl server-time")
        .await;
    assert_eq!(server.expect("AUTHENTICATE").await.params, ["PLAIN"]);
    server.send("AUTHENTICATE +").await;
    let auth = server.expect("AUTHENTICATE").await;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&auth.params[0])
        .unwrap();
    assert_eq!(decoded, b"alice\0alice\0hunter2");

    server
        .send(":srv 900 alice alice!a@h alice :You are now logged in as alice")
        .await;
    server
        .send(":srv 903 alice :SASL authentication successful")
        .await;
    assert_eq!(server.expect("CAP").await.params, ["END"]);

    server.send(":srv 001 alice :Welcome").await;
    server
        .send(":srv 005 alice NETWORK=TestNet CHANTYPES=# :are supported")
        .await;
    assert_eq!(server.expect("JOIN").await.params, ["#test,#rust"]);

    server.send("PING :tok").await;
    assert_eq!(server.expect("PONG").await.params, ["tok"]);

    match next_event(&mut events, |e| matches!(e, Event::SaslSucceeded { .. })).await {
        Event::SaslSucceeded { account, mechanism } => {
            assert_eq!(account.as_deref(), Some("alice"));
            assert_eq!(mechanism, "PLAIN");
        }
        _ => unreachable!(),
    }
    next_event(
        &mut events,
        |e| matches!(e, Event::Registered { nick } if nick == "alice"),
    )
    .await;
    next_event(
        &mut events,
        |e| matches!(e, Event::NetworkName(n) if n == "TestNet"),
    )
    .await;

    // echo-message is on, so our message is not echoed locally; the server's echo is.
    client.privmsg("#test", "hello").unwrap();
    server.expect("PRIVMSG").await;
    server.send(":alice!a@h PRIVMSG #test :hello").await;
    let ev = next_event(
        &mut events,
        |e| matches!(e, Event::Message(m) if m.command == "PRIVMSG"),
    )
    .await;
    let Event::Message(m) = ev else {
        unreachable!()
    };
    assert_eq!(m.source.unwrap().user.as_deref(), Some("a")); // came from the server

    client.quit(Some("bye")).unwrap();
    assert_eq!(server.expect("QUIT").await.params, ["bye"]);
    drop(server);
    next_event(&mut events, |e| {
        matches!(e, Event::Disconnected { error: None })
    })
    .await;
}

#[tokio::test]
async fn sasl_failure_still_registers() {
    let mut config = Config::new("test", 6667, false, "alice");
    config.sasl = Some(Sasl {
        username: "alice".into(),
        password: "wrong".into(),
    });
    let (_client, mut events, mut server) = start(config);
    for cmd in ["CAP", "NICK", "USER"] {
        server.expect(cmd).await;
    }
    server.send(":srv CAP * LS :sasl").await;
    server.expect("CAP").await;
    server.send(":srv CAP * ACK :sasl").await;
    server.expect("AUTHENTICATE").await;
    server.send("AUTHENTICATE +").await;
    server.expect("AUTHENTICATE").await;
    server
        .send(":srv 904 alice :SASL authentication failed")
        .await;
    assert_eq!(server.expect("CAP").await.params, ["END"]);
    next_event(&mut events, |e| matches!(e, Event::SaslFailed { .. })).await;
}

#[tokio::test]
async fn sasl_is_not_requested_without_credentials_or_plain() {
    let (_c, _e, mut server) = start(Config::new("test", 6667, false, "bob"));
    for cmd in ["CAP", "NICK", "USER"] {
        server.expect(cmd).await;
    }
    server
        .send(":srv CAP * LS :sasl=EXTERNAL multi-prefix")
        .await;
    assert_eq!(server.expect("CAP").await.params, ["REQ", "multi-prefix"]);
    server.send(":srv CAP * NAK :multi-prefix").await;
    assert_eq!(server.expect("CAP").await.params, ["END"]);
}

#[tokio::test]
async fn no_cap_support_nick_collision_and_local_echo() {
    let (client, mut events, mut server) = start(Config::new("test", 6667, false, "alice"));
    for cmd in ["CAP", "NICK", "USER"] {
        server.expect(cmd).await;
    }
    // The server ignores CAP entirely.
    server
        .send(":srv 433 * alice :Nickname is already in use")
        .await;
    assert_eq!(server.expect("NICK").await.params, ["alice_"]);
    server.send(":srv 001 alice_ :Welcome").await;
    next_event(
        &mut events,
        |e| matches!(e, Event::Registered { nick } if nick == "alice_"),
    )
    .await;

    // No echo-message, so the client reports our own message itself.
    client.privmsg("#test", "hi").unwrap();
    server.expect("PRIVMSG").await;
    let ev = next_event(
        &mut events,
        |e| matches!(e, Event::Message(m) if m.command == "PRIVMSG"),
    )
    .await;
    let Event::Message(m) = ev else {
        unreachable!()
    };
    assert_eq!(m.nick(), Some("alice_"));

    server.send(":alice_!a@h NICK :alice").await;
    next_event(
        &mut events,
        |e| matches!(e, Event::NickChanged { new, .. } if new == "alice"),
    )
    .await;
}

#[tokio::test]
async fn cap_new_and_del_after_registration() {
    let (_c, mut events, mut server) = start(Config::new("test", 6667, false, "alice"));
    for cmd in ["CAP", "NICK", "USER"] {
        server.expect(cmd).await;
    }
    server.send(":srv CAP * LS :cap-notify").await;
    server.expect("CAP").await;
    server.send(":srv CAP * ACK :cap-notify").await;
    server.expect("CAP").await; // END
    server.send(":srv 001 alice :Welcome").await;

    server.send(":srv CAP alice NEW :away-notify sasl").await;
    // sasl is never requested after registration.
    assert_eq!(server.expect("CAP").await.params, ["REQ", "away-notify"]);
    server.send(":srv CAP alice ACK :away-notify").await;
    next_event(
        &mut events,
        |e| matches!(e, Event::CapsEnabled(c) if c == &["away-notify"]),
    )
    .await;
    server.send(":srv CAP alice DEL :away-notify").await;
    next_event(
        &mut events,
        |e| matches!(e, Event::CapsDisabled(c) if c == &["away-notify"]),
    )
    .await;
}

#[tokio::test]
async fn sts_policy_on_plaintext_requests_upgrade() {
    let (_c, mut events, mut server) = start(Config::new("test", 6667, false, "alice"));
    for cmd in ["CAP", "NICK", "USER"] {
        server.expect(cmd).await;
    }
    server
        .send(":srv CAP * LS :sts=port=6697,duration=300 multi-prefix")
        .await;
    next_event(&mut events, |e| {
        matches!(e, Event::StsUpgrade { port: 6697 })
    })
    .await;
    next_event(&mut events, |e| {
        matches!(e, Event::Disconnected { error: None })
    })
    .await;
}

#[tokio::test]
async fn binds_a_bouncer_network_after_logging_in() {
    let mut config = Config::new("test", 6667, false, "alice");
    config.sasl = Some(Sasl {
        username: "alice".into(),
        password: "hunter2".into(),
    });
    config.bouncer_network = Some("42".into());
    let (_client, _events, mut server) = start(config);
    server.expect("CAP").await;
    server.expect("NICK").await;
    server.expect("USER").await;
    server
        .send(":srv CAP * LS :sasl=PLAIN soju.im/bouncer-networks soju.im/bouncer-networks-notify")
        .await;
    let req = server.expect("CAP").await;
    assert_eq!(
        req.params,
        [
            "REQ",
            "sasl soju.im/bouncer-networks soju.im/bouncer-networks-notify"
        ]
    );
    server
        .send(":srv CAP alice ACK :sasl soju.im/bouncer-networks soju.im/bouncer-networks-notify")
        .await;
    server.expect("AUTHENTICATE").await;
    server.send("AUTHENTICATE +").await;
    server.expect("AUTHENTICATE").await;
    server
        .send(":srv 903 alice :SASL authentication successful")
        .await;
    assert_eq!(server.expect("BOUNCER").await.params, ["BIND", "42"]);
    assert_eq!(server.expect("CAP").await.params, ["END"]);
}

#[tokio::test]
async fn no_bind_without_the_bouncer_cap() {
    let mut config = Config::new("test", 6667, false, "alice");
    config.bouncer_network = Some("42".into());
    let (_client, _events, mut server) = start(config);
    server.expect("CAP").await;
    server.expect("NICK").await;
    server.expect("USER").await;
    server.send(":srv CAP * LS :server-time").await;
    server.expect("CAP").await; // REQ server-time
    server.send(":srv CAP alice ACK :server-time").await;
    assert_eq!(server.expect("CAP").await.params, ["END"]);
}
