//! Notification levels per conversation and per network.

use std::path::Path;
use std::sync::Arc;

use chat_core::secrets::MemorySecrets;
use chat_core::{Core, CoreError, NetworkForm, NetworkId, NetworkSettings, NotifyLevel};
use chat_store::Store;

fn open(dir: &Path) -> Core {
    let store = Store::open(&dir.join("ircx.db")).unwrap();
    Core::with_plugins(store, Arc::new(MemorySecrets::default()), None).unwrap()
}

async fn add_network(core: &Core) -> NetworkId {
    let mut settings = NetworkSettings::new("irc.invalid", 6667, false, "me");
    settings.autoconnect = false;
    let form = NetworkForm {
        settings,
        sasl_password: None,
        server_password: None,
    };
    core.add_network(form).await.unwrap().id
}

#[tokio::test]
async fn levels_are_saved_and_survive_other_settings() {
    let dir = tempfile::tempdir().unwrap();
    let id = {
        let core = open(dir.path());
        let id = add_network(&core).await;
        core.set_notify_level(id, Some("#rust"), Some(NotifyLevel::Mute))
            .unwrap();
        core.set_notify_level(id, None, Some(NotifyLevel::Highlights))
            .unwrap();
        // Changing the level again replaces it, whatever the case.
        core.set_notify_level(id, Some("#RUST"), Some(NotifyLevel::All))
            .unwrap();

        // The Notifications page saves a copy it read earlier: that keeps the levels.
        let mut stale = core.app_settings();
        stale.notify_rules.clear();
        stale.notify_highlights = false;
        let saved = core.set_app_settings(stale).unwrap();
        assert!(!saved.notify_highlights);
        assert_eq!(saved.notify_rules.len(), 2);
        id
    };

    let core = open(dir.path());
    let s = core.app_settings();
    assert_eq!(s.notify_level(id, "#rust"), Some(NotifyLevel::All));
    assert_eq!(s.notify_level(id, "#go"), Some(NotifyLevel::Highlights));

    let s = core.set_notify_level(id, Some("#rust"), None).unwrap();
    assert_eq!(
        s.notify_level(id, "#rust"),
        Some(NotifyLevel::Highlights),
        "back to the network's"
    );
}

#[tokio::test]
async fn levels_go_with_their_network() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    let gone = add_network(&core).await;
    let kept = add_network(&core).await;
    core.set_notify_level(gone, Some("#a"), Some(NotifyLevel::Mute))
        .unwrap();
    core.set_notify_level(kept, Some("#a"), Some(NotifyLevel::Mute))
        .unwrap();
    core.remove_network(gone).await.unwrap();
    let rules = core.app_settings().notify_rules;
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].network, kept);
}

#[tokio::test]
async fn levels_need_a_real_network_and_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    let id = add_network(&core).await;
    assert!(matches!(
        core.set_notify_level(NetworkId(999), None, Some(NotifyLevel::Mute)),
        Err(CoreError::UnknownNetwork)
    ));
    assert!(matches!(
        core.set_notify_level(id, Some(chat_core::SERVER_BUFFER), Some(NotifyLevel::Mute)),
        Err(CoreError::Invalid(_))
    ));
    // A blank conversation is the network.
    let s = core
        .set_notify_level(id, Some("  "), Some(NotifyLevel::Mute))
        .unwrap();
    assert_eq!(s.notify_rules[0].buffer, None);
}
