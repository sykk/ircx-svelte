//! The plugin host against a real plugin (tests/guest).

mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use chat_plugins::{
    Context, HostEnv, Message, MessageKind, Permission, PluginHost, Request, Status,
};

#[derive(Default)]
struct Env {
    requests: Mutex<Vec<(String, Request)>>,
    storage: Mutex<HashMap<(String, String), String>>,
}

impl HostEnv for Env {
    fn request(&self, plugin: &str, request: Request) {
        self.requests
            .lock()
            .unwrap()
            .push((plugin.to_owned(), request));
    }
    fn storage_get(&self, plugin: &str, key: &str) -> Result<Option<String>, String> {
        let s = self.storage.lock().unwrap();
        Ok(s.get(&(plugin.to_owned(), key.to_owned())).cloned())
    }
    fn storage_set(&self, plugin: &str, key: &str, value: Option<&str>) -> Result<(), String> {
        let mut s = self.storage.lock().unwrap();
        let k = (plugin.to_owned(), key.to_owned());
        match value {
            Some(v) => s.insert(k, v.to_owned()),
            None => s.remove(&k),
        };
        Ok(())
    }
}

impl Env {
    fn take(&self) -> Vec<Request> {
        std::mem::take(&mut *self.requests.lock().unwrap())
            .into_iter()
            .map(|(_, r)| r)
            .collect()
    }
}

fn host(permissions: &[&str]) -> (tempfile::TempDir, Arc<Env>, PluginHost) {
    let dir = tempfile::tempdir().unwrap();
    common::install(dir.path(), "test", &common::manifest(permissions));
    let env = Arc::new(Env::default());
    let host = PluginHost::start(Some(dir.path().to_owned()), env.clone()).unwrap();
    (dir, env, host)
}

fn all() -> Vec<Permission> {
    Permission::ALL.to_vec()
}

fn here() -> Context {
    Context {
        network: 1,
        buffer: "#test".into(),
    }
}

fn ping(own: bool) -> Message {
    Message {
        network: 1,
        buffer: "#test".into(),
        kind: MessageKind::Message,
        nick: "alice".into(),
        text: "ping".into(),
        own,
        highlight: false,
        time: 0,
    }
}

#[test]
fn plugins_start_off_and_need_their_permissions() {
    let (_dir, _env, host) = host(&["messages:send", "storage"]);
    let list = host.list();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].status, Status::Off);
    assert_eq!(list[0].manifest.as_ref().unwrap().name, "Test");

    // Off: its commands say so instead of going to the server.
    let off = host.command(here(), "say", "hi").unwrap().unwrap_err();
    assert!(off.contains("turned off"), "{off}");
    assert_eq!(host.command(here(), "nope", ""), None);

    let refused = host.enable("test", vec![Permission::Storage]).unwrap_err();
    assert!(refused.contains("weren't granted"), "{refused}");
    let on = host
        .enable("test", vec![Permission::MessagesSend, Permission::Storage])
        .unwrap();
    assert_eq!(on.status, Status::On);

    let off = host.disable("test").unwrap();
    assert_eq!(off.status, Status::Off);
    assert!(off.granted.is_empty());
}

#[test]
fn commands_send_show_and_store() {
    let (_dir, env, host) = host(&["messages:send", "irc:raw", "storage"]);
    host.enable("test", all()).unwrap();

    host.command(here(), "say", "hello there").unwrap().unwrap();
    host.command(here(), "raw", "MODE #test +m")
        .unwrap()
        .unwrap();
    host.command(here(), "count", "").unwrap().unwrap();
    host.command(here(), "count", "").unwrap().unwrap();
    assert_eq!(
        env.take(),
        [
            Request::Send {
                network: 1,
                target: "#test".into(),
                text: "hello there".into(),
                notice: false
            },
            Request::Raw {
                network: 1,
                line: "MODE #test +m".into()
            },
            Request::Show {
                network: 1,
                buffer: "#test".into(),
                text: "count is 1".into()
            },
            Request::Show {
                network: 1,
                buffer: "#test".into(),
                text: "count is 2".into()
            },
        ]
    );
    let err = host.command(here(), "fail", "that").unwrap().unwrap_err();
    assert_eq!(err, "can't do that");
}

#[test]
fn permissions_not_granted_are_refused() {
    // Granted only what the manifest asks for: no sending.
    let (_dir, env, host) = host(&["storage"]);
    host.enable("test", vec![Permission::Storage]).unwrap();
    let err = host.command(here(), "say", "hi").unwrap().unwrap_err();
    assert!(err.contains("\"messages:send\" permission"), "{err}");
    let err = host.command(here(), "raw", "QUIT").unwrap().unwrap_err();
    assert!(err.contains("\"irc:raw\" permission"), "{err}");
    // Without messages:read it hears nothing; without transform it changes
    // nothing.
    host.message(ping(false));
    assert_eq!(
        host.outgoing(here(), "#test", "a secret"),
        Some("a secret".into())
    );
    assert!(env.take().is_empty());
}

#[test]
fn messages_and_outgoing_text() {
    let (_dir, env, host) = host(&["messages:read", "messages:send", "messages:transform"]);
    host.enable("test", all()).unwrap();

    host.message(ping(true)); // its own: ignored by the plugin
    host.message(ping(false));
    // Waits for the messages above (calls run in order).
    assert_eq!(
        host.outgoing(here(), "#test", "ok :shrug:"),
        Some(r"ok ¯\_(ツ)_/¯".into())
    );
    assert_eq!(host.outgoing(here(), "#test", "my secret"), None);
    assert_eq!(
        env.take(),
        [Request::Send {
            network: 1,
            target: "#test".into(),
            text: "pong, alice".into(),
            notice: false
        }]
    );
}

#[test]
fn a_plugin_that_loops_or_crashes_is_stopped() {
    let (_dir, _env, host) = host(&[]);
    host.enable("test", vec![]).unwrap();

    let err = host.command(here(), "spin", "").unwrap().unwrap_err();
    assert!(err.contains("ran too long"), "{err}");
    let info = &host.list()[0];
    assert_eq!(info.status, Status::Failed);

    host.enable("test", vec![]).unwrap();
    host.command(here(), "warn", "careful").unwrap().unwrap();
    let err = host.command(here(), "crash", "").unwrap().unwrap_err();
    assert!(err.contains("Stopped after an error"), "{err}");
    let info = &host.list()[0];
    assert_eq!(info.status, Status::Failed);
    assert_eq!(info.log, ["careful"]);

    // Turning it on again starts it fresh.
    assert_eq!(host.enable("test", vec![]).unwrap().status, Status::On);
    assert!(host.list()[0].problem.is_none());
}

#[test]
fn broken_plugins_are_listed_with_the_reason() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("old")).unwrap();
    std::fs::write(
        dir.path().join("old/plugin.json"),
        r#"{"name":"Old","api":"0.0"}"#,
    )
    .unwrap();
    std::fs::create_dir(dir.path().join("empty")).unwrap();
    std::fs::write(
        dir.path().join("empty/plugin.json"),
        r#"{"name":"Empty","api":"0.1"}"#,
    )
    .unwrap();
    std::fs::create_dir(dir.path().join("junk")).unwrap();
    std::fs::write(
        dir.path().join("junk/plugin.json"),
        r#"{"name":"Junk","api":"0.1"}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("junk/plugin.wasm"), b"not wasm").unwrap();
    let host = PluginHost::start(Some(dir.path().to_owned()), Arc::new(Env::default())).unwrap();

    let list = host.list();
    let ids: Vec<&str> = list.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["empty", "junk", "old"]);
    assert_eq!(list[2].status, Status::Failed);
    assert!(list[2].problem.as_ref().unwrap().contains("plugin API 0.0"));
    let e = host.enable("empty", vec![]).unwrap_err();
    assert!(e.contains("plugin.wasm is missing"), "{e}");
    let e = host.enable("junk", vec![]).unwrap_err();
    assert!(e.contains("isn't a plugin"), "{e}");

    // A folder that's gone is dropped on the next scan.
    std::fs::remove_dir_all(dir.path().join("junk")).unwrap();
    assert_eq!(host.scan().len(), 2);
}
