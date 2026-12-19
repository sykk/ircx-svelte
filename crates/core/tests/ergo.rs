//! Integration tests against a real Ergo server.
//!
//! Start one with `scripts/ergo.sh`, then run:
//!
//!     cargo test -p chat-core --test ergo -- --ignored --test-threads=1
//!
//! Set `ERGO_ADDR` (default `127.0.0.1:6667`) and `ERGO_TLS_ADDR` (default
//! `127.0.0.1:6697`, a self-signed certificate) to use another server.

use std::time::Duration;

use chat_core::{
    Core, CoreEvent, LineKind, NetworkForm, NetworkId, NetworkSettings, SERVER_BUFFER, Status,
    TypingState,
};
use tokio::sync::broadcast::Receiver;

mod common;
use common::*;

#[path = "../../plugins/tests/common/mod.rs"]
mod guest;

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

    // A message longer than one IRC line still arrives whole: split to fit
    // and joined again with draft/multiline (Ergo has it).
    let long = "word ".repeat(200);
    core.input(alice, &chan, &long).unwrap();
    let got = wait_for(
        &mut events,
        "long message",
        |e| matches!(e, CoreEvent::Line(l) if l.network == bob && l.text.starts_with("word")),
    )
    .await;
    assert!(
        matches!(got, CoreEvent::Line(l) if l.text == long),
        "exactly as typed"
    );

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
        matches!(e, CoreEvent::Line(l) if l.network == first && l.text.contains("Account created"))
    })
    .await;
    core.disconnect(first, None).unwrap();

    // Reconnect and log in with SASL PLAIN.
    let second = connect(&core, &format!("{nick}x"), &[], Some((&nick, &password))).await;
    // Ergo offers SCRAM-SHA-256, so that's what we use (the password never crosses the wire).
    wait_for(&mut events, "SASL success", |e| {
        matches!(e, CoreEvent::Line(l) if l.network == second && l.text.starts_with("Logged in as") && l.text.ends_with("(SCRAM-SHA-256)"))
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

fn tls_addr() -> (String, u16) {
    let addr = std::env::var("ERGO_TLS_ADDR").unwrap_or_else(|_| "127.0.0.1:6697".into());
    let (host, port) = addr
        .rsplit_once(':')
        .expect("ERGO_TLS_ADDR must be host:port");
    (host.to_owned(), port.parse().expect("bad port"))
}

/// Connects to Ergo's TLS port with normal verification, which rejects its
/// self-signed certificate; returns the fingerprint the core reports.
async fn untrusted_fingerprint(
    core: &Core,
    events: &mut Receiver<CoreEvent>,
    net: NetworkId,
) -> String {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let _ = net;
    loop {
        match tokio::time::timeout_at(deadline, events.recv())
            .await
            .expect("timed out")
            .unwrap()
        {
            CoreEvent::UntrustedCertificate {
                network,
                fingerprint,
                reason,
            } if network == net => {
                assert!(!reason.is_empty());
                assert_eq!(fingerprint.len(), 64);
                let snap = core.snapshot().await.unwrap();
                let n = snap.networks.iter().find(|n| n.info.id == net).unwrap();
                assert!(
                    matches!(n.status, Status::Disconnected { .. }),
                    "stops instead of retrying"
                );
                return fingerprint;
            }
            CoreEvent::Status {
                network,
                status: Status::Connected { .. },
            } if network == net => {
                panic!("connected without trusting the self-signed certificate")
            }
            _ => {}
        }
    }
}

#[tokio::test]
#[ignore = "needs a local Ergo server (scripts/ergo.sh)"]
async fn self_signed_certificate_can_be_pinned() {
    let core = Core::in_memory();
    let mut events = core.subscribe();
    let (host, port) = tls_addr();
    let settings = NetworkSettings::new(host, port, true, format!("pin{}", unique()));
    let net = core
        .add_network(NetworkForm {
            settings,
            sasl_password: None,
            server_password: None,
        })
        .await
        .unwrap()
        .id;

    let fingerprint = untrusted_fingerprint(&core, &mut events, net).await;
    core.trust_certificate(net, &fingerprint).await.unwrap();
    wait_for(&mut events, "connected after pinning", connected(net)).await;
    let snap = core.snapshot().await.unwrap();
    assert_eq!(
        snap.networks[0].info.settings.tls_pin.as_deref(),
        Some(fingerprint.as_str())
    );
    core.disconnect(net, None).unwrap();

    // A different pin is rejected again.
    assert!(
        core.trust_certificate(net, "not a fingerprint")
            .await
            .is_err()
    );
}

#[tokio::test]
#[ignore = "needs a local Ergo server (scripts/ergo.sh)"]
async fn client_certificate_logs_in_with_sasl_external() {
    let id = unique();
    let nick = format!("cert{id}");
    let password = format!("pw-{id}-battery-staple");

    // A fresh self-signed client certificate in one PEM file.
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = rcgen::CertificateParams::new(vec![nick.clone()])
        .unwrap()
        .self_signed(&key)
        .unwrap();
    let pem_path = std::env::temp_dir().join(format!("ircx-test-{id}.pem"));
    std::fs::write(&pem_path, format!("{}{}", cert.pem(), key.serialize_pem())).unwrap();

    let core = Core::in_memory();
    let mut events = core.subscribe();
    let (host, port) = tls_addr();

    // Learn the server's certificate so later connections can pin it.
    let mut settings = NetworkSettings::new(host.clone(), port, true, nick.clone());
    settings.client_cert = Some(pem_path.display().to_string());
    let probe = core
        .add_network(NetworkForm {
            settings: settings.clone(),
            sasl_password: None,
            server_password: None,
        })
        .await
        .unwrap()
        .id;
    let fingerprint = untrusted_fingerprint(&core, &mut events, probe).await;
    core.trust_certificate(probe, &fingerprint).await.unwrap();
    wait_for(
        &mut events,
        "connected with a client certificate",
        connected(probe),
    )
    .await;

    // Register an account and attach the certificate to it.
    core.input(
        probe,
        SERVER_BUFFER,
        &format!("/msg NickServ REGISTER {password}"),
    )
    .unwrap();
    wait_for(&mut events, "account created", |e| {
        matches!(e, CoreEvent::Line(l) if l.network == probe && l.text.contains("Account created"))
    })
    .await;
    core.input(probe, SERVER_BUFFER, "/msg NickServ CERT ADD")
        .unwrap();
    wait_for(&mut events, "certificate added", |e| {
        matches!(e, CoreEvent::Line(l) if l.network == probe && l.text.to_lowercase().contains("certificate fingerprint"))
    })
    .await;
    core.remove_network(probe).await.unwrap();

    // A new connection with only the certificate logs in with EXTERNAL.
    settings.nick = format!("{nick}x");
    settings.tls_pin = Some(fingerprint);
    settings.sasl_username = None;
    let net = core
        .add_network(NetworkForm {
            settings,
            sasl_password: None,
            server_password: None,
        })
        .await
        .unwrap()
        .id;
    wait_for(&mut events, "SASL EXTERNAL", |e| {
        matches!(e, CoreEvent::Line(l) if l.network == net && l.text == format!("Logged in as {nick} (EXTERNAL)"))
    })
    .await;
    core.disconnect(net, None).unwrap();
    let _ = std::fs::remove_file(pem_path);
}

#[tokio::test]
#[ignore = "needs a local Ergo server (scripts/ergo.sh)"]
async fn monitor_and_highlight_words() {
    let id = unique();
    let chan = format!("#hl-{id}");
    let friend = format!("fr{id}");
    let core = Core::in_memory();
    let mut events = core.subscribe();

    // "me" watches the friend and highlights on "pineapple".
    let (host, port) = addr();
    let mut settings = NetworkSettings::new(host, port, false, format!("me{id}"));
    settings.channels = vec![chan.clone()];
    settings.monitor = vec![friend.clone()];
    core.set_app_settings(chat_core::AppSettings {
        highlight_words: vec!["pineapple".into()],
        hushed_nicks: vec!["nobody-hushed".into()],
        ..Default::default()
    })
    .unwrap();
    let me = core
        .add_network(NetworkForm {
            settings,
            sasl_password: None,
            server_password: None,
        })
        .await
        .unwrap()
        .id;
    wait_for(
        &mut events,
        "me joined",
        |e| matches!(e, CoreEvent::Joined { network, .. } if *network == me),
    )
    .await;

    let them = connect(&core, &friend, &[&chan], None).await;
    // Two connections' events: the friend's join and our presence notice
    // can arrive in either order.
    let (mut online, mut joined) = (false, false);
    while !(online && joined) {
        match wait_for(&mut events, "friend online and joined", |e| {
            matches!(e, CoreEvent::Presence { network, nick, online: true } if *network == me && nick.eq_ignore_ascii_case(&friend))
                || matches!(e, CoreEvent::Joined { network, .. } if *network == them)
        })
        .await
        {
            CoreEvent::Presence { .. } => online = true,
            _ => joined = true,
        }
    }
    assert_eq!(
        core.snapshot().await.unwrap().networks[0].online,
        std::slice::from_ref(&friend)
    );

    core.input(them, &chan, "pineapples are fine").unwrap();
    core.input(them, &chan, "but I like Pineapple!").unwrap();
    let first = wait_for(
        &mut events,
        "first message",
        |e| matches!(e, CoreEvent::Line(l) if l.network == me && l.text == "pineapples are fine"),
    )
    .await;
    let second = wait_for(
        &mut events,
        "second message",
        |e| matches!(e, CoreEvent::Line(l) if l.network == me && l.text == "but I like Pineapple!"),
    )
    .await;
    let hl = |e: &CoreEvent| matches!(e, CoreEvent::Line(l) if l.highlight);
    assert!(!hl(&first), "\"pineapples\" isn't the word");
    assert!(hl(&second));

    // A hushed nick never highlights, though the line still arrives.
    let mut app = core.app_settings();
    app.hushed_nicks = vec![friend.clone()];
    core.set_app_settings(app).unwrap();
    core.input(them, &chan, &format!("pineapple for me{id}"))
        .unwrap();
    let hushed = wait_for(&mut events, "hushed message", |e| {
        matches!(e, CoreEvent::Line(l) if l.network == me && l.text.starts_with("pineapple for"))
    })
    .await;
    assert!(
        !hl(&hushed),
        "hushed nicks don't highlight, even when they name you"
    );

    // /monitor -nick stops watching; going offline is reported while watched.
    core.disconnect(them, None).unwrap();
    wait_for(
        &mut events,
        "friend offline",
        |e| matches!(e, CoreEvent::Presence { network, online: false, .. } if *network == me),
    )
    .await;
    core.input(me, SERVER_BUFFER, &format!("/monitor -{friend}"))
        .unwrap();
    assert!(
        core.snapshot().await.unwrap().networks[0]
            .info
            .settings
            .monitor
            .is_empty()
    );
    core.disconnect(me, None).unwrap();
}

#[tokio::test]
#[ignore = "needs a local Ergo server (scripts/ergo.sh)"]
async fn missed_messages_arrive_as_history() {
    let id = unique();
    let chan = format!("#hist-{id}");
    let core = Core::in_memory();
    let mut events = core.subscribe();
    let is_line = |net: NetworkId, text: String| move |e: &CoreEvent| matches!(e, CoreEvent::Line(l) if l.network == net && l.text == text);

    let me = connect(&core, &format!("hme{id}"), &[&chan], None).await;
    wait_for(
        &mut events,
        "me joined",
        |e| matches!(e, CoreEvent::Joined { network, .. } if *network == me),
    )
    .await;
    let them = connect(&core, &format!("hthem{id}"), &[&chan], None).await;
    wait_for(
        &mut events,
        "them joined",
        |e| matches!(e, CoreEvent::Joined { network, .. } if *network == them),
    )
    .await;

    // Seen live before going away.
    core.input(them, &chan, "before you left").unwrap();
    let live = wait_for(
        &mut events,
        "live line",
        is_line(me, "before you left".into()),
    )
    .await;
    assert!(matches!(live, CoreEvent::Line(l) if !l.history));

    core.disconnect(me, None).unwrap();
    wait_for(&mut events, "me disconnected", |e| {
        matches!(e, CoreEvent::Status { network, status: Status::Disconnected { .. } } if *network == me)
    })
    .await;
    for i in 1..=3 {
        core.input(them, &chan, &format!("while you were away {i}, hme{id}"))
            .unwrap();
        wait_for(
            &mut events,
            "own echo",
            is_line(them, format!("while you were away {i}, hme{id}")),
        )
        .await;
    }

    // Reconnecting fetches exactly what was missed, in order, marked as history.
    core.connect(me).unwrap();
    let mut got = Vec::new();
    while got.len() < 3 {
        if let CoreEvent::Line(l) = wait_for(&mut events, "history", |e| {
            matches!(e, CoreEvent::Line(l) if l.network == me && l.buffer == chan && l.kind == LineKind::Message)
        })
        .await
        {
            assert_ne!(l.text, "before you left", "a line already seen isn't fetched again");
            assert!(l.history, "missed lines are marked as history: {}", l.text);
            assert!(l.highlight, "a missed mention still counts");
            got.push(l.text);
        }
    }
    assert_eq!(
        got,
        (1..=3)
            .map(|i| format!("while you were away {i}, hme{id}"))
            .collect::<Vec<_>>()
    );

    // Someone joining a channel for the first time sees what was said before.
    let late = connect(&core, &format!("hlate{id}"), &[&chan], None).await;
    let first = wait_for(
        &mut events,
        "latest history for a new member",
        |e| matches!(e, CoreEvent::Line(l) if l.network == late && l.history),
    )
    .await;
    assert!(
        matches!(&first, CoreEvent::Line(l) if l.buffer == chan && l.nick.as_deref() != Some("HistServ")),
        "joins come as events (dropped), not HistServ messages: {first:?}"
    );
    for n in [me, them, late] {
        core.disconnect(n, None).unwrap();
    }
}

#[tokio::test]
#[ignore = "needs a local Ergo server (scripts/ergo.sh)"]
async fn read_markers_sync_between_clients_of_one_account() {
    let id = unique();
    let nick = format!("rm{id}");
    let password = format!("pw-{id}-read-markers");
    let chan = format!("#rm-{id}");
    let core = Core::in_memory();
    let mut events = core.subscribe();

    // Two clients logged in to one account (Ergo attaches both to one nick).
    let a = connect(&core, &nick, &[&chan], None).await;
    wait_for(
        &mut events,
        "a joined",
        |e| matches!(e, CoreEvent::Joined { network, .. } if *network == a),
    )
    .await;
    core.input(
        a,
        SERVER_BUFFER,
        &format!("/msg NickServ REGISTER {password}"),
    )
    .unwrap();
    wait_for(
        &mut events,
        "account created",
        |e| matches!(e, CoreEvent::Line(l) if l.network == a && l.text.contains("Account created")),
    )
    .await;
    let b = connect(&core, &format!("{nick}b"), &[], Some((&nick, &password))).await;
    wait_for(&mut events, "b in the channel", |e| matches!(e, CoreEvent::Joined { network, channel } if *network == b && *channel == chan)).await;

    // Someone talks; both clients see it.
    let other = connect(&core, &format!("rmo{id}"), &[&chan], None).await;
    wait_for(
        &mut events,
        "other joined",
        |e| matches!(e, CoreEvent::Joined { network, .. } if *network == other),
    )
    .await;
    core.input(other, &chan, "read me").unwrap();
    let line_time = match wait_for(
        &mut events,
        "a sees it",
        |e| matches!(e, CoreEvent::Line(l) if l.network == a && l.text == "read me"),
    )
    .await
    {
        CoreEvent::Line(l) => l.time,
        _ => unreachable!(),
    };

    // Reading on one client marks it read on the other.
    core.mark_read(a, &chan, line_time).unwrap();
    let synced = wait_for(&mut events, "marker on b", |e| {
        matches!(e, CoreEvent::ReadMarker { network, buffer, .. } if *network == b && buffer.eq_ignore_ascii_case(&chan))
    })
    .await;
    assert!(matches!(synced, CoreEvent::ReadMarker { time, .. } if time == line_time));
    let snap = core.snapshot().await.unwrap();
    let on_b = snap
        .buffers
        .iter()
        .find(|x| x.network == b.0 && x.key == chan.to_lowercase())
        .unwrap();
    assert_eq!(on_b.read_time, Some(line_time));

    // A client that was away picks up the newer marker when it comes back.
    core.disconnect(b, None).unwrap();
    wait_for(&mut events, "b disconnected", |e| {
        matches!(e, CoreEvent::Status { network, status: Status::Disconnected { .. } } if *network == b)
    })
    .await;
    core.input(other, &chan, "read me too").unwrap();
    let later = match wait_for(
        &mut events,
        "a sees the next one",
        |e| matches!(e, CoreEvent::Line(l) if l.network == a && l.text == "read me too"),
    )
    .await
    {
        CoreEvent::Line(l) => l.time,
        _ => unreachable!(),
    };
    core.mark_read(a, &chan, later).unwrap();
    core.connect(b).unwrap();
    wait_for(&mut events, "b catches up", |e| {
        matches!(e, CoreEvent::ReadMarker { network, time, .. } if *network == b && *time == later)
    })
    .await;
    for n in [a, b, other] {
        core.disconnect(n, None).unwrap();
    }
}

#[tokio::test]
#[ignore = "needs a local Ergo server (scripts/ergo.sh)"]
async fn replies_and_reactions() {
    let id = unique();
    let chan = format!("#rr-{id}");
    let core = Core::in_memory();
    let mut events = core.subscribe();

    let a = connect(&core, &format!("rra{id}"), &[&chan], None).await;
    wait_for(
        &mut events,
        "a joined",
        |e| matches!(e, CoreEvent::Joined { network, .. } if *network == a),
    )
    .await;
    let b = connect(&core, &format!("rrb{id}"), &[&chan], None).await;
    wait_for(
        &mut events,
        "b joined",
        |e| matches!(e, CoreEvent::Joined { network, .. } if *network == b),
    )
    .await;
    // Ergo allows client tags: both sides can reply and react.
    let snap = core.snapshot().await.unwrap();
    assert!(
        snap.networks.iter().all(|n| n.replies && n.reactions),
        "features: {:?}",
        snap.networks
            .iter()
            .map(|n| (n.replies, n.reactions))
            .collect::<Vec<_>>()
    );

    core.input(a, &chan, "lunch?").unwrap();
    let parent = match wait_for(
        &mut events,
        "b sees the question",
        |e| matches!(e, CoreEvent::Line(l) if l.network == b && l.text == "lunch?"),
    )
    .await
    {
        CoreEvent::Line(l) => l.msgid.expect("Ergo gives messages a msgid"),
        _ => unreachable!(),
    };

    // A reply carries the parent's msgid, on both sides.
    core.input_reply(b, &chan, "yes!", Some(&parent)).unwrap();
    let is_reply = |net: NetworkId| move |e: &CoreEvent| matches!(e, CoreEvent::Line(l) if l.network == net && l.text == "yes!");
    for got in wait_all(
        &mut events,
        "the reply on both sides",
        &[&is_reply(a), &is_reply(b)],
    )
    .await
    {
        assert!(
            matches!(got, CoreEvent::Line(l) if l.reply_to.as_deref() == Some(parent.as_str()))
        );
    }
    // A command never replies.
    core.input_reply(b, &chan, "/me nods", Some(&parent))
        .unwrap();
    let me_line = wait_for(
        &mut events,
        "action",
        |e| matches!(e, CoreEvent::Line(l) if l.network == a && l.text == "nods"),
    )
    .await;
    assert!(
        matches!(me_line, CoreEvent::Line(l) if l.reply_to.as_deref() == Some(parent.as_str())),
        "/me is a message, so it can reply"
    );

    // Reactions arrive, are stored, and can be taken back.
    core.react(b, &chan, &parent, "🍕", false).unwrap();
    core.react(a, &chan, &parent, "👍", false).unwrap();
    let reacted = |net: NetworkId, by: &'static str| move |e: &CoreEvent| matches!(e, CoreEvent::Reaction { network, nick, .. } if *network == net && nick.starts_with(by));
    for got in wait_all(
        &mut events,
        "reactions",
        &[&reacted(a, "rrb"), &reacted(b, "rra")],
    )
    .await
    {
        assert!(
            matches!(got, CoreEvent::Reaction { msgid, remove: false, own: false, .. } if msgid == parent)
        );
    }
    core.react(b, &chan, &parent, "🍕", true).unwrap();
    let unreacted = |net: NetworkId, own_echo: bool| move |e: &CoreEvent| matches!(e, CoreEvent::Reaction { network, remove: true, own, .. } if *network == net && *own == own_echo);
    // Both stores settle: a hears it, b gets its own echo.
    wait_all(
        &mut events,
        "unreact",
        &[&unreacted(a, false), &unreacted(b, true)],
    )
    .await;

    let backlog = core.backlog(a, &chan, None, 50).await.unwrap();
    let question = backlog
        .iter()
        .find(|m| m.msgid.as_deref() == Some(parent.as_str()))
        .unwrap();
    let got: Vec<_> = question
        .reactions
        .iter()
        .map(|r| r.emoji.as_str())
        .collect();
    assert_eq!(got, ["👍"], "the pizza was taken back");
    let answer = backlog.iter().find(|m| m.text == "yes!").unwrap();
    assert_eq!(answer.reply_to.as_deref(), Some(parent.as_str()));
    for n in [a, b] {
        core.disconnect(n, None).unwrap();
    }
}

#[tokio::test]
#[ignore = "needs a local Ergo server (scripts/ergo.sh)"]
async fn typing_notifications() {
    let id = unique();
    let chan = format!("#ty-{id}");
    let core = Core::in_memory();
    let mut events = core.subscribe();

    let a = connect(&core, &format!("tya{id}"), &[&chan], None).await;
    wait_for(
        &mut events,
        "a joined",
        |e| matches!(e, CoreEvent::Joined { network, .. } if *network == a),
    )
    .await;
    let b = connect(&core, &format!("tyb{id}"), &[&chan], None).await;
    wait_for(
        &mut events,
        "b joined",
        |e| matches!(e, CoreEvent::Joined { network, .. } if *network == b),
    )
    .await;
    assert!(
        core.snapshot()
            .await
            .unwrap()
            .networks
            .iter()
            .all(|n| n.typing)
    );

    let typing_on_b = |want: TypingState| {
        let chan = chan.clone();
        move |e: &CoreEvent| {
            matches!(e, CoreEvent::Typing { network, state, nick, buffer }
                if *network == b && *state == want && nick.starts_with("tya") && buffer.eq_ignore_ascii_case(&chan))
        }
    };
    core.typing(a, &chan, TypingState::Active).unwrap();
    wait_for(
        &mut events,
        "b sees a typing",
        typing_on_b(TypingState::Active),
    )
    .await;
    core.typing(a, &chan, TypingState::Done).unwrap();
    wait_for(&mut events, "b sees a stop", typing_on_b(TypingState::Done)).await;

    // In a private chat, it shows in the conversation with the typist.
    let b_nick = format!("tyb{id}");
    core.typing(a, &b_nick, TypingState::Paused).unwrap();
    wait_for(&mut events, "private typing", |e| {
        matches!(e, CoreEvent::Typing { network, buffer, state: TypingState::Paused, .. } if *network == b && buffer.starts_with("tya"))
    })
    .await;

    // With the setting off, nothing is sent: the next thing b gets from a
    // is the message itself.
    core.set_app_settings(chat_core::AppSettings {
        send_typing: false,
        ..core.app_settings()
    })
    .unwrap();
    core.typing(a, &chan, TypingState::Active).unwrap();
    core.input(a, &chan, "no peeking").unwrap();
    let next = wait_for(&mut events, "b gets the message", |e| {
        matches!(e, CoreEvent::Typing { network, .. } if *network == b)
            || matches!(e, CoreEvent::Line(l) if l.network == b && l.text == "no peeking")
    })
    .await;
    assert!(
        matches!(next, CoreEvent::Line(_)),
        "typing was sent with the setting off: {next:?}"
    );
    for n in [a, b] {
        core.disconnect(n, None).unwrap();
    }
}

#[tokio::test]
#[ignore = "needs a local Ergo server with message deletion on (scripts/ergo.sh)"]
async fn deleting_messages() {
    let id = unique();
    let chan = format!("#del-{id}");
    let core = Core::in_memory();
    let mut events = core.subscribe();

    // a creates the channel (and operates it); b is a regular member.
    let a = connect(&core, &format!("dla{id}"), &[&chan], None).await;
    wait_for(
        &mut events,
        "a joined",
        |e| matches!(e, CoreEvent::Joined { network, .. } if *network == a),
    )
    .await;
    let b = connect(&core, &format!("dlb{id}"), &[&chan], None).await;
    wait_for(
        &mut events,
        "b joined",
        |e| matches!(e, CoreEvent::Joined { network, .. } if *network == b),
    )
    .await;
    assert!(
        core.snapshot()
            .await
            .unwrap()
            .networks
            .iter()
            .all(|n| n.redaction),
        "Ergo must allow deletion: run scripts/ergo.sh"
    );

    core.input(a, &chan, "the secret word is marmalade")
        .unwrap();
    let msgid = match wait_for(
        &mut events,
        "b sees it",
        |e| matches!(e, CoreEvent::Line(l) if l.network == b && l.text.contains("marmalade")),
    )
    .await
    {
        CoreEvent::Line(l) => l.msgid.unwrap(),
        _ => unreachable!(),
    };

    // b can't delete a's message.
    core.redact(b, &chan, &msgid, None).unwrap();
    let refused = wait_for(
        &mut events,
        "refusal",
        |e| matches!(e, CoreEvent::RedactFailed { network, .. } if *network == b),
    )
    .await;
    assert!(
        matches!(refused, CoreEvent::RedactFailed { msgid: m, buffer, .. } if m == msgid && buffer.eq_ignore_ascii_case(&chan))
    );

    // a can: both sides hear it, and it's gone from b's store and search.
    core.redact(a, &chan, &msgid, Some("oops")).unwrap();
    let deleted = |net: NetworkId| {
        let msgid = msgid.clone();
        move |e: &CoreEvent| matches!(e, CoreEvent::Redacted { network, msgid: m, .. } if *network == net && *m == msgid)
    };
    let got = wait_all(
        &mut events,
        "deletion on both sides",
        &[&deleted(a), &deleted(b)],
    )
    .await;
    assert!(
        matches!(&got[1], CoreEvent::Redacted { by, reason, .. } if by.starts_with("dla") && reason.as_deref() == Some("oops"))
    );

    let backlog = core.backlog(b, &chan, None, 50).await.unwrap();
    let gone = backlog
        .iter()
        .find(|m| m.msgid.as_deref() == Some(msgid.as_str()))
        .unwrap();
    assert!(gone.redacted && gone.text.is_empty());
    assert!(
        core.search("marmalade", None, None, 10)
            .await
            .unwrap()
            .is_empty()
    );
    for n in [a, b] {
        core.disconnect(n, None).unwrap();
    }
}

#[tokio::test]
#[ignore = "needs a local Ergo server (scripts/ergo.sh)"]
async fn multiline_messages_arrive_whole() {
    let id = unique();
    let chan = format!("#ml-{id}");
    let core = Core::in_memory();
    let mut events = core.subscribe();

    let a = connect(&core, &format!("mla{id}"), &[&chan], None).await;
    wait_for(
        &mut events,
        "a joined",
        |e| matches!(e, CoreEvent::Joined { network, .. } if *network == a),
    )
    .await;
    let b = connect(&core, &format!("mlb{id}"), &[&chan], None).await;
    wait_for(
        &mut events,
        "b joined",
        |e| matches!(e, CoreEvent::Joined { network, .. } if *network == b),
    )
    .await;
    let snap = core.snapshot().await.unwrap();
    assert!(
        snap.networks.iter().all(|n| n.multiline.is_some()),
        "Ergo offers draft/multiline"
    );

    // Three lines (one blank) and a line longer than one IRC message.
    let long: String = (0..200)
        .map(|i| format!("word{i} "))
        .collect::<String>()
        .trim_end()
        .to_owned();
    assert!(long.len() > 512);
    let text = format!("first line\n\nthird line\n{long}");
    core.input(a, &chan, &text).unwrap();

    let whole = |net: NetworkId| move |e: &CoreEvent| matches!(e, CoreEvent::Line(l) if l.network == net && l.text.starts_with("first line"));
    let got = wait_all(
        &mut events,
        "the message on both sides",
        &[&whole(a), &whole(b)],
    )
    .await;
    for ev in &got {
        let CoreEvent::Line(l) = ev else {
            unreachable!()
        };
        assert_eq!(l.text, text, "arrives as one message, exactly");
        assert!(l.msgid.is_some());
    }

    // Stored once, whole; nothing else arrived in pieces.
    core.input(a, &chan, "after").unwrap();
    wait_for(
        &mut events,
        "next message",
        |e| matches!(e, CoreEvent::Line(l) if l.network == b && l.text == "after"),
    )
    .await;
    let backlog = core.backlog(b, &chan, None, 50).await.unwrap();
    let chat: Vec<_> = backlog
        .iter()
        .filter(|m| m.kind == "message")
        .map(|m| m.text.as_str())
        .collect();
    assert_eq!(chat, [text.as_str(), "after"]);

    // A reply that spans lines keeps its link.
    let parent = got.iter().find_map(|e| match e {
        CoreEvent::Line(l) if l.network == b => l.msgid.clone(),
        _ => None,
    });
    core.input_reply(b, &chan, "two\nlines", parent.as_deref())
        .unwrap();
    let reply = wait_for(
        &mut events,
        "multiline reply",
        |e| matches!(e, CoreEvent::Line(l) if l.network == a && l.text == "two\nlines"),
    )
    .await;
    assert!(matches!(reply, CoreEvent::Line(l) if l.reply_to == parent));
    for n in [a, b] {
        core.disconnect(n, None).unwrap();
    }
}

#[tokio::test]
#[ignore = "needs a local Ergo server without fakelag (scripts/ergo.sh)"]
async fn older_history_is_fetched_when_scrolling_back() {
    let id = unique();
    let chan = format!("#older-{id}");

    // Bob says 60 things before Alice ever joins.
    let bob_core = Core::in_memory();
    let mut bob_events = bob_core.subscribe();
    let bob = connect(&bob_core, &format!("obob{id}"), &[&chan], None).await;
    wait_for(
        &mut bob_events,
        "bob joined",
        |e| matches!(e, CoreEvent::Joined { network, .. } if *network == bob),
    )
    .await;
    for i in 1..=60 {
        bob_core.input(bob, &chan, &format!("old {i}")).unwrap();
    }
    wait_for(
        &mut bob_events,
        "the last one",
        |e| matches!(e, CoreEvent::Line(l) if l.text == "old 60"),
    )
    .await;

    // Joining fetches only the latest 50 (counting events such as our own
    // join): not all 60.
    let core = Core::in_memory();
    let mut events = core.subscribe();
    let alice = connect(&core, &format!("oalice{id}"), &[&chan], None).await;
    let mut oldest: Option<chat_core::Line> = None;
    loop {
        let ev = wait_for(
            &mut events,
            "the latest history",
            |e| matches!(e, CoreEvent::Line(l) if l.network == alice && l.text.starts_with("old ")),
        )
        .await;
        let CoreEvent::Line(l) = ev else {
            unreachable!()
        };
        assert!(l.history && l.msgid.is_some());
        let done = l.text == "old 60";
        if oldest.is_none() {
            oldest = Some(l);
        }
        if done {
            break;
        }
    }
    let oldest = oldest.unwrap();
    let first: usize = oldest.text["old ".len()..].parse().unwrap();
    assert!(first > 1, "joining shouldn't fetch everything");

    // Scrolling back: the ones before it, then the end.
    assert!(
        core.fetch_older(
            alice,
            &chan,
            oldest.msgid.as_deref(),
            Some(oldest.time),
            100
        )
        .unwrap()
    );
    let mut got = Vec::new();
    let (count, more) = loop {
        match wait_for(&mut events, "older messages", |e| {
            matches!(e, CoreEvent::Line(l) if l.network == alice && l.buffer == chan)
                || matches!(e, CoreEvent::OlderHistory { network, .. } if *network == alice)
        })
        .await
        {
            CoreEvent::Line(l) => {
                assert!(l.history, "older lines are history: {}", l.text);
                got.push(l.text);
            }
            CoreEvent::OlderHistory {
                buffer,
                count,
                more,
                ..
            } => {
                assert_eq!(buffer.to_lowercase(), chan.to_lowercase());
                break (count, more);
            }
            _ => unreachable!(),
        }
    };
    let older: Vec<String> = got.into_iter().filter(|t| t.starts_with("old ")).collect();
    let want: Vec<String> = (1..first).map(|i| format!("old {i}")).collect();
    assert_eq!(older, want, "the ones before, oldest first");
    assert!(
        count >= want.len() && !more,
        "fewer than asked: the end ({count}, {more})"
    );

    // They're stored like any other history.
    let stored = core.backlog(alice, &chan, None, 200).await.unwrap();
    let texts: Vec<&str> = stored
        .iter()
        .map(|m| m.text.as_str())
        .filter(|t| t.starts_with("old "))
        .collect();
    // (Sent in one burst, many share a millisecond, so their stored order
    // can't be checked.)
    let mut texts = texts;
    texts.sort();
    texts.dedup();
    assert_eq!(texts.len(), 60, "each stored once");

    // Asking twice at once sends one request.
    let first = stored.iter().find(|m| m.text == "old 1").unwrap();
    assert!(
        core.fetch_older(alice, &chan, first.msgid.as_deref(), Some(first.time), 100)
            .unwrap()
    );
    assert!(
        core.fetch_older(alice, &chan, first.msgid.as_deref(), Some(first.time), 100)
            .unwrap()
    );
    let end = wait_for(
        &mut events,
        "the end",
        |e| matches!(e, CoreEvent::OlderHistory { network, .. } if *network == alice),
    )
    .await;
    assert!(matches!(end, CoreEvent::OlderHistory { more: false, .. }));
    let again = tokio::time::timeout(std::time::Duration::from_millis(500), async {
        loop {
            if let Ok(CoreEvent::OlderHistory { .. }) = events.recv().await {
                break;
            }
        }
    })
    .await;
    assert!(again.is_err(), "a second answer means a second request");

    // The server buffer has no history to fetch.
    assert!(
        !core
            .fetch_older(alice, SERVER_BUFFER, None, None, 100)
            .unwrap()
    );

    core.shutdown().await;
    bob_core.shutdown().await;
}

#[tokio::test]
#[ignore = "needs a local Ergo server (scripts/ergo.sh)"]
async fn a_plugin_answers_in_a_channel() {
    let id = unique();
    let chan = format!("#plugins-{id}");
    let dir = tempfile::tempdir().unwrap();
    guest::install(
        dir.path(),
        "test",
        &guest::manifest(&["messages:read", "messages:send"]),
    );
    let core = Core::with_plugins(
        chat_store::Store::in_memory().unwrap(),
        std::sync::Arc::new(chat_core::secrets::MemorySecrets::default()),
        Some(dir.path().to_owned()),
    )
    .unwrap();
    core.set_plugin("test", true).unwrap();
    let mut events = core.subscribe();

    let alice = connect(&core, &format!("alice{id}"), &[&chan], None).await;
    let bob = connect(&core, &format!("bob{id}"), &[&chan], None).await;
    wait_for(&mut events, "both in the channel", |e| {
        matches!(e, CoreEvent::Users { network, users, .. } if *network == alice && users.len() == 2)
    })
    .await;

    // Alice says "ping"; the plugin hears it on Bob's connection (not her
    // own echo) and answers as Bob.
    core.input(alice, &chan, "ping").unwrap();
    wait_for(&mut events, "the plugin's answer", |e| {
        matches!(e, CoreEvent::Line(l) if l.network == alice && !l.own
            && l.nick.as_deref() == Some(&format!("bob{id}")) && l.text == format!("pong, alice{id}"))
    })
    .await;

    // Its /command sends as Bob. Alice's connection (on this same core)
    // hears that "ping", so the plugin answers it once, as Alice; the
    // answer isn't a "ping", so it ends there.
    core.input(bob, &chan, "/say ping").unwrap();
    let answer = format!("pong, bob{id}");
    wait_for(
        &mut events,
        "the answer to Bob",
        |e| matches!(e, CoreEvent::Line(l) if l.network == bob && !l.own && l.text == answer),
    )
    .await;
    let mut pongs = 0;
    let _ = tokio::time::timeout(Duration::from_millis(1500), async {
        loop {
            if let Ok(CoreEvent::Line(l)) = events.recv().await
                && l.text.starts_with("pong, ")
            {
                pongs += 1;
            }
        }
    })
    .await;
    // At most Alice's own echo of it, nothing new.
    assert!(pongs <= 1, "{pongs} more answers");
    core.disconnect(alice, None).unwrap();
    core.disconnect(bob, None).unwrap();
}

/// Asks `watcher` for a WHOIS of `nick` and waits for its away line.
async fn whois(
    watcher: &Core,
    w: NetworkId,
    watched: &mut Receiver<CoreEvent>,
    nick: &str,
    want: &str,
) {
    watcher
        .input(w, SERVER_BUFFER, &format!("/whois {nick}"))
        .unwrap();
    wait_for(watched, want, |e| {
        matches!(e, CoreEvent::Line(l) if l.network == w && l.text.starts_with(nick) && l.text.ends_with(want))
    })
    .await;
}

/// Waits for `want` on `events`, collecting every line seen on the way.
async fn collect_until(
    events: &mut Receiver<CoreEvent>,
    what: &str,
    seen: &mut Vec<chat_core::Line>,
    mut want: impl FnMut(&CoreEvent) -> bool,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let e = tokio::time::timeout_at(deadline, events.recv())
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
            .expect("event stream closed");
        if let CoreEvent::Line(l) = &e {
            seen.push(l.clone());
        }
        if want(&e) {
            return;
        }
    }
}

#[tokio::test]
#[ignore = "needs a local Ergo server (scripts/ergo.sh)"]
async fn away_after_idle() {
    let id = unique();
    let idle_nick = format!("idl{id}");
    let (host, port) = addr();

    // Two cores, so the observer's typing isn't activity for the idle one.
    let core = Core::in_memory();
    let mut events = core.subscribe();
    core.set_app_settings(chat_core::AppSettings {
        away_after: Some(1),
        ..core.app_settings()
    })
    .unwrap();
    let mut settings = NetworkSettings::new(host, port, false, &idle_nick);
    settings.away_message = Some("lunch break".into());
    let a = core
        .add_network(NetworkForm {
            settings,
            sasl_password: None,
            server_password: None,
        })
        .await
        .unwrap()
        .id;
    wait_for(&mut events, "connected", connected(a)).await;

    let watcher = Core::in_memory();
    let mut watched = watcher.subscribe();
    let w = connect(&watcher, &format!("obs{id}"), &[], None).await;
    wait_for(&mut watched, "observer connected", connected(w)).await;
    let own_away = |want: bool| move |e: &CoreEvent| matches!(e, CoreEvent::OwnAway { network, away, .. } if *network == a && *away == want);
    let mut seen = Vec::new();

    // Not idle long enough: nothing happens.
    core.check_idle_at(std::time::Instant::now() + Duration::from_secs(30));
    assert!(!core.is_idle());
    // Idle: away with the network's own message, without a line about it.
    core.check_idle_at(std::time::Instant::now() + Duration::from_secs(61));
    assert!(core.is_idle());
    collect_until(&mut events, "auto-away", &mut seen, own_away(true)).await;
    whois(&watcher, w, &mut watched, &idle_nick, "lunch break").await;
    assert!(
        core.snapshot().await.unwrap().networks[0].away,
        "the snapshot knows"
    );

    // Typing brings you back first (quietly), then /away sets your own.
    core.input(a, SERVER_BUFFER, "/away gone fishing").unwrap();
    collect_until(&mut events, "back", &mut seen, own_away(false)).await;
    collect_until(&mut events, "manual away", &mut seen, |e| {
        matches!(e, CoreEvent::Line(l) if l.network == a && l.text.contains("marked as being away"))
    })
    .await;
    let away_lines = seen
        .iter()
        .filter(|l| l.text.contains("marked as being away"))
        .count();
    assert_eq!(away_lines, 1, "only your own /away is shown: {seen:#?}");

    // Idle and back again: your own away is left alone.
    core.check_idle_at(std::time::Instant::now() + Duration::from_secs(61));
    core.activity();
    whois(&watcher, w, &mut watched, &idle_nick, "gone fishing").await;

    // It's sent again when the connection drops and comes back.
    core.input(a, SERVER_BUFFER, "/raw QUIT :dropping").unwrap();
    let mut dropped = false;
    collect_until(&mut events, "reconnected", &mut Vec::new(), |e| {
        if matches!(e, CoreEvent::Status { network, status: Status::Reconnecting { .. } } if *network == a) {
            dropped = true;
        }
        dropped && connected(a)(e)
    })
    .await;
    whois(&watcher, w, &mut watched, &idle_nick, "gone fishing").await;

    // /back clears it.
    core.input(a, SERVER_BUFFER, "/back").unwrap();
    wait_for(&mut events, "back for good", own_away(false)).await;
    assert!(!core.snapshot().await.unwrap().networks[0].away);

    core.disconnect(a, None).unwrap();
    watcher.disconnect(w, None).unwrap();
}
