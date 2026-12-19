//! Plugins (see the chat-plugins crate): which are turned on, their saved
//! data, and carrying out what they ask for.
//!
//! What a plugin asks for arrives on the plugins' thread and is queued to a
//! thread of its own here, so carrying it out (which may tell plugins about
//! the message it sent) never waits on the plugins' thread.

use std::collections::BTreeMap;
use std::sync::{Arc, Weak, mpsc};

use chat_plugins::{HostEnv, Permission, PluginHost, PluginInfo, Request, Scope};
use chat_store::Store;

use crate::events::{CoreEvent, Line, LineKind};
use crate::input::Action;
use crate::network::{now_ms, server_line};
use crate::{Core, CoreError, Inner, NetworkId, Result, SERVER_BUFFER};

/// Turned-on plugins and what they were granted.
const ENABLED_KEY: &str = "plugins";
/// Where plugins may act, for those not allowed everywhere. Kept while a
/// plugin is off, so turning it on again keeps your choice.
const SCOPES_KEY: &str = "plugin-scopes";

fn data_key(plugin: &str, key: &str) -> String {
    format!("plugin-data:{plugin}:{key}")
}

/// What plugins reach: the store for their data, and a queue for the rest.
pub(crate) struct CoreEnv {
    store: Store,
    requests: std::sync::Mutex<mpsc::Sender<(String, Request)>>,
}

impl HostEnv for CoreEnv {
    fn request(&self, plugin: &str, request: Request) {
        let _ = self
            .requests
            .lock()
            .unwrap()
            .send((plugin.to_owned(), request));
    }

    fn storage_get(&self, plugin: &str, key: &str) -> std::result::Result<Option<String>, String> {
        self.store
            .setting(&data_key(plugin, key))
            .map_err(|e| e.to_string())
    }

    fn storage_set(
        &self,
        plugin: &str,
        key: &str,
        value: Option<&str>,
    ) -> std::result::Result<(), String> {
        let key = data_key(plugin, key);
        match value {
            Some(v) => self.store.set_setting(&key, v),
            None => self.store.remove_setting(&key),
        }
        .map_err(|e| e.to_string())
    }
}

/// Starts the plugin host. Call [`serve_requests`] once the core exists.
pub(crate) fn start(
    store: &Store,
    dir: Option<std::path::PathBuf>,
) -> (PluginHost, mpsc::Receiver<(String, Request)>) {
    let (tx, rx) = mpsc::channel();
    let env = Arc::new(CoreEnv {
        store: store.clone(),
        requests: std::sync::Mutex::new(tx),
    });
    let host = PluginHost::start(dir, env).unwrap_or_else(|e| {
        tracing::error!(error = %e, "plugins are unavailable");
        // A host with no folder: lists nothing, runs nothing.
        PluginHost::start(None, Arc::new(NoEnv)).expect("an empty plugin host starts")
    });
    (host, rx)
}

struct NoEnv;

impl HostEnv for NoEnv {
    fn request(&self, _: &str, _: Request) {}
    fn storage_get(&self, _: &str, _: &str) -> std::result::Result<Option<String>, String> {
        Ok(None)
    }
    fn storage_set(&self, _: &str, _: &str, _: Option<&str>) -> std::result::Result<(), String> {
        Ok(())
    }
}

/// Carries out plugins' requests until the core is gone, and turns on the
/// plugins that were on last time (compiling them can take a moment, so
/// not while the core starts).
pub(crate) fn serve_requests(core: Weak<Inner>, rx: mpsc::Receiver<(String, Request)>) {
    let spawned = std::thread::Builder::new()
        .name("plugin-requests".into())
        .spawn(move || {
            if let Some(inner) = core.upgrade() {
                Core { inner }.restore_plugins();
            }
            while let Ok((plugin, request)) = rx.recv() {
                let Some(inner) = core.upgrade() else { break };
                Core { inner }.carry_out(&plugin, request);
            }
        });
    if let Err(e) = spawned {
        tracing::error!(error = %e, "couldn't start the plugin request thread");
    }
}

impl Core {
    fn enabled_plugins(&self) -> BTreeMap<String, Vec<Permission>> {
        self.inner
            .store
            .setting(ENABLED_KEY)
            .ok()
            .flatten()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }

    fn save_enabled_plugins(&self, enabled: &BTreeMap<String, Vec<Permission>>) -> Result<()> {
        let json =
            serde_json::to_string(enabled).map_err(|e| CoreError::Internal(e.to_string()))?;
        Ok(self.inner.store.set_setting(ENABLED_KEY, &json)?)
    }

    fn plugin_scopes(&self) -> BTreeMap<String, Scope> {
        self.inner
            .store
            .setting(SCOPES_KEY)
            .ok()
            .flatten()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }

    fn save_plugin_scopes(&self, scopes: &BTreeMap<String, Scope>) -> Result<()> {
        let json = serde_json::to_string(scopes).map_err(|e| CoreError::Internal(e.to_string()))?;
        Ok(self.inner.store.set_setting(SCOPES_KEY, &json)?)
    }

    fn restore_plugins(&self) {
        for (id, scope) in self.plugin_scopes() {
            let _ = self.inner.plugins.set_scope(&id, scope);
        }
        for (id, granted) in self.enabled_plugins() {
            if let Err(e) = self.inner.plugins.enable(&id, granted) {
                tracing::warn!(plugin = id, error = %e, "couldn't turn a plugin back on");
            }
        }
        self.emit(CoreEvent::PluginsChanged);
    }

    /// The installed plugins (re-reading the plugins folder).
    pub fn plugins(&self) -> Vec<PluginInfo> {
        self.inner.plugins.scan()
    }

    /// The plugins folder, if this core has one.
    pub fn plugins_dir(&self) -> Option<&std::path::Path> {
        self.inner.plugins_dir.as_deref()
    }

    /// Turns a plugin on (granting the permissions its plugin.json asks for)
    /// or off, and remembers it.
    pub fn set_plugin(&self, id: &str, on: bool) -> Result<PluginInfo> {
        let host = &self.inner.plugins;
        let mut enabled = self.enabled_plugins();
        let info = if on {
            // A folder that appeared since the last scan starts with no scope
            // set in the host; the saved one goes first.
            if let Some(scope) = self.plugin_scopes().remove(id) {
                let _ = host.set_scope(id, scope);
            }
            let wanted = host
                .scan()
                .into_iter()
                .find(|p| p.id == id)
                .and_then(|p| p.manifest)
                .map(|m| m.permissions)
                .ok_or_else(|| CoreError::Invalid(format!("{id} can't be turned on")))?;
            let info = host
                .enable(id, wanted.clone())
                .map_err(CoreError::Invalid)?;
            enabled.insert(id.to_owned(), wanted);
            info
        } else {
            enabled.remove(id);
            host.disable(id).map_err(CoreError::Invalid)?
        };
        self.save_enabled_plugins(&enabled)?;
        self.emit(CoreEvent::PluginsChanged);
        Ok(info)
    }

    /// Sets where a plugin may act: everywhere, or only in some conversations
    /// and networks. It applies at once, and is kept while the plugin is off.
    pub fn set_plugin_scope(&self, id: &str, scope: Scope) -> Result<PluginInfo> {
        let scope = scope.normalized();
        if let Scope::Only { places } = &scope
            && let Some(p) = places
                .iter()
                .find(|p| self.with_net(NetworkId(p.network), |_| ()).is_err())
        {
            return Err(CoreError::Invalid(format!(
                "There's no network {} to allow it on.",
                p.network
            )));
        }
        let info = self
            .inner
            .plugins
            .set_scope(id, scope.clone())
            .map_err(CoreError::Invalid)?;
        let mut scopes = self.plugin_scopes();
        match scope {
            Scope::Everywhere => scopes.remove(id),
            only => scopes.insert(id.to_owned(), only),
        };
        self.save_plugin_scopes(&scopes)?;
        self.emit(CoreEvent::PluginsChanged);
        Ok(info)
    }

    /// Forgets a removed network in plugins' scopes.
    pub(crate) fn plugins_forget_network(&self, network: NetworkId) {
        let mut scopes = self.plugin_scopes();
        let mut changed = false;
        for (id, scope) in scopes.iter_mut() {
            let narrower = scope.clone().without_network(network.0);
            if narrower != *scope {
                *scope = narrower;
                let _ = self.inner.plugins.set_scope(id, scope.clone());
                changed = true;
            }
        }
        if changed {
            if let Err(e) = self.save_plugin_scopes(&scopes) {
                tracing::warn!(error = %e, "couldn't save plugin scopes");
            }
            self.emit(CoreEvent::PluginsChanged);
        }
    }

    /// Copies a plugin folder (its plugin.json and plugin.wasm, nothing
    /// else) into the plugins folder. It starts turned off.
    pub fn install_plugin(&self, source: &std::path::Path) -> Result<PluginInfo> {
        let dir = self
            .plugins_dir()
            .ok_or_else(|| CoreError::Invalid("This ircx has no plugins folder.".into()))?;
        let json = std::fs::read_to_string(source.join("plugin.json")).map_err(|_| {
            CoreError::Invalid(format!(
                "{} has no plugin.json, so it isn't a plugin folder.",
                source.display()
            ))
        })?;
        chat_plugins::Manifest::parse(&json).map_err(CoreError::Invalid)?;
        let id = source
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| {
                !n.starts_with('.')
                    && n.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            })
            .ok_or_else(|| {
                CoreError::Invalid(
                    "A plugin folder's name can only have letters, digits, - _ and .".into(),
                )
            })?
            .to_owned();
        if !source.join("plugin.wasm").is_file() {
            return Err(CoreError::Invalid(format!("{id} has no plugin.wasm.")));
        }
        let target = dir.join(&id);
        if source.canonicalize().ok() == target.canonicalize().ok() {
            return Err(CoreError::Invalid(format!("{id} is already installed.")));
        }
        // Reinstalling replaces it: turn it off first (and on again after,
        // if it was, with the same permissions; more need asking).
        let was_on = self.enabled_plugins().get(&id).cloned();
        let _ = self.inner.plugins.disable(&id);
        let copy = |name: &str| {
            std::fs::create_dir_all(&target)
                .and_then(|()| std::fs::copy(source.join(name), target.join(name)))
                .map_err(|e| CoreError::Internal(format!("couldn't copy {name}: {e}")))
        };
        copy("plugin.json")?;
        copy("plugin.wasm")?;
        let mut info = self.plugins().into_iter().find(|p| p.id == id);
        if let Some(granted) = was_on {
            match self.inner.plugins.enable(&id, granted) {
                Ok(on) => info = Some(on),
                Err(e) => tracing::warn!(plugin = id, error = %e, "reinstalled plugin stays off"),
            }
            info = self.plugins().into_iter().find(|p| p.id == id).or(info);
        }
        self.emit(CoreEvent::PluginsChanged);
        info.ok_or_else(|| CoreError::Internal("the plugin didn't appear".into()))
    }

    /// Turns a plugin off and deletes its folder and saved data.
    pub fn remove_plugin(&self, id: &str) -> Result<()> {
        let dir = self
            .plugins_dir()
            .ok_or_else(|| CoreError::Invalid("This ircx has no plugins folder.".into()))?;
        if !self.plugins().iter().any(|p| p.id == id) {
            return Err(CoreError::Invalid(format!(
                "There's no plugin called {id}."
            )));
        }
        let _ = self.inner.plugins.disable(id);
        let mut enabled = self.enabled_plugins();
        enabled.remove(id);
        self.save_enabled_plugins(&enabled)?;
        let mut scopes = self.plugin_scopes();
        if scopes.remove(id).is_some() {
            self.save_plugin_scopes(&scopes)?;
        }
        std::fs::remove_dir_all(dir.join(id))
            .map_err(|e| CoreError::Internal(format!("couldn't delete {id}: {e}")))?;
        self.inner
            .store
            .remove_settings_with_prefix(&format!("plugin-data:{id}:"))?;
        self.inner.plugins.scan();
        self.emit(CoreEvent::PluginsChanged);
        Ok(())
    }

    /// Tells plugins about a chat message (not history: they've seen it, or
    /// it's from before they were there).
    pub(crate) fn plugins_see(&self, line: &Line) {
        let kind = match line.kind {
            LineKind::Message => chat_plugins::MessageKind::Message,
            LineKind::Notice => chat_plugins::MessageKind::Notice,
            LineKind::Action => chat_plugins::MessageKind::Action,
            _ => return,
        };
        let Some(nick) = &line.nick else { return };
        if line.history || line.buffer == SERVER_BUFFER {
            return;
        }
        self.inner.plugins.message(chat_plugins::Message {
            network: line.network.0,
            buffer: line.buffer.clone(),
            kind,
            nick: nick.clone(),
            text: line.text.clone(),
            own: line.own,
            highlight: line.highlight,
            time: line.time,
        });
    }

    /// A /command no built-in one handles: a plugin's, if one has it.
    pub(crate) fn plugin_command(
        &self,
        id: NetworkId,
        buffer: &str,
        name: &str,
        args: &str,
    ) -> Option<Result<()>> {
        let context = chat_plugins::Context {
            network: id.0,
            buffer: buffer.to_owned(),
        };
        self.inner
            .plugins
            .command(context, name, args)
            .map(|r| r.map_err(CoreError::Plugin))
    }

    /// Text you're sending, after plugins allowed to change it have; `None`
    /// if one stopped it.
    pub(crate) fn plugins_rewrite(
        &self,
        id: NetworkId,
        buffer: &str,
        target: &str,
        text: String,
    ) -> Option<String> {
        let context = chat_plugins::Context {
            network: id.0,
            buffer: buffer.to_owned(),
        };
        self.inner.plugins.outgoing(context, target, &text)
    }

    fn carry_out(&self, plugin: &str, request: Request) {
        let (network, result) = match request {
            Request::Send {
                network,
                target,
                text,
                notice,
            } => {
                let action = if notice {
                    Action::Notice {
                        target: target.clone(),
                        text,
                    }
                } else {
                    Action::Msg {
                        target: target.clone(),
                        text,
                    }
                };
                let id = NetworkId(network);
                (id, self.act(id, &target, action, None, false))
            }
            Request::Raw { network, line } => {
                let id = NetworkId(network);
                (
                    id,
                    self.act(id, SERVER_BUFFER, Action::Raw(line), None, false),
                )
            }
            Request::Show {
                network,
                buffer,
                text,
            } => {
                let id = NetworkId(network);
                let known = self.with_net(id, |_| ()).is_ok();
                if known {
                    self.emit(CoreEvent::Line(Line {
                        network: id,
                        buffer: if buffer.is_empty() {
                            SERVER_BUFFER.into()
                        } else {
                            buffer
                        },
                        time: now_ms(),
                        kind: LineKind::Server,
                        nick: None,
                        text,
                        own: false,
                        highlight: false,
                        msgid: None,
                        reply_to: None,
                        history: false,
                    }));
                }
                return;
            }
        };
        if let Err(e) = result {
            tracing::warn!(plugin, error = %e, "couldn't carry out a plugin's request");
            if self.with_net(network, |_| ()).is_ok() {
                self.emit(server_line(
                    network,
                    LineKind::Error,
                    format!("Plugin {plugin}: {e}"),
                ));
            }
        }
    }
}
