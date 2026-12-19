//! Integration tests against a real Ergo server.
//!
//! Start one with `scripts/ergo.sh`, then run:
//!
//!     cargo test -p chat-core --test ergo -- --ignored --test-threads=1
//!
//! Set `ERGO_ADDR` (default `127.0.0.1:6667`) to use another server.

use std::time::Duration;

use chat_core::{
    Core, CoreEvent, LineKind, NetworkForm, NetworkId, NetworkSettings, SERVER_BUFFER, Status,
};
use tokio::sync::broadcast::Receiver;

fn addr() -> (String, u16) {
    let addr = std::env::var("ERGO_ADDR").unwrap_or_else(|_| "127.0.0.1:6667".into());
    let (host, port) = addr.rsplit_once(':').expect("ERGO_ADDR must be host:port");
    (host.to_owned(), port.parse().expect("bad port"))
}

/// A unique suffix so test runs don't collide with each other.
fn unique() -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    format!("{:x}", t.as_millis() % 0xffffff)
}

async fn wait_for(
    events: &mut Receiver<CoreEvent>,
    what: &str,
    want: impl Fn(&CoreEvent) -> bool,
) -> CoreEvent {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let ev = tokio::time::timeout_at(deadline, events.recv())
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
            .expect("event stream closed");
        // A clean disconnect (error: None) is expected; a failure isn't.
        if let CoreEvent::Status {
            status: Status::Disconnected { error: Some(error) },
            ..
        } = &ev
        {
            panic!("disconnected while waiting for {what}: {error}");
        }
        if want(&ev) {
            return ev;
        }
    }
}

async fn connect(
    core: &Core,
    nick: &str,
    channels: &[&str],
    sasl: Option<(&str, &str)>,
) -> NetworkId {
    let (host, port) = addr();
    let mut settings = NetworkSettings::new(host, port, false, nick);
    settings.channels = channels.iter().map(|c| c.to_string()).collect();
    settings.sasl_username = sasl.map(|(u, _)| u.to_owned());
    let form = NetworkForm {
        settings,
        sasl_password: sasl.map(|(_, p)| p.to_owned()),
        server_password: None,
    };
    core.add_network(form).await.expect("add network").id
}

fn connected(id: NetworkId) -> impl Fn(&CoreEvent) -> bool {
    move |e| matches!(e, CoreEvent::Status { network, status: Status::Connected { .. } } if *network == id)
}

#[tokio::test]
#[ignore = "needs a local Ergo server (scripts/ergo.sh)"]
async fn two_clients_chat_and_history_is_searchable() {
    let id = unique();
    let chan = format!("#conformance-{id}");
    let core = Core::in_memory();
    let mut events = core.subscribe();

    let alice = connect(&core, &format!("alice{id}"), &[&chan], None).await;
    wait_for(&mut events, "caps", |e| {
        matches!(e, CoreEvent::Line(l) if l.network == alice && l.text.contains("Capabilities enabled")
            && ["server-time", "message-tags", "echo-message", "batch", "away-notify"].iter().all(|c| l.text.contains(c)))
    })
    .await;
    wait_for(
        &mut events,
        "alice joins",
        |e| matches!(e, CoreEvent::Joined { network, .. } if *network == alice),
    )
    .await;

    let bob = connect(&core, &format!("bob{id}"), &[&chan], None).await;
    wait_for(&mut events, "bob in user list", |e| {
        matches!(e, CoreEvent::Users { network, users, .. } if *network == alice && users.len() == 2)
    })
    .await;

    // Bob mentions Alice: Bob sees his own message, Alice gets a highlight.
    core.input(bob, &chan, &format!("hello alice{id}, searchable-{id}"))
        .unwrap();
    let ev = wait_for(
        &mut events,
        "highlight",
        |e| matches!(e, CoreEvent::Line(l) if l.network == alice && l.kind == LineKind::Message),
    )
    .await;
    let CoreEvent::Line(l) = ev else {
        unreachable!()
    };
    assert!(l.highlight && !l.own && l.msgid.is_some());

    // Away status shows up in Alice's user list (away-notify).
    core.input(bob, &chan, "/away lunch").unwrap();
    wait_for(&mut events, "bob away", |e| {
        matches!(e, CoreEvent::Users { network, users, .. } if *network == alice && users.iter().any(|u| u.away))
    })
    .await;

    // A long message is split to fit the line limit.
    let long = "word ".repeat(200);
    core.input(alice, &chan, &long).unwrap();
    let mut pieces = 0;
    while pieces < 2 {
        wait_for(
            &mut events,
            "split message",
            |e| matches!(e, CoreEvent::Line(l) if l.network == bob && l.text.starts_with("word")),
        )
        .await;
        pieces += 1;
    }

    // Private message opens a query buffer named after the sender.
    core.input(bob, SERVER_BUFFER, &format!("/msg alice{id} psst"))
        .unwrap();
    wait_for(&mut events, "private message", |e| {
        matches!(e, CoreEvent::Line(l) if l.network == alice && l.buffer == format!("bob{id}") && l.highlight)
    })
    .await;

    // History and search.
    let hits = core
        .search(&format!("searchable-{id}"), Some(alice), None, 10)
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].highlight);
    let backlog = core.backlog(alice, &chan, None, 100).await.unwrap();
    assert!(
        backlog
            .iter()
            .any(|m| m.text.contains(&format!("searchable-{id}")))
    );

    core.disconnect(alice, Some("bye")).unwrap();
    core.disconnect(bob, Some("bye")).unwrap();
}

#[tokio::test]
#[ignore = "needs a local Ergo server (scripts/ergo.sh)"]
async fn register_then_log_in_with_sasl() {
    let id = unique();
    let nick = format!("sasl{id}");
    let password = format!("pw-{id}-correct-horse");
    let core = Core::in_memory();
    let mut events = core.subscribe();

    // Register an account through NickServ.
    let first = connect(&core, &nick, &[], None).await;
    wait_for(&mut events, "registration", connected(first)).await;
    core.input(
        first,
        SERVER_BUFFER,
        &format!("/msg NickServ REGISTER {password}"),
    )
    .unwrap();
    wait_for(&mut events, "account created", |e| {
        matches!(e, CoreEvent::Line(l) if l.network == first && l.text.to_lowercase().contains("registered"))
    })
    .await;
    core.disconnect(first, None).unwrap();

    // Reconnect and log in with SASL PLAIN.
    let second = connect(&core, &format!("{nick}x"), &[], Some((&nick, &password))).await;
    wait_for(&mut events, "SASL success", |e| {
        matches!(e, CoreEvent::Line(l) if l.network == second && l.text.starts_with("Logged in as"))
    })
    .await;
    core.disconnect(second, None).unwrap();

    // A wrong password fails but still registers the connection.
    let third = connect(&core, &format!("{nick}y"), &[], Some((&nick, "wrong"))).await;
    wait_for(&mut events, "SASL failure", |e| {
        matches!(e, CoreEvent::Line(l) if l.network == third && l.text.starts_with("SASL login failed"))
    })
    .await;
    wait_for(&mut events, "registered anyway", connected(third)).await;
    core.disconnect(third, None).unwrap();
}

#[tokio::test]
#[ignore = "needs a local Ergo server (scripts/ergo.sh)"]
async fn joined_channels_are_remembered() {
    let id = unique();
    let chan = format!("#remember-{id}");
    let core = Core::in_memory();
    let mut events = core.subscribe();
    let net = connect(&core, &format!("mem{id}"), &[], None).await;
    wait_for(&mut events, "connected", connected(net)).await;

    core.input(net, SERVER_BUFFER, &format!("/join {chan}"))
        .unwrap();
    wait_for(&mut events, "joined", |e| {
        matches!(e, CoreEvent::Joined { .. })
    })
    .await;
    let snap = core.snapshot().await.unwrap();
    assert!(snap.networks[0].info.settings.channels.contains(&chan));

    core.input(net, &chan, "/part").unwrap();
    wait_for(&mut events, "parted", |e| {
        matches!(e, CoreEvent::Parted { .. })
    })
    .await;
    let snap = core.snapshot().await.unwrap();
    assert!(snap.networks[0].info.settings.channels.is_empty());
    core.disconnect(net, None).unwrap();
}
