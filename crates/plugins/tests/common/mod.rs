//! Builds the test plugin (tests/guest) and installs it into a plugins
//! folder. Needs the wasm32-wasip2 target (`rustup target add wasm32-wasip2`).
//! Also used by chat-core's plugin tests.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// The test plugin's component, built once per test run.
pub fn test_plugin_wasm() -> &'static Path {
    static WASM: OnceLock<PathBuf> = OnceLock::new();
    WASM.get_or_init(|| build("crates/plugins/tests/guest", "test_plugin"))
}

/// Builds the plugin crate at `dir` (from the repository root) for
/// wasm32-wasip2 and returns its component.
pub fn build(dir: &str, name: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = root.canonicalize().expect("the repository root");
    let target = root.join("target/plugin-guests");
    let status = Command::new(env!("CARGO"))
        .args(["build", "--quiet", "--release", "--target", "wasm32-wasip2"])
        .arg("--manifest-path")
        .arg(root.join(dir).join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        // Settings for the outer (native) build don't apply here.
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_BUILD_TARGET")
        .status()
        .expect("cargo runs");
    assert!(
        status.success(),
        "couldn't build {dir} (is the wasm32-wasip2 target installed?)"
    );
    target.join(format!("wasm32-wasip2/release/{name}.wasm"))
}

/// Puts the test plugin into `plugins/<id>` with this manifest.
pub fn install(plugins: &Path, id: &str, manifest: &str) {
    let dir = plugins.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("plugin.json"), manifest).unwrap();
    std::fs::copy(test_plugin_wasm(), dir.join("plugin.wasm")).unwrap();
}

/// A manifest for the test plugin with these permissions.
pub fn manifest(permissions: &[&str]) -> String {
    let permissions: Vec<String> = permissions.iter().map(|p| format!("\"{p}\"")).collect();
    format!(
        r#"{{"name":"Test","api":"0.1","permissions":[{}],
            "commands":[{{"name":"say"}},{{"name":"raw"}},{{"name":"count"}},{{"name":"warn"}},
                        {{"name":"spin"}},{{"name":"crash"}},{{"name":"fail"}},{{"name":"tell"}}]}}"#,
        permissions.join(",")
    )
}
