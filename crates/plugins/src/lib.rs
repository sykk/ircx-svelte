//! Runs ircx plugins: WebAssembly components (see `wit/plugin.wit`) in a
//! sandbox, each allowed only what the user granted it.
//!
//! A plugin is a folder in the plugins folder holding `plugin.json` (see
//! [`Manifest`]) and `plugin.wasm`. Plugins start turned off; turning one on
//! grants the permissions its manifest asks for, and every host call checks
//! them.
//!
//! The sandbox: the guest gets WASI with nothing in it (no files, no
//! network, no environment, no stdin), at most [`MEMORY_LIMIT`] of memory,
//! and [`FUEL`] instructions per call; a plugin that runs out, traps or
//! panics is stopped (and stays off until turned on again).
//!
//! Plugins run on one thread of their own, so a slow one never blocks the
//! async runtime, and what they ask ircx to do ([`Request`]s) is handed to
//! [`HostEnv::request`] after each call returns, never during it.

mod manifest;
mod scope;

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;

use serde::Serialize;
use wasmtime::component::{Component, HasSelf, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

pub use manifest::{API_VERSIONS, CommandSpec, Manifest, Permission};
pub use scope::{Place, SERVER_BUFFER, Scope};

mod bindings {
    wasmtime::component::bindgen!({ path: "wit", world: "plugin" });
}
use bindings::Plugin;
use bindings::ircx::plugin::{host, types as wit};

/// Instructions a plugin may run per call before it's stopped.
pub const FUEL: u64 = 200_000_000;
/// Memory a plugin may use.
pub const MEMORY_LIMIT: usize = 64 << 20;
/// Requests a plugin may make in one call.
const MAX_REQUESTS: usize = 50;
const MAX_KEY: usize = 200;
const MAX_VALUE: usize = 64 << 10;
/// Warnings and errors kept per plugin, for Settings → Plugins.
const LOG_KEEP: usize = 20;

pub type NetworkId = i64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKind {
    Message,
    Notice,
    Action,
}

/// A chat message, as plugins see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub network: NetworkId,
    pub buffer: String,
    pub kind: MessageKind,
    pub nick: String,
    pub text: String,
    pub own: bool,
    pub highlight: bool,
    pub time: i64,
}

/// Where a /command was typed, or a message is being sent from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Context {
    pub network: NetworkId,
    pub buffer: String,
}

/// Something a plugin asked ircx to do. Permissions are already checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Send {
        network: NetworkId,
        target: String,
        text: String,
        notice: bool,
    },
    Raw {
        network: NetworkId,
        line: String,
    },
    Show {
        network: NetworkId,
        buffer: String,
        text: String,
    },
}

/// What plugins can reach in ircx.
pub trait HostEnv: Send + Sync + 'static {
    /// Called on the plugins' thread, after the call that made the request.
    /// It mustn't wait for a [`PluginHost`] call (that would wait forever):
    /// hand the request on instead.
    fn request(&self, plugin: &str, request: Request);
    fn storage_get(&self, plugin: &str, key: &str) -> Result<Option<String>, String>;
    fn storage_set(&self, plugin: &str, key: &str, value: Option<&str>) -> Result<(), String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Off,
    On,
    /// Turned on before, but it now asks for permissions not granted then.
    NeedsApproval,
    /// Couldn't start, or stopped after an error ([`PluginInfo::problem`]).
    Failed,
}

/// A plugin as Settings → Plugins shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    /// The folder name.
    pub id: String,
    /// `None` when plugin.json couldn't be read (see `problem`).
    pub manifest: Option<Manifest>,
    pub status: Status,
    pub granted: Vec<Permission>,
    /// Where it may act.
    pub scope: Scope,
    pub problem: Option<String>,
    /// Recent warnings and errors it logged.
    pub log: Vec<String>,
}

/// The handle the core holds; cheap to clone. Calls go to the plugins'
/// thread; the ones that answer wait for it.
#[derive(Clone)]
pub struct PluginHost {
    tx: mpsc::Sender<Job>,
}

type Reply<T> = mpsc::Sender<T>;

enum Job {
    Scan(Reply<Vec<PluginInfo>>),
    List(Reply<Vec<PluginInfo>>),
    Enable(String, Vec<Permission>, Reply<Result<PluginInfo, String>>),
    Disable(String, Reply<Result<PluginInfo, String>>),
    SetScope(String, Scope, Reply<Result<PluginInfo, String>>),
    Message(Message),
    Command(Context, String, String, Reply<Option<Result<(), String>>>),
    Outgoing(Context, String, String, Reply<Option<String>>),
}

impl PluginHost {
    /// Starts the plugins' thread for the plugins in `dir` (none if `None`).
    /// Nothing runs until [`PluginHost::enable`].
    pub fn start(dir: Option<PathBuf>, env: Arc<dyn HostEnv>) -> Result<Self, String> {
        let worker = Worker::new(dir, env).map_err(|e| format!("Couldn't start plugins: {e}"))?;
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("plugins".into())
            .spawn(move || worker.run(rx))
            .map_err(|e| format!("Couldn't start plugins: {e}"))?;
        Ok(Self { tx })
    }

    fn ask<T>(&self, job: impl FnOnce(Reply<T>) -> Job) -> Option<T> {
        let (reply, answer) = mpsc::channel();
        self.tx.send(job(reply)).ok()?;
        answer.recv().ok()
    }

    /// Reads the plugins folder again. Running plugins keep running as they
    /// are; a changed one takes effect when it's next turned on.
    pub fn scan(&self) -> Vec<PluginInfo> {
        self.ask(Job::Scan).unwrap_or_default()
    }

    pub fn list(&self) -> Vec<PluginInfo> {
        self.ask(Job::List).unwrap_or_default()
    }

    /// Turns a plugin on with these permissions, which must cover what its
    /// manifest asks for.
    pub fn enable(&self, id: &str, granted: Vec<Permission>) -> Result<PluginInfo, String> {
        self.ask(|r| Job::Enable(id.to_owned(), granted, r))
            .unwrap_or_else(|| Err("Plugins aren't running.".into()))
    }

    pub fn disable(&self, id: &str) -> Result<PluginInfo, String> {
        self.ask(|r| Job::Disable(id.to_owned(), r))
            .unwrap_or_else(|| Err("Plugins aren't running.".into()))
    }

    /// Sets where a plugin may act, on or off; it applies at once and the
    /// next time it's turned on.
    pub fn set_scope(&self, id: &str, scope: Scope) -> Result<PluginInfo, String> {
        self.ask(|r| Job::SetScope(id.to_owned(), scope, r))
            .unwrap_or_else(|| Err("Plugins aren't running.".into()))
    }

    /// Tells plugins allowed to read messages about one (doesn't wait).
    pub fn message(&self, message: Message) {
        let _ = self.tx.send(Job::Message(message));
    }

    /// Runs a plugin's /command. `None` when no plugin has one by that name.
    pub fn command(&self, context: Context, name: &str, args: &str) -> Option<Result<(), String>> {
        self.ask(|r| Job::Command(context, name.to_ascii_lowercase(), args.to_owned(), r))
            .flatten()
    }

    /// Passes text you're sending through the plugins allowed to change it:
    /// the text to send, or `None` if one stopped it.
    pub fn outgoing(&self, context: Context, target: &str, text: &str) -> Option<String> {
        let fallback = text.to_owned();
        self.ask(|r| Job::Outgoing(context, target.to_owned(), text.to_owned(), r))
            .unwrap_or(Some(fallback))
    }
}

/// One plugin's store data: its WASI context (empty) and what it asked for.
struct State {
    id: String,
    granted: Vec<Permission>,
    scope: Scope,
    env: Arc<dyn HostEnv>,
    wasi: WasiCtx,
    table: ResourceTable,
    limits: StoreLimits,
    requests: Vec<Request>,
    log: Vec<(wit::LogLevel, String)>,
}

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl State {
    fn allowed(&self, p: Permission) -> Result<(), String> {
        if self.granted.contains(&p) {
            Ok(())
        } else {
            Err(format!("The \"{p}\" permission wasn't granted."))
        }
    }

    fn push(&mut self, p: Permission, r: Request) -> Result<(), String> {
        self.allowed(p)?;
        let in_scope = match &r {
            Request::Send {
                network, target, ..
            } => self.scope.allows(*network, target),
            Request::Raw { network, .. } => self.scope.allows_network(*network),
            Request::Show {
                network, buffer, ..
            } => self.scope.allows(*network, show_buffer(buffer)),
        };
        if !in_scope {
            return Err(match &r {
                Request::Send { target, .. } | Request::Show { buffer: target, .. } => {
                    format!("This plugin isn't allowed in {}.", show_buffer(target))
                }
                Request::Raw { .. } => "This plugin isn't allowed on that network.".to_owned(),
            });
        }
        if self.requests.len() >= MAX_REQUESTS {
            return Err(format!("At most {MAX_REQUESTS} requests per call."));
        }
        self.requests.push(r);
        Ok(())
    }
}

impl wit::Host for State {}

impl host::Host for State {
    fn log(&mut self, level: wit::LogLevel, text: String) {
        let text: String = text.chars().take(1000).collect();
        self.log.push((level, text));
    }

    fn show(&mut self, network: NetworkId, buffer: String, text: String) {
        if self.requests.len() < MAX_REQUESTS && self.scope.allows(network, show_buffer(&buffer)) {
            self.requests.push(Request::Show {
                network,
                buffer,
                text,
            });
        }
    }

    fn send_message(
        &mut self,
        network: NetworkId,
        target: String,
        text: String,
    ) -> Result<(), String> {
        let r = Request::Send {
            network,
            target,
            text,
            notice: false,
        };
        self.push(Permission::MessagesSend, r)
    }

    fn send_notice(
        &mut self,
        network: NetworkId,
        target: String,
        text: String,
    ) -> Result<(), String> {
        let r = Request::Send {
            network,
            target,
            text,
            notice: true,
        };
        self.push(Permission::MessagesSend, r)
    }

    fn send_raw(&mut self, network: NetworkId, line: String) -> Result<(), String> {
        self.push(Permission::IrcRaw, Request::Raw { network, line })
    }

    fn storage_get(&mut self, key: String) -> Result<Option<String>, String> {
        self.allowed(Permission::Storage)?;
        check_key(&key)?;
        self.env.storage_get(&self.id, &key)
    }

    fn storage_set(&mut self, key: String, value: Option<String>) -> Result<(), String> {
        self.allowed(Permission::Storage)?;
        check_key(&key)?;
        if value.as_ref().is_some_and(|v| v.len() > MAX_VALUE) {
            return Err(format!("Values can be at most {MAX_VALUE} bytes."));
        }
        self.env.storage_set(&self.id, &key, value.as_deref())
    }
}

/// Where a `show` lands: an empty buffer is the server buffer.
fn show_buffer(buffer: &str) -> &str {
    if buffer.is_empty() {
        SERVER_BUFFER
    } else {
        buffer
    }
}

fn check_key(key: &str) -> Result<(), String> {
    if key.is_empty() || key.len() > MAX_KEY {
        return Err(format!("Keys must be 1 to {MAX_KEY} bytes."));
    }
    Ok(())
}

struct Running {
    store: Store<State>,
    plugin: Plugin,
}

struct Entry {
    dir: PathBuf,
    manifest: Result<Manifest, String>,
    granted: Vec<Permission>,
    scope: Scope,
    running: Option<Running>,
    /// Why it couldn't start or stopped.
    problem: Option<String>,
    log: VecDeque<String>,
}

impl Entry {
    fn info(&self, id: &str) -> PluginInfo {
        let manifest = self.manifest.as_ref().ok().cloned();
        let status = if self.running.is_some() {
            Status::On
        } else if self.problem.is_some() || manifest.is_none() {
            Status::Failed
        } else if !self.granted.is_empty() && !self.covers() {
            Status::NeedsApproval
        } else {
            Status::Off
        };
        PluginInfo {
            id: id.to_owned(),
            status,
            granted: self.granted.clone(),
            scope: self.scope.clone(),
            problem: match &self.manifest {
                Err(e) => Some(e.clone()),
                Ok(_) => self.problem.clone(),
            },
            log: self.log.iter().cloned().collect(),
            manifest,
        }
    }

    /// Whether what's granted covers what the manifest asks for.
    fn covers(&self) -> bool {
        self.manifest
            .as_ref()
            .is_ok_and(|m| m.permissions.iter().all(|p| self.granted.contains(p)))
    }

    fn has(&self, p: Permission) -> bool {
        self.running.is_some() && self.granted.contains(&p)
    }

    fn set_scope(&mut self, scope: Scope) {
        if let Some(r) = &mut self.running {
            r.store.data_mut().scope = scope.clone();
        }
        self.scope = scope;
    }
}

struct Worker {
    engine: Engine,
    linker: Linker<State>,
    dir: Option<PathBuf>,
    env: Arc<dyn HostEnv>,
    plugins: BTreeMap<String, Entry>,
}

impl Worker {
    fn new(dir: Option<PathBuf>, env: Arc<dyn HostEnv>) -> wasmtime::Result<Self> {
        let mut config = Config::new();
        config.consume_fuel(true);
        let engine = Engine::new(&config)?;
        let mut linker = Linker::new(&engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
        Plugin::add_to_linker::<_, HasSelf<_>>(&mut linker, |s| s)?;
        let mut worker = Self {
            engine,
            linker,
            dir,
            env,
            plugins: BTreeMap::new(),
        };
        worker.scan();
        Ok(worker)
    }

    fn run(mut self, rx: mpsc::Receiver<Job>) {
        while let Ok(job) = rx.recv() {
            match job {
                Job::Scan(r) => {
                    self.scan();
                    let _ = r.send(self.list());
                }
                Job::List(r) => {
                    let _ = r.send(self.list());
                }
                Job::Enable(id, granted, r) => {
                    let _ = r.send(self.enable(&id, granted));
                }
                Job::Disable(id, r) => {
                    let _ = r.send(self.disable(&id));
                }
                Job::SetScope(id, scope, r) => {
                    let _ = r.send(match self.plugins.get_mut(&id) {
                        Some(e) => {
                            e.set_scope(scope.normalized());
                            Ok(e.info(&id))
                        }
                        None => Err(format!("There's no plugin called {id}.")),
                    });
                }
                Job::Message(m) => self.message(&m),
                Job::Command(c, name, args, r) => {
                    let _ = r.send(self.command(&c, &name, &args));
                }
                Job::Outgoing(c, target, text, r) => {
                    let _ = r.send(self.outgoing(&c, &target, text));
                }
            }
        }
    }

    fn list(&self) -> Vec<PluginInfo> {
        self.plugins.iter().map(|(id, e)| e.info(id)).collect()
    }

    fn scan(&mut self) {
        let Some(dir) = &self.dir else { return };
        let mut found = BTreeMap::new();
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(id) = plugin_id(&path) else { continue };
                let manifest = std::fs::read_to_string(path.join("plugin.json"))
                    .map_err(|e| format!("Couldn't read plugin.json: {e}"))
                    .and_then(|json| Manifest::parse(&json));
                found.insert(id, (path, manifest));
            }
        }
        self.plugins.retain(|id, _| found.contains_key(id));
        for (id, (dir, manifest)) in found {
            match self.plugins.get_mut(&id) {
                // Running ones keep the manifest they started with.
                Some(e) if e.running.is_some() => {}
                Some(e) => {
                    e.manifest = manifest;
                    e.problem = None;
                }
                None => {
                    self.plugins.insert(
                        id,
                        Entry {
                            dir,
                            manifest,
                            granted: Vec::new(),
                            scope: Scope::Everywhere,
                            running: None,
                            problem: None,
                            log: VecDeque::new(),
                        },
                    );
                }
            }
        }
    }

    fn enable(&mut self, id: &str, mut granted: Vec<Permission>) -> Result<PluginInfo, String> {
        granted.sort();
        granted.dedup();
        let entry = self
            .plugins
            .get_mut(id)
            .ok_or_else(|| format!("There's no plugin called {id}."))?;
        entry.granted = granted;
        let manifest = entry.manifest.clone()?;
        if !entry.covers() {
            return Err(format!(
                "{} needs permissions that weren't granted.",
                manifest.name
            ));
        }
        entry.running = None;
        entry.problem = None;
        let started = start(&self.engine, &self.linker, &self.env, id, entry);
        match started {
            Ok(running) => entry.running = Some(running),
            Err(e) => {
                entry.problem = Some(e.clone());
                return Err(e);
            }
        }
        // init can make requests too.
        self.call(id, |p, s| {
            p.call_init(s).map(|r| r.map_err(|e| e.to_string()))
        })
        .ok_or_else(|| self.problem(id))?
        .map_err(|e| {
            self.stop(id, format!("Couldn't start: {e}"));
            self.problem(id)
        })?;
        Ok(self.plugins[id].info(id))
    }

    fn disable(&mut self, id: &str) -> Result<PluginInfo, String> {
        let entry = self
            .plugins
            .get_mut(id)
            .ok_or_else(|| format!("There's no plugin called {id}."))?;
        entry.running = None;
        entry.problem = None;
        entry.granted.clear();
        Ok(entry.info(id))
    }

    fn problem(&self, id: &str) -> String {
        self.plugins
            .get(id)
            .and_then(|e| e.problem.clone())
            .unwrap_or_else(|| "It stopped.".into())
    }

    fn stop(&mut self, id: &str, why: String) {
        if let Some(e) = self.plugins.get_mut(id) {
            tracing::warn!(plugin = id, "{why}");
            e.running = None;
            e.problem = Some(why);
        }
    }

    /// Calls into a running plugin with fresh fuel, then hands on what it
    /// asked for. `None` if it isn't running or failed (it's then stopped).
    fn call<T>(
        &mut self,
        id: &str,
        f: impl FnOnce(&Plugin, &mut Store<State>) -> wasmtime::Result<T>,
    ) -> Option<T> {
        let entry = self.plugins.get_mut(id)?;
        let running = entry.running.as_mut()?;
        let store = &mut running.store;
        let result = store
            .set_fuel(FUEL)
            .and_then(|()| f(&running.plugin, store));
        let state = store.data_mut();
        let requests = std::mem::take(&mut state.requests);
        for (level, text) in std::mem::take(&mut state.log) {
            match level {
                wit::LogLevel::Debug => tracing::debug!(plugin = id, "{text}"),
                wit::LogLevel::Info => tracing::info!(plugin = id, "{text}"),
                wit::LogLevel::Warn | wit::LogLevel::Error => {
                    tracing::warn!(plugin = id, "{text}");
                    if entry.log.len() == LOG_KEEP {
                        entry.log.pop_front();
                    }
                    entry.log.push_back(text);
                }
            }
        }
        match result {
            Ok(v) => {
                for r in requests {
                    self.env.request(id, r);
                }
                Some(v)
            }
            Err(e) => {
                let why = if store.get_fuel().is_ok_and(|f| f == 0) {
                    "Stopped: it ran too long without finishing.".to_owned()
                } else {
                    format!("Stopped after an error: {}", root_cause(&e))
                };
                self.stop(id, why);
                None
            }
        }
    }

    /// Running plugins with this permission that may act in `buffer`.
    fn running_with(&self, p: Permission, network: NetworkId, buffer: &str) -> Vec<String> {
        self.plugins
            .iter()
            .filter(|(_, e)| e.has(p) && e.scope.allows(network, buffer))
            .map(|(id, _)| id.clone())
            .collect()
    }

    fn message(&mut self, m: &Message) {
        let message = wit::Message {
            network: m.network,
            buffer: m.buffer.clone(),
            kind: match m.kind {
                MessageKind::Message => wit::MessageKind::Message,
                MessageKind::Notice => wit::MessageKind::Notice,
                MessageKind::Action => wit::MessageKind::Action,
            },
            nick: m.nick.clone(),
            text: m.text.clone(),
            own: m.own,
            highlight: m.highlight,
            time: m.time,
        };
        for id in self.running_with(Permission::MessagesRead, m.network, &m.buffer) {
            self.call(&id, |p, s| p.call_on_message(s, &message));
        }
    }

    fn command(&mut self, c: &Context, name: &str, args: &str) -> Option<Result<(), String>> {
        let (id, plugin_name) = self.plugins.iter().find_map(|(id, e)| {
            let m = e.manifest.as_ref().ok()?;
            m.commands
                .iter()
                .any(|cmd| cmd.name == name)
                .then(|| (id.clone(), m.name.clone()))
        })?;
        if self.plugins[&id].running.is_none() {
            return Some(Err(format!(
                "/{name} comes from the {plugin_name} plugin, which is turned off."
            )));
        }
        if !self.plugins[&id].scope.allows(c.network, &c.buffer) {
            return Some(Err(format!(
                "/{name} comes from the {plugin_name} plugin, which isn't allowed here. Settings → Plugins sets where it can act."
            )));
        }
        let context = wit::Context {
            network: c.network,
            buffer: c.buffer.clone(),
        };
        Some(
            self.call(&id, |p, s| p.call_on_command(s, &context, name, args))
                .unwrap_or_else(|| Err(self.problem(&id))),
        )
    }

    fn outgoing(&mut self, c: &Context, target: &str, mut text: String) -> Option<String> {
        let context = wit::Context {
            network: c.network,
            buffer: c.buffer.clone(),
        };
        // Where the text goes is what counts (/msg can send elsewhere).
        for id in self.running_with(Permission::MessagesTransform, c.network, target) {
            match self.call(&id, |p, s| p.call_on_outgoing(s, &context, target, &text)) {
                Some(wit::Outgoing::Keep) | None => {}
                Some(wit::Outgoing::Replace(new)) => text = new,
                Some(wit::Outgoing::Drop) => return None,
            }
        }
        Some(text)
    }
}

/// Compiles and instantiates a plugin in a fresh, empty sandbox.
fn start(
    engine: &Engine,
    linker: &Linker<State>,
    env: &Arc<dyn HostEnv>,
    id: &str,
    entry: &Entry,
) -> Result<Running, String> {
    let wasm = entry.dir.join("plugin.wasm");
    if !wasm.is_file() {
        return Err("plugin.wasm is missing.".into());
    }
    let component = Component::from_file(engine, &wasm)
        .map_err(|e| format!("plugin.wasm isn't a plugin: {}", root_cause(&e)))?;
    let state = State {
        id: id.to_owned(),
        granted: entry.granted.clone(),
        scope: entry.scope.clone(),
        env: env.clone(),
        // No files, network, environment or arguments.
        wasi: WasiCtxBuilder::new().build(),
        table: ResourceTable::new(),
        limits: StoreLimitsBuilder::new()
            .memory_size(MEMORY_LIMIT)
            .instances(16)
            .tables(64)
            .memories(4)
            .build(),
        requests: Vec::new(),
        log: Vec::new(),
    };
    let mut store = Store::new(engine, state);
    store.limiter(|s| &mut s.limits);
    store.set_fuel(FUEL).map_err(|e| e.to_string())?;
    let plugin = Plugin::instantiate(&mut store, &component, linker).map_err(|e| {
        format!(
            "Couldn't load it (built for another ircx?): {}",
            root_cause(&e)
        )
    })?;
    Ok(Running { store, plugin })
}

fn root_cause(e: &wasmtime::Error) -> String {
    let mut s = e.to_string();
    if let Some(cause) = e.chain().nth(1) {
        s = format!("{s}: {cause}");
    }
    s
}

/// A folder's name, if it can be a plugin.
fn plugin_id(path: &Path) -> Option<String> {
    if !path.is_dir() {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    let ok = !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    ok.then(|| name.to_owned())
}
