//! Plugins in the core, with the test plugin (crates/plugins/tests/guest).
//! No server needed; tests/ergo.rs has one that chats.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chat_core::secrets::MemorySecrets;
use chat_core::{
    Core, CoreError, CoreEvent, NetworkForm, NetworkId, NetworkSettings, Permission, PluginPlace,
    PluginScope, PluginStatus,
};
use chat_store::Store;
use tokio::sync::broadcast::Receiver;

#[path = "../../plugins/tests/common/mod.rs"]
mod guest;

fn open(dir: &Path) -> Core {
    let store = Store::open(&dir.join("ircx.db")).unwrap();
    Core::with_plugins(
        store,
        Arc::new(MemorySecrets::default()),
        Some(dir.join("plugins")),
    )
    .unwrap()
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

async fn shown(events: &mut Receiver<CoreEvent>, want: &str) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(CoreEvent::Line(l)) = events.recv().await
                && l.buffer == "#test"
                && l.text == want
            {
                return;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("never shown: {want}"));
}

/// Waits for the plugins that were on to be turned back on (that happens on
/// a thread of its own as the core opens).
async fn restored(core: &Core, want: PluginStatus) {
    for _ in 0..200 {
        if core
            .plugins()
            .iter()
            .any(|p| p.id == "test" && p.status == want)
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the test plugin never became {want:?}");
}

#[tokio::test]
async fn plugins_are_remembered_and_their_commands_run() {
    let dir = tempfile::tempdir().unwrap();
    guest::install(
        &dir.path().join("plugins"),
        "test",
        &guest::manifest(&["storage", "messages:transform"]),
    );
    let core = open(dir.path());
    let id = add_network(&core).await;
    let mut events = core.subscribe();

    assert_eq!(core.plugins()[0].status, PluginStatus::Off);
    let off = core.input(id, "#test", "/count").unwrap_err().to_string();
    assert!(off.contains("turned off"), "{off}");

    let on = core.set_plugin("test", true).unwrap();
    assert_eq!(on.status, PluginStatus::On);
    assert_eq!(
        on.granted,
        [Permission::MessagesTransform, Permission::Storage]
    );

    core.input(id, "#test", "/count").unwrap();
    shown(&mut events, "count is 1").await;
    let failed = core.input(id, "#test", "/fail that").unwrap_err();
    assert!(
        matches!(&failed, CoreError::Plugin(m) if m == "can't do that"),
        "{failed}"
    );
    // It wasn't granted messages:send.
    let refused = core.input(id, "#test", "/say hi").unwrap_err().to_string();
    assert!(
        refused.contains("\"messages:send\" permission"),
        "{refused}"
    );

    // What you send goes through it: it stops anything with "secret" in it…
    core.input(id, "#test", "my secret").unwrap();
    shown(&mut events, "Not sent: a plugin stopped this message.").await;
    // …and lets the rest through (to the connection this test doesn't have).
    assert!(matches!(
        core.input(id, "#test", "hello"),
        Err(CoreError::NotConnected)
    ));
    // Built-in commands are never a plugin's.
    assert!(matches!(
        core.input(id, "#test", "/raw PING x"),
        Err(CoreError::NotConnected)
    ));
    drop(core);

    // Next time it's on again, with its data.
    let core = open(dir.path());
    restored(&core, PluginStatus::On).await;
    let mut events = core.subscribe();
    core.input(id, "#test", "/count").unwrap();
    shown(&mut events, "count is 2").await;

    assert_eq!(
        core.set_plugin("test", false).unwrap().status,
        PluginStatus::Off
    );
    drop(core);
    let core = open(dir.path());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(core.plugins()[0].status, PluginStatus::Off);
}

#[tokio::test]
async fn a_plugin_asking_for_more_needs_approval_again() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = dir.path().join("plugins");
    guest::install(&plugins, "test", &guest::manifest(&["storage"]));
    let core = open(dir.path());
    core.set_plugin("test", true).unwrap();
    drop(core);

    // An update asks for more: it stays off until turned on again.
    guest::install(&plugins, "test", &guest::manifest(&["storage", "irc:raw"]));
    let core = open(dir.path());
    restored(&core, PluginStatus::NeedsApproval).await;
    let on = core.set_plugin("test", true).unwrap();
    assert_eq!(on.granted, [Permission::IrcRaw, Permission::Storage]);
}

#[tokio::test]
async fn plugins_install_from_a_folder_and_remove_with_their_data() {
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    guest::install(elsewhere.path(), "counter", &guest::manifest(&["storage"]));
    std::fs::write(elsewhere.path().join("counter/notes.txt"), "not copied").unwrap();
    let core = open(dir.path());
    let id = add_network(&core).await;

    let info = core
        .install_plugin(&elsewhere.path().join("counter"))
        .unwrap();
    assert_eq!(
        (info.id.as_str(), info.status),
        ("counter", PluginStatus::Off)
    );
    assert!(!dir.path().join("plugins/counter/notes.txt").exists());
    let again = core
        .install_plugin(&dir.path().join("plugins/counter"))
        .unwrap_err();
    assert!(again.to_string().contains("already installed"), "{again}");
    let not = core.install_plugin(elsewhere.path()).unwrap_err();
    assert!(not.to_string().contains("plugin.json"), "{not}");

    // Reinstalling one that's on keeps it on.
    core.set_plugin("counter", true).unwrap();
    let mut events = core.subscribe();
    core.input(id, "#test", "/count").unwrap();
    shown(&mut events, "count is 1").await;
    let info = core
        .install_plugin(&elsewhere.path().join("counter"))
        .unwrap();
    assert_eq!(info.status, PluginStatus::On);

    core.remove_plugin("counter").unwrap();
    assert!(core.plugins().is_empty());
    assert!(!dir.path().join("plugins/counter").exists());
    // Its data went with it.
    core.install_plugin(&elsewhere.path().join("counter"))
        .unwrap();
    core.set_plugin("counter", true).unwrap();
    core.input(id, "#test", "/count").unwrap();
    shown(&mut events, "count is 1").await;
}

#[tokio::test]
async fn where_a_plugin_acts_is_remembered() {
    let dir = tempfile::tempdir().unwrap();
    guest::install(
        &dir.path().join("plugins"),
        "test",
        &guest::manifest(&["storage"]),
    );
    let core = open(dir.path());
    let a = add_network(&core).await;
    let b = add_network(&core).await;
    let only = |places: &[(NetworkId, Option<&str>)]| PluginScope::Only {
        places: places
            .iter()
            .map(|(n, b)| PluginPlace {
                network: n.0,
                buffer: b.map(str::to_owned),
            })
            .collect(),
    };

    // Chosen while it's off; kept when it's turned on.
    core.set_plugin_scope("test", only(&[(a, Some("#test")), (b, None)]))
        .unwrap();
    core.set_plugin("test", true).unwrap();
    let mut events = core.subscribe();
    core.input(a, "#test", "/count").unwrap();
    shown(&mut events, "count is 1").await;
    let refused = core.input(a, "#other", "/count").unwrap_err().to_string();
    assert!(refused.contains("isn't allowed here"), "{refused}");
    assert!(matches!(
        core.set_plugin_scope("test", only(&[(NetworkId(999), None)])),
        Err(CoreError::Invalid(_))
    ));
    drop(core);

    // Next time, the same.
    let core = open(dir.path());
    restored(&core, PluginStatus::On).await;
    assert_eq!(
        core.plugins()[0].scope,
        only(&[(a, Some("#test")), (b, None)])
    );
    assert!(core.input(a, "#other", "/count").is_err());

    // A removed network goes from it.
    core.remove_network(b).await.unwrap();
    assert_eq!(core.plugins()[0].scope, only(&[(a, Some("#test"))]));
    // Everywhere again forgets the list, and it runs anywhere.
    core.set_plugin_scope("test", PluginScope::Everywhere)
        .unwrap();
    core.input(a, "#other", "/count").unwrap();
    let mut events = core.subscribe();
    core.input(a, "#test", "/count").unwrap();
    shown(&mut events, "count is 3").await;
    drop(core);
    let core = open(dir.path());
    restored(&core, PluginStatus::On).await;
    assert_eq!(core.plugins()[0].scope, PluginScope::Everywhere);

    // Removing the plugin forgets its scope too.
    core.set_plugin_scope("test", only(&[(a, None)])).unwrap();
    core.remove_plugin("test").unwrap();
    guest::install(
        &dir.path().join("plugins"),
        "test",
        &guest::manifest(&["storage"]),
    );
    assert_eq!(core.plugins()[0].scope, PluginScope::Everywhere);
}
