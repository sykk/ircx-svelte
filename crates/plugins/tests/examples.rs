//! The example plugins in plugins/ build and work.

mod common;

use std::sync::{Arc, Mutex};

use chat_plugins::{Context, HostEnv, Permission, PluginHost, Request};

#[derive(Default)]
struct Sent(Mutex<Vec<Request>>);

impl HostEnv for Sent {
    fn request(&self, _: &str, r: Request) {
        self.0.lock().unwrap().push(r);
    }
    fn storage_get(&self, _: &str, _: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn storage_set(&self, _: &str, _: &str, _: Option<&str>) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn dice_rolls() {
    let wasm = common::build("plugins/dice", "dice");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/dice");
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("dice")).unwrap();
    std::fs::copy(
        root.join("plugin.json"),
        dir.path().join("dice/plugin.json"),
    )
    .unwrap();
    std::fs::copy(&wasm, dir.path().join("dice/plugin.wasm")).unwrap();

    let sent = Arc::new(Sent::default());
    let host = PluginHost::start(Some(dir.path().to_owned()), sent.clone()).unwrap();
    host.enable("dice", vec![Permission::MessagesSend]).unwrap();
    let here = Context {
        network: 1,
        buffer: "#games".into(),
    };
    host.command(here.clone(), "roll", "3d6").unwrap().unwrap();
    let bad = host.command(here, "roll", "lots").unwrap().unwrap_err();
    assert!(bad.contains("isn't dice"), "{bad}");

    let sent = sent.0.lock().unwrap();
    let [Request::Send { target, text, .. }] = sent.as_slice() else {
        panic!("expected one message: {sent:?}");
    };
    assert_eq!(target, "#games");
    let (dice, total) = text
        .strip_prefix("rolls 3d6: ")
        .unwrap()
        .split_once(" = ")
        .unwrap();
    let rolls: Vec<u64> = dice.split(" + ").map(|d| d.parse().unwrap()).collect();
    assert!(rolls.iter().all(|r| (1..=6).contains(r)), "{text}");
    assert_eq!(rolls.iter().sum::<u64>(), total.parse::<u64>().unwrap());
}
