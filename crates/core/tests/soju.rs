//! Integration tests against a real soju bouncer in front of Ergo.
//!
//! Start both with `scripts/ergo.sh` and `scripts/soju.sh`, then run:
//!
//!     cargo test -p chat-core --test soju -- --ignored --test-threads=1
//!
//! Set `SOJU_ADDR` (default `127.0.0.1:6668`), `SOJU_USER` and
//! `SOJU_PASSWORD` (defaults: the test user `scripts/soju.sh` creates) to use
//! another bouncer. Its networks connect to `ERGO_ADDR` as the bouncer sees it.

use chat_core::{
    BouncerNetworkForm, Core, CoreEvent, NetworkForm, NetworkId, NetworkSettings, SERVER_BUFFER,
};

mod common;
use common::*;

fn env(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.into())
}

/// Adds the soju account as a network and waits until it can manage networks.
async fn add_account(
    core: &Core,
    events: &mut tokio::sync::broadcast::Receiver<CoreEvent>,
) -> NetworkId {
    let addr = env("SOJU_ADDR", "127.0.0.1:6668");
    let (host, port) = addr.rsplit_once(':').expect("SOJU_ADDR must be host:port");
    let user = env("SOJU_USER", "ircx-test");
    let mut settings =
        NetworkSettings::new(host, port.parse().expect("bad port"), false, user.clone());
    settings.name = "soju".into();
    settings.sasl_username = Some(user);
    let account = core
        .add_network(NetworkForm {
            settings,
            sasl_password: Some(env("SOJU_PASSWORD", "ircx-test-password")),
            server_password: None,
        })
        .await
        .expect("add account")
        .id;
    wait_for(
        events,
        "the bouncer account",
        |e| matches!(e, CoreEvent::Features { network, bouncer: true, .. } if *network == account),
    )
    .await;
    account
}

/// Deletes networks an earlier, failed run left on the bouncer.
async fn clean_up(core: &Core, events: &mut tokio::sync::broadcast::Receiver<CoreEvent>) {
    tokio::time::sleep(std::time::Duration::from_millis(500)).await; // the list
    let snap = core.snapshot().await.expect("snapshot");
    for n in snap
        .networks
        .iter()
        .filter(|n| n.info.settings.bouncer.is_some())
    {
        let id = n.info.id;
        core.remove_network(id).await.expect("delete a leftover");
        wait_for(
            events,
            "a leftover to go",
            |e| matches!(e, CoreEvent::NetworkRemoved { network } if *network == id),
        )
        .await;
    }
}

/// The bouncer network called `name`, once it shows up.
async fn bouncer_network(
    events: &mut tokio::sync::broadcast::Receiver<CoreEvent>,
    account: NetworkId,
    name: &str,
) -> NetworkId {
    match wait_for(events, &format!("bouncer network {name}"), |e| {
        matches!(e, CoreEvent::NetworkUpdated { network } if network.settings.name == name
            && network.settings.bouncer.as_ref().is_some_and(|l| l.account == account))
    })
    .await
    {
        CoreEvent::NetworkUpdated { network } => network.id,
        _ => unreachable!(),
    }
}

#[tokio::test]
#[ignore = "needs local Ergo and soju (scripts/ergo.sh, scripts/soju.sh)"]
async fn bouncer_networks_are_added_used_and_deleted() {
    let id = unique();
    let name = format!("ergo-{id}");
    let chan = format!("#bnc-{id}");
    let core = Core::in_memory();
    let mut events = core.subscribe();

    let account = add_account(&core, &mut events).await;
    clean_up(&core, &mut events).await;
    let (host, port) = addr();
    core.bouncer_add(
        account,
        BouncerNetworkForm {
            name: name.clone(),
            host,
            port: Some(port),
            tls: false,
            nickname: Some(format!("bnc{id}")),
            ..Default::default()
        },
    )
    .expect("add to bouncer");

    // It shows up as a network of its own and connects, bound to itself.
    let net = bouncer_network(&mut events, account, &name).await;
    // In either order: it connects to the bouncer, the bouncer to Ergo.
    let upstream_connected = |e: &CoreEvent| {
        matches!(e, CoreEvent::NetworkUpdated { network } if network.id == net
            && network.settings.bouncer.as_ref().and_then(|l| l.attrs.get("state")).map(String::as_str) == Some("connected"))
    };
    wait_all(
        &mut events,
        "the bouncer network to connect",
        &[&connected(net), &upstream_connected],
    )
    .await;
    core.input(net, SERVER_BUFFER, &format!("/join {chan}"))
        .expect("join");
    wait_for(&mut events, "joining through the bouncer", |e| {
        matches!(e, CoreEvent::Joined { network, channel, .. } if *network == net && channel == &chan)
    })
    .await;

    // Someone talks there directly on Ergo; it arrives through the bouncer.
    let direct = connect(&core, &format!("direct{id}"), &[&chan], None).await;
    wait_for(
        &mut events,
        "the direct client to join",
        |e| matches!(e, CoreEvent::Joined { network, .. } if *network == direct),
    )
    .await;
    core.input(direct, &chan, "hello through the bouncer")
        .expect("say");
    wait_for(&mut events, "the message through the bouncer", |e| {
        matches!(e, CoreEvent::Line(l) if l.network == net && l.buffer == chan && l.text == "hello through the bouncer")
    })
    .await;

    // A change on the bouncer is reflected here.
    let renamed = format!("{name}-renamed");
    let (host, port) = addr();
    core.bouncer_update(
        net,
        BouncerNetworkForm {
            name: renamed.clone(),
            host,
            port: Some(port),
            tls: false,
            nickname: Some(format!("bnc{id}")),
            ..Default::default()
        },
    )
    .expect("change on bouncer");
    assert_eq!(bouncer_network(&mut events, account, &renamed).await, net);

    // Another ircx on the same account gets it from the bouncer's list.
    let other = Core::in_memory();
    let mut other_events = other.subscribe();
    let other_account = add_account(&other, &mut other_events).await;
    let other_net = bouncer_network(&mut other_events, other_account, &renamed).await;

    // Deleting it removes it from the bouncer, from here, and from there.
    core.remove_network(net).await.expect("delete");
    wait_for(
        &mut events,
        "the network to go",
        |e| matches!(e, CoreEvent::NetworkRemoved { network } if *network == net),
    )
    .await;
    wait_for(
        &mut other_events,
        "the network to go from the other client",
        |e| matches!(e, CoreEvent::NetworkRemoved { network } if *network == other_net),
    )
    .await;

    core.shutdown().await;
    other.shutdown().await;
}
