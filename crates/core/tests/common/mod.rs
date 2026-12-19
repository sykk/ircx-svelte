//! Helpers shared by the tests against real servers.
#![allow(dead_code)] // each test file uses some of them

use std::time::Duration;

use chat_core::{Core, CoreEvent, NetworkForm, NetworkId, NetworkSettings, Status};
use tokio::sync::broadcast::Receiver;

pub fn addr() -> (String, u16) {
    let addr = std::env::var("ERGO_ADDR").unwrap_or_else(|_| "127.0.0.1:6667".into());
    let (host, port) = addr.rsplit_once(':').expect("ERGO_ADDR must be host:port");
    (host.to_owned(), port.parse().expect("bad port"))
}

/// A unique suffix so test runs don't collide with each other.
pub fn unique() -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    format!("{:x}", t.as_millis() % 0xffffff)
}

pub async fn wait_for(
    events: &mut Receiver<CoreEvent>,
    what: &str,
    want: impl Fn(&CoreEvent) -> bool,
) -> CoreEvent {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    // The last few lines seen, to explain a timeout.
    let mut recent: std::collections::VecDeque<String> = Default::default();
    loop {
        let ev = match tokio::time::timeout_at(deadline, events.recv()).await {
            Ok(ev) => ev.expect("event stream closed"),
            Err(_) => panic!(
                "timed out waiting for {what}; last lines:\n  {}",
                Vec::from(recent).join("\n  ")
            ),
        };
        if let CoreEvent::Line(l) = &ev {
            if recent.len() == 15 {
                recent.pop_front();
            }
            recent.push_back(format!("[{}] {}: {}", l.network.0, l.buffer, l.text));
        }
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

/// Waits until each of `wants` has matched an event, in any order (events
/// from different connections aren't ordered). Returns them in `wants` order.
pub async fn wait_all(
    events: &mut Receiver<CoreEvent>,
    what: &str,
    wants: &[&dyn Fn(&CoreEvent) -> bool],
) -> Vec<CoreEvent> {
    let mut got: Vec<Option<CoreEvent>> = vec![None; wants.len()];
    while got.iter().any(Option::is_none) {
        let ev = wait_for(events, what, |e| {
            wants.iter().zip(&got).any(|(w, g)| g.is_none() && w(e))
        })
        .await;
        let i = (0..wants.len())
            .find(|&i| got[i].is_none() && wants[i](&ev))
            .unwrap();
        got[i] = Some(ev);
    }
    got.into_iter().map(Option::unwrap).collect()
}

pub async fn connect(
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

pub fn connected(id: NetworkId) -> impl Fn(&CoreEvent) -> bool {
    move |e| matches!(e, CoreEvent::Status { network, status: Status::Connected { .. } } if *network == id)
}
