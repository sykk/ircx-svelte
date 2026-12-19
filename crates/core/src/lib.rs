//! The client core: owns saved networks, their connections and history, and
//! turns everything into a single stream of UI-friendly [`CoreEvent`]s.
//!
//! Frontends (the Tauri app, a CLI, tests) only talk to [`Core`]. Nothing
//! here knows about the UI toolkit, so the same core could later run headless
//! as an always-on daemon.

mod bouncer;
pub mod events;
pub mod input;
mod network;
mod plugins;
pub mod secrets;
pub mod settings;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub use chat_plugins::{
    CommandSpec, Manifest, Permission, Place as PluginPlace, PluginInfo, Scope as PluginScope,
    Status as PluginStatus,
};
pub use chat_store::{BufferInfo, StoredMessage};
use chat_store::{NewMessage, NewReaction, Store, StoreError};
pub use events::{
    CoreEvent, Line, LineKind, MultilineLimits, NetworkId, SERVER_BUFFER, Status, TypingState, User,
};
use irc_client::proto::casemap::CaseMapping;
use irc_client::proto::{Message, format, split};
use irc_client::{Client, Config, Event, Sasl};
use serde::Serialize;
pub use settings::{
    AppSettings, Appearance, DEFAULT_AWAY_MESSAGE, NetworkForm, NetworkInfo, NetworkSettings,
    NotifyLevel, NotifyRule, QuietHours,
};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

pub use crate::bouncer::BouncerNetworkForm;
use crate::input::Action;
use crate::network::{
    NetworkState, Resume, contains_word, iso_time, monitor_commands, server_line,
};
use crate::secrets::{KeyringSecrets, MemorySecrets, Secrets, sasl_key, server_key};

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("unknown network")]
    UnknownNetwork,
    #[error("not connected")]
    NotConnected,
    #[error("{0}")]
    Input(#[from] input::InputError),
    #[error("this needs a channel or private buffer")]
    NoTarget,
    #[error("invalid raw line: {0}")]
    BadRaw(String),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Store(#[from] StoreError),
    /// A plugin's /command failed; its message.
    #[error("{0}")]
    Plugin(String),
    #[error("internal error: {0}")]
    Internal(String),
}

pub type Result<T> = std::result::Result<T, CoreError>;

/// How many events a slow subscriber can fall behind before it misses some.
const EVENT_BUFFER: usize = 8192;
/// Longest wait between reconnect attempts.
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// Most older messages asked for at once (servers cap it too, often at 100+).
const OLDER_MAX: usize = 100;
/// Buffer keys in the database are folded with RFC 1459 rules everywhere, so
/// they don't depend on a server's CASEMAPPING being known yet.
const STORE_CASEMAP: CaseMapping = CaseMapping::Rfc1459;

/// Batch reference tags we send; unique per process is unique per connection.
static BATCH_REF: AtomicU64 = AtomicU64::new(1);

/// Splits text into the messages of one multiline batch: each line, and
/// long lines in `budget`-sized pieces (continuations marked to join without
/// a line break). Blank lines at the ends are dropped, blank lines inside
/// kept. `None` if it fits in one ordinary message, or exceeds the limits.
fn multiline_pieces(
    text: &str,
    budget: usize,
    limits: MultilineLimits,
) -> Option<Vec<(String, bool)>> {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.iter().position(|l| !l.trim().is_empty())?;
    let end = lines.iter().rposition(|l| !l.trim().is_empty())?;
    let mut pieces = Vec::new();
    for line in &lines[start..=end] {
        if line.is_empty() {
            pieces.push((String::new(), false));
            continue;
        }
        for (i, piece) in split::split_text_exact(line, budget)
            .into_iter()
            .enumerate()
        {
            pieces.push((piece, i > 0));
        }
    }
    let bytes: usize = pieces
        .iter()
        .enumerate()
        .map(|(i, (p, concat))| p.len() + usize::from(i > 0 && !concat))
        .sum();
    (pieces.len() > 1 && pieces.len() <= limits.max_lines && bytes <= limits.max_bytes)
        .then_some(pieces)
}

/// Removes IRC formatting codes (for plain-text frontends).
pub fn strip_formatting(text: &str) -> String {
    format::strip(text)
}

/// The case-folded form of a buffer name, as used in storage and by the UI.
pub fn buffer_key(name: &str) -> String {
    STORE_CASEMAP.fold(name)
}

/// Everything a frontend needs to draw its first screen.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub networks: Vec<NetworkSnapshot>,
    /// Buffers with history that weren't closed.
    pub buffers: Vec<BufferInfo>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkSnapshot {
    #[serde(flatten)]
    pub info: NetworkInfo,
    pub status: Status,
    pub nick: Option<String>,
    /// The name the server reported (NETWORK=), if any.
    pub server_name: Option<String>,
    pub joined: Vec<String>,
    /// Watched nicks currently online (MONITOR).
    pub online: Vec<String>,
    /// The connection lets us reply to messages (`+draft/reply`).
    pub replies: bool,
    /// The connection lets us react to messages (`+draft/react`).
    pub reactions: bool,
    /// The connection carries typing notifications (`+typing`).
    pub typing: bool,
    /// Messages can be deleted (`draft/message-redaction`).
    pub redaction: bool,
    /// Several lines go as one message (`draft/multiline`), within these limits.
    pub multiline: Option<MultilineLimits>,
    /// A soju account that can add and change networks right now.
    pub bouncer: bool,
    /// The server has you marked away.
    pub away: bool,
}

struct Net {
    settings: NetworkSettings,
    status: Status,
    nick: Option<String>,
    server_name: Option<String>,
    joined: Vec<String>,
    /// Watched nicks known to be online on the current connection.
    online: Vec<String>,
    /// The server syncs read markers (`draft/read-marker` enabled).
    read_markers: bool,
    /// The server offers chat history (`chathistory`).
    chathistory: bool,
    /// Requests for older history awaiting their batch: buffer key → limit.
    older: HashMap<String, usize>,
    /// Replies and reactions get through (see `CoreEvent::Features`).
    replies: bool,
    reactions: bool,
    typing: bool,
    redaction: bool,
    multiline: Option<MultilineLimits>,
    /// Connected as a soju account that manages its networks.
    bouncer: bool,
    client: Option<Client>,
    /// Set while a connection task runs; cancelling stops reconnects.
    cancel: Option<CancellationToken>,
    /// The server has you marked away (RPL_NOWAWAY / RPL_UNAWAY).
    away: bool,
    /// The reason from your own /away. Auto-away leaves it alone, and it's
    /// sent again after reconnecting.
    manual_away: Option<String>,
    /// Auto-away is set on the current connection.
    auto_away: bool,
    /// Away replies not to show: the ones auto-away (or a reconnect) caused.
    quiet_away: u8,
}

/// When you last used ircx, for auto-away.
struct Activity {
    last: Instant,
    /// Idle for longer than the "away after" setting.
    idle: bool,
}

#[derive(Clone)]
pub struct Core {
    inner: Arc<Inner>,
}

struct Inner {
    events: broadcast::Sender<CoreEvent>,
    store: Store,
    secrets: Arc<dyn Secrets>,
    networks: Mutex<HashMap<NetworkId, Net>>,
    app: Mutex<AppSettings>,
    plugins: chat_plugins::PluginHost,
    plugins_dir: Option<PathBuf>,
    activity: Mutex<Activity>,
}

impl Core {
    /// Opens the core with its database in `data_dir` and passwords in the OS keyring.
    pub fn open(data_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(data_dir).map_err(|e| {
            CoreError::Internal(format!("can't create {}: {e}", data_dir.display()))
        })?;
        let db = data_dir.join("ircx.db");
        migrate_legacy_db(data_dir, &db);
        let store = Store::open(&db)?;
        let plugins = data_dir.join("plugins");
        if let Err(e) = std::fs::create_dir_all(&plugins) {
            tracing::warn!(error = %e, "couldn't create the plugins folder");
        }
        Self::with_plugins(
            store,
            Arc::new(KeyringSecrets::new("ircx").with_legacy_service("ircclient")),
            Some(plugins),
        )
    }

    /// A core with nothing saved to disk, for tests and the CLI.
    pub fn in_memory() -> Self {
        let store = Store::in_memory().expect("in-memory database");
        Self::with(store, Arc::new(MemorySecrets::default())).expect("in-memory core")
    }

    pub fn with(store: Store, secrets: Arc<dyn Secrets>) -> Result<Self> {
        Self::with_plugins(store, secrets, None)
    }

    /// Like [`Core::with`], with plugins from `plugins_dir`.
    pub fn with_plugins(
        store: Store,
        secrets: Arc<dyn Secrets>,
        plugins_dir: Option<PathBuf>,
    ) -> Result<Self> {
        let mut networks = HashMap::new();
        for (id, json) in store.networks()? {
            match serde_json::from_str::<NetworkSettings>(&json) {
                Ok(settings) => {
                    networks.insert(NetworkId(id), Net::new(settings));
                }
                Err(e) => {
                    tracing::warn!(network = id, error = %e, "skipping network with unreadable settings")
                }
            }
        }
        let app = match store.setting(APP_SETTINGS_KEY)? {
            Some(json) => serde_json::from_str::<AppSettings>(&json).unwrap_or_else(|e| {
                tracing::warn!(error = %e, "unreadable app settings; using defaults");
                AppSettings::default()
            }),
            None => AppSettings::default(),
        };
        let (events, _) = broadcast::channel(EVENT_BUFFER);
        let (plugins, requests) = plugins::start(&store, plugins_dir.clone());
        let inner = Arc::new(Inner {
            events,
            store,
            secrets,
            networks: Mutex::new(networks),
            app: Mutex::new(app),
            plugins,
            plugins_dir,
            activity: Mutex::new(Activity {
                last: Instant::now(),
                idle: false,
            }),
        });
        plugins::serve_requests(Arc::downgrade(&inner), requests);
        Ok(Self { inner })
    }

    pub fn app_settings(&self) -> AppSettings {
        self.inner.app.lock().unwrap().clone()
    }

    /// Saves app-wide settings and returns them as stored (cleaned up).
    /// Saves app settings, except the appearance (see [`Core::set_appearance`]),
    /// which a page holding an older copy must not undo.
    pub fn set_app_settings(&self, mut settings: AppSettings) -> Result<AppSettings> {
        let current = self.inner.app.lock().unwrap().clone();
        settings.appearance = current.appearance;
        settings.notify_rules = current.notify_rules;
        self.save_app_settings(settings)
    }

    /// Sets how much a conversation (or with `buffer: None`, a whole network)
    /// may interrupt you; `level: None` goes back to the defaults.
    pub fn set_notify_level(
        &self,
        network: NetworkId,
        buffer: Option<&str>,
        level: Option<NotifyLevel>,
    ) -> Result<AppSettings> {
        if !self.nets().contains_key(&network) {
            return Err(CoreError::UnknownNetwork);
        }
        let buffer = buffer.map(str::trim).filter(|b| !b.is_empty());
        if buffer == Some(SERVER_BUFFER) {
            return Err(CoreError::Invalid(
                "The server buffer never notifies; set the network's level instead".into(),
            ));
        }
        let key = buffer.map(buffer_key);
        let mut settings = self.app_settings();
        settings
            .notify_rules
            .retain(|r| r.network != network || r.buffer.as_deref().map(buffer_key) != key);
        if let Some(level) = level {
            settings.notify_rules.push(NotifyRule {
                network,
                buffer: buffer.map(str::to_owned),
                level,
            });
        }
        self.save_app_settings(settings)
    }

    /// Saves how the window looks.
    pub fn set_appearance(&self, appearance: Appearance) -> Result<Appearance> {
        let mut settings = self.inner.app.lock().unwrap().clone();
        settings.appearance = appearance;
        Ok(self.save_app_settings(settings)?.appearance)
    }

    fn save_app_settings(&self, settings: AppSettings) -> Result<AppSettings> {
        let settings = settings.normalized();
        let json =
            serde_json::to_string(&settings).map_err(|e| CoreError::Internal(e.to_string()))?;
        self.inner.store.set_setting(APP_SETTINGS_KEY, &json)?;
        *self.inner.app.lock().unwrap() = settings.clone();
        Ok(settings)
    }

    /// Notes that you used ircx: typed, clicked, scrolled or came back to
    /// the window. Coming back from auto-away tells the networks.
    pub fn activity(&self) {
        let was_idle = {
            let mut a = self.inner.activity.lock().unwrap();
            a.last = Instant::now();
            std::mem::replace(&mut a.idle, false)
        };
        if was_idle {
            self.set_auto_away(false);
        }
    }

    /// Goes auto-away once you've been idle for the "away after" time, and
    /// comes back if that's turned off. Call it every few seconds.
    pub fn check_idle(&self) {
        self.check_idle_at(Instant::now());
    }

    /// [`Core::check_idle`] as of `now`.
    pub fn check_idle_at(&self, now: Instant) {
        let after = self.inner.app.lock().unwrap().away_after;
        let change = {
            let mut a = self.inner.activity.lock().unwrap();
            let idle = after.is_some_and(|minutes| {
                now.saturating_duration_since(a.last)
                    >= Duration::from_secs(u64::from(minutes) * 60)
            });
            (idle != a.idle).then(|| {
                a.idle = idle;
                idle
            })
        };
        if let Some(idle) = change {
            self.set_auto_away(idle);
        }
    }

    /// Whether auto-away is on (you've been idle long enough).
    pub fn is_idle(&self) -> bool {
        self.inner.activity.lock().unwrap().idle
    }

    /// Tells connected networks you're away (or back), except where you
    /// set away yourself.
    fn set_auto_away(&self, away: bool) {
        let ids: Vec<NetworkId> = self.nets().keys().copied().collect();
        for id in ids {
            let _ = self.with_net(id, |n| {
                let Some(client) = n.client.clone() else {
                    return;
                };
                if away && n.manual_away.is_none() && !n.auto_away {
                    let reason = n
                        .settings
                        .away_message
                        .clone()
                        .unwrap_or_else(|| DEFAULT_AWAY_MESSAGE.to_owned());
                    if client.send(Message::new("AWAY", [reason])).is_ok() {
                        n.auto_away = true;
                        n.quiet_away += 1;
                    }
                } else if !away && n.auto_away {
                    n.auto_away = false;
                    if client
                        .send(Message::new("AWAY", Vec::<String>::new()))
                        .is_ok()
                    {
                        n.quiet_away += 1;
                    }
                }
            });
        }
    }

    /// After (re)connecting the server has forgotten you were away: say so again.
    fn away_after_registering(&self, id: NetworkId, client: &Client) {
        let idle = self.is_idle();
        let _ = self.with_net(id, |n| {
            let reason = match &n.manual_away {
                Some(reason) => reason.clone(),
                None if idle => n
                    .settings
                    .away_message
                    .clone()
                    .unwrap_or_else(|| DEFAULT_AWAY_MESSAGE.to_owned()),
                None => return,
            };
            if client.send(Message::new("AWAY", [reason])).is_ok() {
                n.auto_away = n.manual_away.is_none();
                n.quiet_away += 1;
            }
        });
    }

    /// Starts or stops watching `nick` with MONITOR on this network.
    pub fn set_watched(&self, id: NetworkId, nick: &str, watch: bool) -> Result<()> {
        let nick = nick.trim();
        if nick.is_empty() || nick.contains([' ', ',']) {
            return Err(CoreError::Invalid("That isn't a nickname".into()));
        }
        let key = buffer_key(nick);
        let (old, new, client) = self.with_net(id, |n| {
            let old = n.settings.monitor.clone();
            n.settings.monitor.retain(|m| buffer_key(m) != key);
            if watch {
                n.settings.monitor.push(nick.to_owned());
            } else {
                n.online.retain(|o| buffer_key(o) != key);
            }
            (old, n.settings.monitor.clone(), n.client.clone())
        })?;
        self.save_settings(id)?;
        if let Some(client) = client {
            self.send_monitor_changes(&client, &old, &new);
        }
        if !watch && old.iter().any(|m| buffer_key(m) == key) {
            self.emit(CoreEvent::Presence {
                network: id,
                nick: nick.to_owned(),
                online: false,
            });
        }
        self.emit_network_updated(id);
        Ok(())
    }

    /// Receives every event from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<CoreEvent> {
        self.inner.events.subscribe()
    }

    fn emit(&self, event: CoreEvent) {
        // An error only means nobody is listening right now.
        let _ = self.inner.events.send(event);
    }

    fn nets(&self) -> std::sync::MutexGuard<'_, HashMap<NetworkId, Net>> {
        self.inner
            .networks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn with_net<T>(&self, id: NetworkId, f: impl FnOnce(&mut Net) -> T) -> Result<T> {
        self.nets()
            .get_mut(&id)
            .map(f)
            .ok_or(CoreError::UnknownNetwork)
    }

    // ---- secrets (may block, so they run off the async runtime) ----

    async fn secret(&self, key: String) -> Option<String> {
        let secrets = self.inner.secrets.clone();
        match tokio::task::spawn_blocking(move || secrets.get(&key)).await {
            Ok(Ok(v)) => v,
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "couldn't read password from the keyring");
                None
            }
            Err(_) => None,
        }
    }

    /// Applies a password change from a form. Errors are reported in the
    /// network's server buffer rather than failing the whole save.
    async fn store_secret(&self, id: NetworkId, key: String, value: Option<String>) {
        let Some(value) = value else { return };
        let secrets = self.inner.secrets.clone();
        let result = tokio::task::spawn_blocking(move || {
            if value.is_empty() {
                secrets.delete(&key)
            } else {
                secrets.set(&key, &value)
            }
        })
        .await;
        if let Ok(Err(e)) = result {
            self.emit(server_line(
                id,
                LineKind::Error,
                format!("Couldn't save the password to the system keyring ({e}). It will be used until you quit, but not remembered."),
            ));
        }
    }

    async fn info(&self, id: NetworkId) -> Result<NetworkInfo> {
        let settings = self.with_net(id, |n| n.settings.clone())?;
        Ok(NetworkInfo {
            id,
            settings,
            has_sasl_password: self.secret(sasl_key(id)).await.is_some(),
            has_server_password: self.secret(server_key(id)).await.is_some(),
        })
    }

    // ---- networks ----

    pub async fn snapshot(&self) -> Result<Snapshot> {
        let mut ids: Vec<NetworkId> = self.nets().keys().copied().collect();
        ids.sort();
        let mut networks = Vec::new();
        for id in ids {
            let info = self.info(id).await?;
            let (
                status,
                nick,
                server_name,
                joined,
                online,
                replies,
                reactions,
                typing,
                redaction,
                multiline,
                bouncer,
                away,
            ) = self.with_net(id, |n| {
                (
                    n.status.clone(),
                    n.nick.clone(),
                    n.server_name.clone(),
                    n.joined.clone(),
                    n.online.clone(),
                    n.replies,
                    n.reactions,
                    n.typing,
                    n.redaction,
                    n.multiline,
                    n.bouncer,
                    n.away,
                )
            })?;
            networks.push(NetworkSnapshot {
                info,
                status,
                nick,
                server_name,
                joined,
                online,
                replies,
                reactions,
                typing,
                redaction,
                multiline,
                bouncer,
                away,
            });
        }
        let store = self.inner.store.clone();
        let buffers = tokio::task::spawn_blocking(move || store.open_buffers())
            .await
            .map_err(|e| CoreError::Internal(e.to_string()))??;
        Ok(Snapshot { networks, buffers })
    }

    pub async fn add_network(&self, form: NetworkForm) -> Result<NetworkInfo> {
        let mut settings = validate(form.settings)?;
        settings.bouncer = None; // only the bouncer creates those
        let json =
            serde_json::to_string(&settings).map_err(|e| CoreError::Internal(e.to_string()))?;
        let id = NetworkId(self.inner.store.add_network(&json)?);
        let autoconnect = settings.autoconnect;
        self.nets().insert(id, Net::new(settings));
        self.store_secret(id, sasl_key(id), form.sasl_password)
            .await;
        self.store_secret(id, server_key(id), form.server_password)
            .await;
        let info = self.info(id).await?;
        self.emit(CoreEvent::NetworkUpdated {
            network: info.clone(),
        });
        if autoconnect {
            self.connect(id)?;
        }
        Ok(info)
    }

    /// Saves new settings. A running connection keeps its old settings until
    /// it reconnects.
    pub async fn update_network(&self, id: NetworkId, form: NetworkForm) -> Result<NetworkInfo> {
        let mut settings = validate(form.settings)?;
        let (old_monitor, client) = self.with_net(id, |n| {
            bouncer::keep_link(&n.settings, &mut settings);
            let old = std::mem::replace(&mut n.settings, settings.clone()).monitor;
            (old, n.client.clone())
        })?;
        self.save_settings(id)?;
        if let Some(client) = client {
            self.send_monitor_changes(&client, &old_monitor, &settings.monitor);
        }
        self.store_secret(id, sasl_key(id), form.sasl_password)
            .await;
        self.store_secret(id, server_key(id), form.server_password)
            .await;
        let info = self.info(id).await?;
        self.emit(CoreEvent::NetworkUpdated {
            network: info.clone(),
        });
        Ok(info)
    }

    /// Disconnects and deletes a network, its history and its passwords.
    /// A bouncer account takes its networks with it. A bouncer network is
    /// deleted on the bouncer, and goes once the bouncer confirms.
    pub async fn remove_network(&self, id: NetworkId) -> Result<()> {
        if self.with_net(id, |n| n.settings.bouncer.is_some())? {
            return self.bouncer_delete(id);
        }
        for child in self.bouncer_networks(id).into_values() {
            self.remove_local(child).await?;
        }
        self.remove_local(id).await
    }

    async fn remove_local(&self, id: NetworkId) -> Result<()> {
        let _ = self.disconnect(id, None);
        self.nets().remove(&id).ok_or(CoreError::UnknownNetwork)?;
        let store = self.inner.store.clone();
        tokio::task::spawn_blocking(move || store.remove_network(id.0))
            .await
            .map_err(|e| CoreError::Internal(e.to_string()))??;
        self.store_secret(id, sasl_key(id), Some(String::new()))
            .await;
        self.store_secret(id, server_key(id), Some(String::new()))
            .await;
        self.plugins_forget_network(id);
        let mut settings = self.app_settings();
        if settings.notify_rules.iter().any(|r| r.network == id) {
            settings.notify_rules.retain(|r| r.network != id);
            if let Err(e) = self.save_app_settings(settings) {
                tracing::warn!(error = %e, "couldn't forget the network's notification levels");
            }
        }
        self.emit(CoreEvent::NetworkRemoved { network: id });
        Ok(())
    }

    /// Tells the server about changes to the MONITOR list.
    fn send_monitor_changes(&self, client: &Client, old: &[String], new: &[String]) {
        let missing = |a: &[String], b: &[String]| -> Vec<String> {
            a.iter()
                .filter(|x| !b.iter().any(|y| buffer_key(x) == buffer_key(y)))
                .cloned()
                .collect()
        };
        for m in monitor_commands('-', &missing(old, new))
            .into_iter()
            .chain(monitor_commands('+', &missing(new, old)))
        {
            let _ = client.send(m);
        }
    }

    /// Trusts the certificate with this SHA-256 fingerprint for the network
    /// (even though normal verification rejects it), then connects.
    pub async fn trust_certificate(&self, id: NetworkId, fingerprint: &str) -> Result<()> {
        let pin = fingerprint.replace(':', "").to_ascii_lowercase();
        if pin.len() != 64 || !pin.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(CoreError::Invalid(
                "That isn't a SHA-256 fingerprint".into(),
            ));
        }
        self.with_net(id, |n| n.settings.tls_pin = Some(pin))?;
        self.save_settings(id)?;
        let info = self.info(id).await?;
        self.emit(CoreEvent::NetworkUpdated { network: info });
        self.connect(id)
    }

    /// Where each stored buffer's chat history resumes, and the open private
    /// buffers to fetch history for, for a new connection to `id`.
    async fn history_resume_points(&self, id: NetworkId) -> (HashMap<String, Resume>, Vec<String>) {
        let store = self.inner.store.clone();
        let found = tokio::task::spawn_blocking(move || {
            let latest = store.latest_per_buffer(id.0)?;
            let open = store.open_buffers()?;
            Ok::<_, StoreError>((latest, open))
        })
        .await;
        match found {
            Ok(Ok((latest, open))) => {
                let resume = latest
                    .into_iter()
                    .map(|(key, (time, msgid))| (key, Resume { time, msgid }))
                    .collect();
                let queries = open
                    .into_iter()
                    .filter(|b| b.network == id.0 && !b.name.starts_with(['#', '&', '!', '+']))
                    .map(|b| b.name)
                    .collect();
                (resume, queries)
            }
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "couldn't read where history resumes");
                (HashMap::new(), Vec::new())
            }
            Err(e) => {
                tracing::warn!(error = %e, "couldn't read where history resumes");
                (HashMap::new(), Vec::new())
            }
        }
    }

    fn emit_network_updated(&self, id: NetworkId) {
        let core = self.clone();
        tokio::spawn(async move {
            if let Ok(info) = core.info(id).await {
                core.emit(CoreEvent::NetworkUpdated { network: info });
            }
        });
    }

    fn save_settings(&self, id: NetworkId) -> Result<()> {
        let settings = self.with_net(id, |n| n.settings.clone())?;
        let json =
            serde_json::to_string(&settings).map_err(|e| CoreError::Internal(e.to_string()))?;
        self.inner.store.update_network(id.0, &json)?;
        Ok(())
    }

    /// Connects every network marked to connect on startup.
    pub fn start(&self) {
        let ids: Vec<NetworkId> = self
            .nets()
            .iter()
            .filter(|(_, n)| n.settings.autoconnect)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            let _ = self.connect(id);
        }
    }

    /// Starts connecting in the background, reconnecting automatically if the
    /// connection drops, until [`Core::disconnect`]. Does nothing if already
    /// connecting or connected. Must be called inside a Tokio runtime.
    pub fn connect(&self, id: NetworkId) -> Result<()> {
        let cancel = CancellationToken::new();
        let started = self.with_net(id, |n| {
            if n.cancel.is_some() {
                return false;
            }
            n.cancel = Some(cancel.clone());
            true
        })?;
        if started {
            let core = self.clone();
            tokio::spawn(async move { core.run_network(id, cancel).await });
        }
        Ok(())
    }

    /// Sends QUIT and stops reconnecting.
    pub fn disconnect(&self, id: NetworkId, reason: Option<&str>) -> Result<()> {
        let (client, cancel) = self.with_net(id, |n| (n.client.clone(), n.cancel.clone()))?;
        if let Some(cancel) = cancel {
            cancel.cancel();
        }
        if let Some(client) = client {
            let _ = client.quit(reason);
        }
        Ok(())
    }

    /// Disconnects everything and writes pending history. Call before exiting.
    pub async fn shutdown(&self) {
        let ids: Vec<NetworkId> = self.nets().keys().copied().collect();
        for id in ids {
            let _ = self.disconnect(id, Some("Closing"));
        }
        // Give QUITs a moment to go out.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let store = self.inner.store.clone();
        let _ = tokio::task::spawn_blocking(move || store.flush()).await;
    }

    async fn run_network(self, id: NetworkId, cancel: CancellationToken) {
        let mut attempt: u32 = 0;
        loop {
            let Ok(settings) = self.with_net(id, |n| n.settings.clone()) else {
                break;
            };
            let config = self.build_config(id, &settings).await;
            self.process(
                id,
                CoreEvent::Status {
                    network: id,
                    status: Status::Connecting,
                },
            );
            self.process(
                id,
                server_line(
                    id,
                    LineKind::Server,
                    format!(
                        "Connecting to {}:{}{}…",
                        settings.host,
                        settings.port,
                        if settings.tls { " (TLS)" } else { "" }
                    ),
                ),
            );

            let (resume, queries) = self.history_resume_points(id).await;
            let mut sts_port = None;
            let connected = tokio::select! {
                _ = cancel.cancelled() => break,
                result = Client::connect(config) => result,
            };
            match connected {
                Ok((client, mut events)) => {
                    let _ = self.with_net(id, |n| n.client = Some(client.clone()));
                    let mut state = NetworkState::new(id, settings.nick.clone())
                        .with_monitor(settings.monitor.clone())
                        .with_history(resume, queries);
                    while let Some(event) = events.recv().await {
                        match &event {
                            Event::Registered { .. } => {
                                attempt = 0;
                                self.away_after_registering(id, &client);
                            }
                            Event::StsUpgrade { port } => sts_port = Some(*port),
                            Event::CapsEnabled(caps) | Event::CapsDisabled(caps) => {
                                let on = matches!(event, Event::CapsEnabled(_));
                                let has = |name: &str| caps.iter().any(|c| c == name);
                                let _ = self.with_net(id, |n| {
                                    if has("draft/read-marker") {
                                        n.read_markers = on;
                                    }
                                    if has("chathistory") || has("draft/chathistory") {
                                        n.chathistory = on;
                                    }
                                });
                            }
                            _ => {}
                        }
                        for e in state.handle(event) {
                            self.process(id, e);
                        }
                        for update in state.take_bouncer_updates() {
                            self.apply_bouncer(id, update).await;
                        }
                        for (target, count) in state.take_history_ends() {
                            self.older_history_ended(id, &target, count, true);
                        }
                        for m in state.take_outgoing() {
                            let _ = client.send(m);
                        }
                    }
                    // Older history still on its way won't come now.
                    let waiting: Vec<String> = self
                        .with_net(id, |n| n.older.keys().cloned().collect())
                        .unwrap_or_default();
                    for buffer in waiting {
                        self.older_history_ended(id, &buffer, 0, false);
                    }
                    let _ = self.with_net(id, |n| {
                        n.client = None;
                        n.away = false;
                        n.auto_away = false;
                        n.quiet_away = 0;
                        n.chathistory = false;
                        n.read_markers = false;
                        n.replies = false;
                        n.reactions = false;
                        n.typing = false;
                        n.redaction = false;
                        n.multiline = None;
                        n.bouncer = false;
                    });
                }
                Err(irc_client::Error::UntrustedCert {
                    fingerprint,
                    reason,
                }) => {
                    // Retrying won't help; the user has to decide whether to trust it.
                    let error = format!("The server's certificate isn't trusted ({reason})");
                    self.process(
                        id,
                        server_line(
                            id,
                            LineKind::Error,
                            format!(
                                "{error}. SHA-256 fingerprint: {}",
                                pretty_fingerprint(&fingerprint)
                            ),
                        ),
                    );
                    self.process(
                        id,
                        CoreEvent::Status {
                            network: id,
                            status: Status::Disconnected { error: Some(error) },
                        },
                    );
                    self.emit(CoreEvent::UntrustedCertificate {
                        network: id,
                        fingerprint,
                        reason,
                    });
                    break;
                }
                Err(e) => {
                    let error = e.to_string();
                    self.process(
                        id,
                        server_line(id, LineKind::Error, format!("Couldn't connect: {error}")),
                    );
                    self.process(
                        id,
                        CoreEvent::Status {
                            network: id,
                            status: Status::Disconnected { error: Some(error) },
                        },
                    );
                }
            }

            if let Some(port) = sts_port {
                // Remember the policy: from now on this network uses TLS.
                let _ = self.with_net(id, |n| {
                    n.settings.tls = true;
                    n.settings.port = port;
                });
                let _ = self.save_settings(id);
                if let Ok(info) = self.info(id).await {
                    self.emit(CoreEvent::NetworkUpdated { network: info });
                }
                continue;
            }
            if cancel.is_cancelled() {
                break;
            }
            attempt += 1;
            let delay = backoff(attempt);
            self.process(
                id,
                CoreEvent::Status {
                    network: id,
                    status: Status::Reconnecting {
                        attempt,
                        delay_ms: delay.as_millis() as u64,
                    },
                },
            );
            self.process(
                id,
                server_line(
                    id,
                    LineKind::Server,
                    format!("Reconnecting in {}s…", delay.as_secs().max(1)),
                ),
            );
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep(delay) => {}
            }
        }
        let still_listed = self
            .with_net(id, |n| {
                n.cancel = None;
                n.client = None;
                !matches!(n.status, Status::Disconnected { .. })
            })
            .unwrap_or(false);
        if still_listed {
            self.process(
                id,
                CoreEvent::Status {
                    network: id,
                    status: Status::Disconnected { error: None },
                },
            );
        }
    }

    async fn build_config(&self, id: NetworkId, s: &NetworkSettings) -> Config {
        // A bouncer network logs in as its account, then binds to itself.
        let (login_id, login) = self.login_for(s).unwrap_or_else(|| (id, s.clone()));
        let mut config = self.login_config(login_id, &login).await;
        config.nick = s.nick.clone();
        if let Some(link) = &s.bouncer {
            config.bouncer_network = Some(link.netid.clone());
            config.channels.clear(); // the bouncer rejoins them
        }
        config
    }

    async fn login_config(&self, id: NetworkId, s: &NetworkSettings) -> Config {
        let mut config = Config::new(s.host.clone(), s.port, s.tls, s.nick.clone());
        config.tls_verify = s.tls_verify;
        config.tls_pin = s.tls_pin.clone();
        config.client_cert = s.client_cert.as_ref().map(Into::into);
        config.username = s.username.clone();
        config.realname = s.realname.clone();
        config.channels = s.channels.clone();
        config.server_password = self.secret(server_key(id)).await.map(Into::into);
        if let Some(username) = &s.sasl_username
            && let Some(password) = self.secret(sasl_key(id)).await
        {
            config.sasl = Some(Sasl {
                username: username.clone(),
                password: password.into(),
            });
        }
        config
    }

    /// Updates bookkeeping for an event, stores lines, and forwards it.
    fn process(&self, id: NetworkId, mut event: CoreEvent) {
        if let CoreEvent::OwnAway { away, text, .. } = &event {
            let quiet = self
                .with_net(id, |n| {
                    n.away = *away;
                    let quiet = n.quiet_away > 0;
                    n.quiet_away = n.quiet_away.saturating_sub(1);
                    quiet
                })
                .unwrap_or(false);
            let line = (!quiet).then(|| server_line(id, LineKind::Server, text.clone()));
            self.emit(event);
            if let Some(line) = line {
                self.process(id, line);
            }
            return;
        }
        if let CoreEvent::ReadMarker { buffer, time, .. } = &event
            && !self.sync_read_marker(id, buffer, *time)
        {
            return;
        }
        let mut settings_changed = false;
        let _ = self.with_net(id, |n| match &mut event {
            CoreEvent::Status { status, .. } => {
                if !matches!(status, Status::Connected { .. }) {
                    n.joined.clear();
                    n.online.clear();
                }
                n.status = status.clone();
            }
            CoreEvent::Nick { nick, .. } => n.nick = Some(nick.clone()),
            CoreEvent::Features {
                replies,
                reactions,
                typing,
                redaction,
                multiline,
                bouncer,
                ..
            } => {
                n.multiline = *multiline;
                n.bouncer = *bouncer;
                n.replies = *replies;
                n.reactions = *reactions;
                n.typing = *typing;
                n.redaction = *redaction;
            }
            CoreEvent::NetworkName { name, .. } => n.server_name = Some(name.clone()),
            CoreEvent::Joined { channel, .. } => {
                let key = buffer_key(channel);
                if !n.joined.iter().any(|c| buffer_key(c) == key) {
                    n.joined.push(channel.clone());
                }
                // Remember it for next time.
                if !n.settings.channels.iter().any(|c| buffer_key(c) == key) {
                    n.settings.channels.push(channel.clone());
                    settings_changed = true;
                }
            }
            CoreEvent::Presence { nick, online, .. } => {
                let key = buffer_key(nick);
                n.online.retain(|o| buffer_key(o) != key);
                if *online {
                    n.online.push(nick.clone());
                }
            }
            CoreEvent::Line(line)
                if line.kind.is_chat()
                    && !line.own
                    && !line.highlight
                    && line.nick.is_some()
                    && line.buffer != SERVER_BUFFER =>
            {
                let app = self.inner.app.lock().unwrap();
                line.highlight = app
                    .highlight_words
                    .iter()
                    .any(|w| contains_word(&line.text, w));
            }
            CoreEvent::Parted { channel, .. } => {
                let key = buffer_key(channel);
                n.joined.retain(|c| buffer_key(c) != key);
                let before = n.settings.channels.len();
                n.settings.channels.retain(|c| buffer_key(c) != key);
                settings_changed = n.settings.channels.len() != before;
            }
            _ => {}
        });
        if let CoreEvent::Line(line) = &mut event
            && line.highlight
            && let Some(nick) = &line.nick
        {
            let key = buffer_key(nick);
            if self
                .inner
                .app
                .lock()
                .unwrap()
                .hushed_nicks
                .iter()
                .any(|h| buffer_key(h) == key)
            {
                line.highlight = false;
            }
        }
        if settings_changed && let Err(e) = self.save_settings(id) {
            tracing::warn!(error = %e, "couldn't save channel list");
        }
        if let CoreEvent::Line(line) = &event
            && line.buffer != SERVER_BUFFER
        {
            let message = NewMessage {
                network: id.0,
                buffer_key: buffer_key(&line.buffer),
                buffer_name: line.buffer.clone(),
                time: line.time,
                kind: line.kind.as_str().to_owned(),
                nick: line.nick.clone(),
                text: line.text.clone(),
                plain: format::strip(&line.text),
                own: line.own,
                highlight: line.highlight,
                msgid: line.msgid.clone(),
                reply_to: line.reply_to.clone(),
            };
            if let Err(e) = self.inner.store.insert(message) {
                tracing::error!(error = %e, "couldn't store message");
            }
        }
        if let CoreEvent::Redacted { msgid, .. } = &event
            && let Err(e) = self.inner.store.redact(id.0, msgid)
        {
            tracing::error!(error = %e, "couldn't forget a deleted message");
        }
        if let CoreEvent::Reaction {
            msgid,
            nick,
            emoji,
            remove,
            time,
            ..
        } = &event
        {
            let reaction = NewReaction {
                network: id.0,
                msgid: msgid.clone(),
                nick: nick.clone(),
                emoji: emoji.clone(),
                time: *time,
                remove: *remove,
            };
            if let Err(e) = self.inner.store.react(reaction) {
                tracing::error!(error = %e, "couldn't store reaction");
            }
        }
        if let CoreEvent::Line(line) = &event {
            self.plugins_see(line);
        }
        self.emit(event);
    }

    // ---- input ----

    /// Handles a line the user typed into `buffer` (a channel, a private
    /// buffer, or [`SERVER_BUFFER`]).
    pub fn input(&self, id: NetworkId, buffer: &str, text: &str) -> Result<()> {
        self.input_reply(id, buffer, text, None)
    }

    /// Like [`Core::input`]; a plain message or `/me` replies to the message
    /// with msgid `reply_to`, when the server lets replies through.
    pub fn input_reply(
        &self,
        id: NetworkId,
        buffer: &str,
        text: &str,
        reply_to: Option<&str>,
    ) -> Result<()> {
        self.activity();
        let action = input::parse(text)?;
        self.act(id, buffer, action, reply_to, true)
    }

    /// Carries out typed input in `buffer`. With `plugins`, a /command no
    /// built-in one handles may be a plugin's, and text you send goes
    /// through plugins allowed to change it (not for what plugins send).
    pub(crate) fn act(
        &self,
        id: NetworkId,
        buffer: &str,
        action: Action,
        reply_to: Option<&str>,
        plugins: bool,
    ) -> Result<()> {
        match action {
            Action::Connect => return self.connect(id),
            Action::Quit(reason) => return self.disconnect(id, reason.as_deref()),
            Action::Close => return self.close_buffer(id, buffer),
            Action::MonitorList => {
                let (list, online) =
                    self.with_net(id, |n| (n.settings.monitor.clone(), n.online.clone()))?;
                let text = if list.is_empty() {
                    "You aren't watching anyone. Use /monitor +nick to get told when they come online.".to_owned()
                } else {
                    let shown: Vec<String> = list
                        .iter()
                        .map(|m| {
                            let on = online.iter().any(|o| buffer_key(o) == buffer_key(m));
                            format!("{m} ({})", if on { "online" } else { "offline or unknown" })
                        })
                        .collect();
                    format!("Watching: {}", shown.join(", "))
                };
                self.emit(server_line(id, LineKind::Server, text));
                return Ok(());
            }
            Action::Monitor { add, nicks } => {
                for nick in &nicks {
                    self.set_watched(id, nick, add)?;
                }
                self.emit(server_line(
                    id,
                    LineKind::Server,
                    format!(
                        "{} {}",
                        if add {
                            "Now watching"
                        } else {
                            "Stopped watching"
                        },
                        nicks.join(", ")
                    ),
                ));
                return Ok(());
            }
            Action::Unknown {
                ref command,
                ref args,
            } if plugins => {
                if let Some(result) = self.plugin_command(id, buffer, command, args) {
                    return result;
                }
            }
            _ => {}
        }
        let action = if plugins {
            let rewrite = |target: &str, text: String| {
                if target == SERVER_BUFFER || target.is_empty() {
                    Some(text)
                } else {
                    self.plugins_rewrite(id, buffer, target, text)
                }
            };
            let rewritten = match action {
                Action::Say(text) => rewrite(buffer, text).map(Action::Say),
                Action::Me(text) => rewrite(buffer, text).map(Action::Me),
                Action::Msg { target, text } => {
                    rewrite(&target, text).map(|text| Action::Msg { target, text })
                }
                Action::Query {
                    target,
                    text: Some(text),
                } => rewrite(&target, text).map(|text| Action::Query {
                    target,
                    text: Some(text),
                }),
                other => Some(other),
            };
            match rewritten {
                Some(action) => action,
                None => {
                    self.emit(CoreEvent::Line(Line {
                        network: id,
                        buffer: buffer.to_owned(),
                        time: network::now_ms(),
                        kind: LineKind::Server,
                        nick: None,
                        text: "Not sent: a plugin stopped this message.".into(),
                        own: false,
                        highlight: false,
                        msgid: None,
                        reply_to: None,
                        history: false,
                    }));
                    return Ok(());
                }
            }
        } else {
            action
        };
        let (client, nick, replies, multiline) = self.with_net(id, |n| {
            (
                n.client.clone(),
                n.nick.clone().unwrap_or_else(|| n.settings.nick.clone()),
                n.replies,
                n.multiline,
            )
        })?;
        // Without reply support the message still goes out, just unlinked.
        let reply_to = reply_to.filter(|r| replies && !r.is_empty());
        let client = client.ok_or(CoreError::NotConnected)?;
        let target = || {
            if buffer == SERVER_BUFFER || buffer.is_empty() {
                Err(CoreError::NoTarget)
            } else {
                Ok(buffer.to_owned())
            }
        };
        let send = |m: Message| client.send(m).map_err(|_| CoreError::NotConnected);
        // Sends text as one PRIVMSG/NOTICE per line, splitting long lines.
        let say_tagged = |command: &str,
                          target: &str,
                          text: &str,
                          wrap: (&str, &str),
                          reply_to: Option<&str>|
         -> Result<()> {
            let budget = split::text_budget(command, &nick, target)
                .saturating_sub(wrap.0.len() + wrap.1.len());
            // Plain text that needs more than one IRC message goes as one
            // multiline message when the server allows it (not /me: an
            // ACTION can't span lines).
            if wrap == ("", "")
                && let Some(limits) = multiline
                && let Some(pieces) = multiline_pieces(text, budget, limits)
            {
                let batch = format!("ircx{}", BATCH_REF.fetch_add(1, Ordering::Relaxed));
                let mut open = Message::new(
                    "BATCH",
                    [
                        format!("+{batch}"),
                        "draft/multiline".into(),
                        target.to_owned(),
                    ],
                );
                if let Some(parent) = reply_to {
                    open = open.with_tag("+draft/reply", Some(parent.to_owned()));
                }
                send(open)?;
                for (piece, concat) in pieces {
                    let mut m = Message::new(command, [target.to_owned(), piece])
                        .with_tag("batch", Some(batch.clone()));
                    if concat {
                        m = m.with_tag("draft/multiline-concat", None);
                    }
                    send(m)?;
                }
                return send(Message::new("BATCH", [format!("-{batch}")]));
            }
            for line in text.lines().filter(|l| !l.is_empty()) {
                for piece in split::split_text(line, budget) {
                    let mut m = Message::new(
                        command,
                        [target.to_owned(), format!("{}{piece}{}", wrap.0, wrap.1)],
                    );
                    if let Some(parent) = reply_to {
                        m = m.with_tag("+draft/reply", Some(parent.to_owned()));
                    }
                    send(m)?;
                }
            }
            Ok(())
        };
        let say = |command: &str, target: &str, text: &str, wrap: (&str, &str)| {
            say_tagged(command, target, text, wrap, reply_to)
        };
        let say_plain = |command: &str, target: &str, text: &str| {
            say_tagged(command, target, text, ("", ""), None)
        };

        match action {
            Action::Say(text) => say("PRIVMSG", &target()?, &text, ("", ""))?,
            Action::Me(text) => say("PRIVMSG", &target()?, &text, ("\x01ACTION ", "\x01"))?,
            // Commands that name their own target never reply.
            Action::Msg { target, text } => say_plain("PRIVMSG", &target, &text)?,
            Action::Notice { target, text } => say_plain("NOTICE", &target, &text)?,
            Action::Query { target, text } => {
                self.emit(CoreEvent::BufferOpened {
                    network: id,
                    buffer: target.clone(),
                });
                if let Some(text) = text {
                    say_plain("PRIVMSG", &target, &text)?;
                }
            }
            Action::Join { channel, key } => {
                let mut params = vec![channel];
                params.extend(key);
                send(Message::new("JOIN", params))?;
            }
            Action::Part { channel, reason } => {
                let mut params = vec![match channel {
                    Some(c) => c,
                    None => target()?,
                }];
                params.extend(reason);
                send(Message::new("PART", params))?;
            }
            Action::Nick(nick) => send(Message::new("NICK", [nick]))?,
            Action::Topic { channel, topic } => {
                let mut params = vec![match channel {
                    Some(c) => c,
                    None => target()?,
                }];
                params.extend(topic);
                send(Message::new("TOPIC", params))?;
            }
            Action::Raw(line) => {
                send(Message::parse(&line).map_err(|e| CoreError::BadRaw(e.to_string()))?)?
            }
            Action::Away(reason) => {
                send(Message::new(
                    "AWAY",
                    reason.iter().cloned().collect::<Vec<_>>(),
                ))?;
                // Yours to set and clear: auto-away won't touch it.
                let _ = self.with_net(id, |n| {
                    n.manual_away = reason;
                    n.auto_away = false;
                });
            }
            Action::Unknown { command, args } => {
                let line = format!("{} {args}", command.to_ascii_uppercase());
                send(Message::parse(&line).map_err(|e| CoreError::BadRaw(e.to_string()))?)?;
            }
            Action::Connect
            | Action::Quit(_)
            | Action::Close
            | Action::Monitor { .. }
            | Action::MonitorList => unreachable!("handled above"),
        }
        Ok(())
    }

    /// Asks the server to delete the message with msgid `msgid` in
    /// `buffer` (your own, or any in a channel you operate, as the server
    /// allows). It disappears once the server confirms; a refusal comes
    /// back as `CoreEvent::RedactFailed`.
    pub fn redact(
        &self,
        id: NetworkId,
        buffer: &str,
        msgid: &str,
        reason: Option<&str>,
    ) -> Result<()> {
        let (client, redaction) = self.with_net(id, |n| (n.client.clone(), n.redaction))?;
        let client = client.ok_or(CoreError::NotConnected)?;
        if !redaction {
            return Err(CoreError::Invalid(
                "this server doesn't support deleting messages".into(),
            ));
        }
        if buffer == SERVER_BUFFER || buffer.is_empty() || msgid.is_empty() {
            return Err(CoreError::NoTarget);
        }
        let mut params = vec![buffer.to_owned(), msgid.to_owned()];
        params.extend(
            reason
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .map(str::to_owned),
        );
        client
            .send(Message::new("REDACT", params))
            .map_err(|_| CoreError::NotConnected)
    }

    /// Tells `buffer` whether we're typing (`+typing`). Does nothing when
    /// the user turned typing notifications off, the server doesn't carry
    /// them, or we're not connected: it's a courtesy, never an error.
    /// The UI paces it (at most one `Active` per 3 seconds).
    pub fn typing(&self, id: NetworkId, buffer: &str, state: TypingState) -> Result<()> {
        if !self.inner.app.lock().unwrap().send_typing
            || buffer == SERVER_BUFFER
            || buffer.is_empty()
        {
            return Ok(());
        }
        let (client, typing) = self.with_net(id, |n| (n.client.clone(), n.typing))?;
        if let (Some(client), true) = (client, typing) {
            let _ = client.send(
                Message::new("TAGMSG", [buffer])
                    .with_tag("+typing", Some(state.as_str().to_owned())),
            );
        }
        Ok(())
    }

    /// Reacts to the message with msgid `msgid` in `buffer` with an emoji,
    /// or takes the reaction back. Shown once the server echoes it.
    pub fn react(
        &self,
        id: NetworkId,
        buffer: &str,
        msgid: &str,
        emoji: &str,
        remove: bool,
    ) -> Result<()> {
        let (client, reactions) = self.with_net(id, |n| (n.client.clone(), n.reactions))?;
        let client = client.ok_or(CoreError::NotConnected)?;
        if !reactions {
            return Err(CoreError::Invalid(
                "this server doesn't support reactions".into(),
            ));
        }
        if buffer == SERVER_BUFFER || msgid.is_empty() {
            return Err(CoreError::NoTarget);
        }
        let emoji = emoji.trim();
        if emoji.is_empty() || emoji.chars().count() > 32 {
            return Err(CoreError::Invalid("a reaction is a short emoji".into()));
        }
        let tag = if remove {
            "+draft/unreact"
        } else {
            "+draft/react"
        };
        let m = Message::new("TAGMSG", [buffer])
            .with_tag("+draft/reply", Some(msgid.to_owned()))
            .with_tag(tag, Some(emoji.to_owned()));
        client.send(m).map_err(|_| CoreError::NotConnected)
    }

    /// Marks `buffer` read up to `time` (ms): saved, sent to the server so
    /// your other clients know, and announced. A marker never moves back.
    pub fn mark_read(&self, id: NetworkId, buffer: &str, time: i64) -> Result<()> {
        let key = buffer_key(buffer);
        if !self.inner.store.set_read_time(id.0, &key, buffer, time)? {
            return Ok(());
        }
        self.send_read_marker(id, buffer, time);
        self.emit(CoreEvent::ReadMarker {
            network: id,
            buffer: buffer.to_owned(),
            time,
        });
        Ok(())
    }

    fn send_read_marker(&self, id: NetworkId, buffer: &str, time: i64) {
        if buffer == SERVER_BUFFER {
            return;
        }
        if let Ok((Some(client), true)) = self.with_net(id, |n| (n.client.clone(), n.read_markers))
        {
            let _ = client.send(Message::new(
                "MARKREAD",
                [buffer.to_owned(), format!("timestamp={}", iso_time(time))],
            ));
        }
    }

    /// Applies a read marker from the server: adopts it if it's newer than
    /// ours, or sends ours back if ours is newer (read while offline).
    /// Returns whether the event should go on to the UI.
    fn sync_read_marker(&self, id: NetworkId, buffer: &str, time: i64) -> bool {
        let key = buffer_key(buffer);
        let store = &self.inner.store;
        if time > 0
            && store
                .set_read_time(id.0, &key, buffer, time)
                .unwrap_or(false)
        {
            return true;
        }
        if let Ok(Some(local)) = store.read_time(id.0, &key)
            && local > time
        {
            self.send_read_marker(id, buffer, local);
        }
        false
    }

    /// Leaves the channel (if joined) and hides the buffer until it gets a new message.
    pub fn close_buffer(&self, id: NetworkId, buffer: &str) -> Result<()> {
        if buffer == SERVER_BUFFER {
            return Err(CoreError::Invalid(
                "The server buffer can't be closed; remove the network instead".into(),
            ));
        }
        let key = buffer_key(buffer);
        let (client, joined) = self.with_net(id, |n| {
            (
                n.client.clone(),
                n.joined.iter().any(|c| buffer_key(c) == key),
            )
        })?;
        if joined && let Some(client) = client {
            let _ = client.part(buffer, None);
        }
        self.inner.store.close_buffer(id.0, &key)?;
        self.emit(CoreEvent::BufferClosed {
            network: id,
            buffer: buffer.to_owned(),
        });
        Ok(())
    }

    // ---- history ----

    /// Asks the server for up to `limit` messages in `buffer` older than the
    /// oldest one shown (its msgid, or its time if it has none). They arrive
    /// as `Line`s, then [`CoreEvent::OlderHistory`]. Returns false when the
    /// server keeps no history, so there's nothing more to ask for.
    pub fn fetch_older(
        &self,
        id: NetworkId,
        buffer: &str,
        msgid: Option<&str>,
        time: Option<i64>,
        limit: usize,
    ) -> Result<bool> {
        if buffer == SERVER_BUFFER {
            return Ok(false);
        }
        let limit = limit.clamp(1, OLDER_MAX);
        let (client, chathistory) = self.with_net(id, |n| (n.client.clone(), n.chathistory))?;
        let client = client.ok_or(CoreError::NotConnected)?;
        if !chathistory {
            return Ok(false);
        }
        let key = buffer_key(buffer);
        let already = self.with_net(id, |n| n.older.insert(key, limit).is_some())?;
        if !already {
            client
                .send(network::older_request(buffer, msgid, time, limit))
                .map_err(|_| CoreError::NotConnected)?;
        }
        Ok(true)
    }

    /// A history batch (or failure) for `buffer` ended: if we asked for older
    /// messages there, say how it went.
    fn older_history_ended(&self, id: NetworkId, buffer: &str, count: usize, answered: bool) {
        let Ok(Some(limit)) = self.with_net(id, |n| n.older.remove(&buffer_key(buffer))) else {
            return;
        };
        self.emit(CoreEvent::OlderHistory {
            network: id,
            buffer: buffer.to_owned(),
            count,
            // Unanswered (disconnected): maybe later.
            more: !answered || count >= limit,
        });
    }

    /// Up to `limit` messages in a buffer older than `before` (ms), oldest first.
    pub async fn backlog(
        &self,
        id: NetworkId,
        buffer: &str,
        before: Option<i64>,
        limit: u32,
    ) -> Result<Vec<StoredMessage>> {
        let store = self.inner.store.clone();
        let key = buffer_key(buffer);
        tokio::task::spawn_blocking(move || store.backlog(id.0, &key, before, limit))
            .await
            .map_err(|e| CoreError::Internal(e.to_string()))?
            .map_err(Into::into)
    }

    /// Full-text search, newest first. Narrow it with `network` and `buffer`.
    pub async fn search(
        &self,
        query: &str,
        network: Option<NetworkId>,
        buffer: Option<&str>,
        limit: u32,
    ) -> Result<Vec<StoredMessage>> {
        let store = self.inner.store.clone();
        let query = query.to_owned();
        let key = buffer.map(buffer_key);
        tokio::task::spawn_blocking(move || {
            store.search(&query, network.map(|n| n.0), key.as_deref(), limit)
        })
        .await
        .map_err(|e| CoreError::Internal(e.to_string()))?
        .map_err(Into::into)
    }
}

impl Net {
    fn new(settings: NetworkSettings) -> Self {
        Self {
            settings,
            status: Status::Disconnected { error: None },
            nick: None,
            server_name: None,
            joined: Vec::new(),
            online: Vec::new(),
            read_markers: false,
            chathistory: false,
            older: HashMap::new(),
            replies: false,
            reactions: false,
            typing: false,
            redaction: false,
            multiline: None,
            bouncer: false,
            client: None,
            cancel: None,
            away: false,
            manual_away: None,
            auto_away: false,
            quiet_away: 0,
        }
    }
}

/// The app was called "ircclient" before it was named ircx; keep its history.
fn migrate_legacy_db(data_dir: &Path, db: &Path) {
    let old = data_dir.join("ircclient.db");
    if db.exists() || !old.exists() {
        return;
    }
    for suffix in ["", "-wal", "-shm"] {
        let from = data_dir.join(format!("ircclient.db{suffix}"));
        if from.exists()
            && let Err(e) = std::fs::rename(&from, data_dir.join(format!("ircx.db{suffix}")))
        {
            tracing::warn!(error = %e, "couldn't move old database");
        }
    }
}

/// `ab:cd:…` uppercase, the way browsers show fingerprints.
fn pretty_fingerprint(hex: &str) -> String {
    hex.as_bytes()
        .chunks(2)
        .map(|c| String::from_utf8_lossy(c).to_ascii_uppercase())
        .collect::<Vec<_>>()
        .join(":")
}

const APP_SETTINGS_KEY: &str = "app";

fn validate(settings: NetworkSettings) -> Result<NetworkSettings> {
    let s = settings.normalized();
    if s.host.is_empty() {
        return Err(CoreError::Invalid("Enter a server address".into()));
    }
    if s.port == 0 {
        return Err(CoreError::Invalid(
            "Enter a port between 1 and 65535".into(),
        ));
    }
    if s.nick.is_empty()
        || s.nick.contains([' ', ',', '*', '?', '!', '@'])
        || s.nick.starts_with(['#', '&', ':', '$'])
    {
        return Err(CoreError::Invalid(
            "Enter a nickname without spaces or special characters like # , * ? ! @".into(),
        ));
    }
    Ok(s)
}

/// 1s, 2s, 4s, … up to a minute, plus up to 20% jitter so many clients
/// don't all reconnect at the same instant after a server restart.
fn backoff(attempt: u32) -> Duration {
    let base = Duration::from_secs(1u64 << attempt.saturating_sub(1).min(6)).min(MAX_BACKOFF);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    base + base.mul_f64(f64::from(nanos % 1000) / 5000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiline_pieces_split_lines_and_long_lines() {
        let limits = MultilineLimits {
            max_bytes: 100,
            max_lines: 5,
        };
        assert_eq!(
            multiline_pieces("just one line", 50, limits),
            None,
            "one message is enough"
        );
        assert_eq!(
            multiline_pieces("\n\nhello\n\nworld\n\n", 50, limits).unwrap(),
            [
                ("hello".into(), false),
                (String::new(), false),
                ("world".into(), false)
            ],
            "blank lines kept inside, dropped at the ends"
        );
        let long = multiline_pieces("aaaa bbbb cccc", 9, limits).unwrap();
        assert_eq!(
            long.iter().filter(|(_, c)| *c).count(),
            long.len() - 1,
            "continuations join"
        );
        assert_eq!(
            long.iter().map(|(p, _)| p.as_str()).collect::<String>(),
            "aaaa bbbb cccc"
        );
        assert_eq!(
            multiline_pieces("1\n2\n3\n4\n5\n6", 50, limits),
            None,
            "too many lines"
        );
        assert_eq!(
            multiline_pieces(&"x\n".repeat(3).repeat(20), 50, limits),
            None,
            "too many bytes"
        );
        assert_eq!(
            multiline_pieces("\n \n", 50, limits),
            None,
            "nothing to send"
        );
    }

    #[test]
    fn backoff_grows_and_caps() {
        assert!(backoff(1) >= Duration::from_secs(1) && backoff(1) < Duration::from_millis(1300));
        assert!(backoff(3) >= Duration::from_secs(4));
        assert!(backoff(20) >= MAX_BACKOFF && backoff(20) <= MAX_BACKOFF.mul_f64(1.2));
    }

    #[test]
    fn validation() {
        let ok = NetworkSettings::new(" irc.libera.chat ", 6697, true, "me");
        assert_eq!(validate(ok).unwrap().host, "irc.libera.chat");
        assert!(validate(NetworkSettings::new("", 6697, true, "me")).is_err());
        assert!(validate(NetworkSettings::new("h", 0, true, "me")).is_err());
        assert!(validate(NetworkSettings::new("h", 1, true, "bad nick")).is_err());
    }

    #[test]
    fn appearance_saves_on_its_own() {
        let core = Core::in_memory();
        let saved = core
            .set_appearance(Appearance {
                theme: "cyberpunk".into(),
                density: "bogus".into(),
                text_size: 99,
                ..Appearance::default()
            })
            .unwrap();
        assert_eq!(saved.theme, "cyberpunk");
        assert_eq!(saved.density, "comfortable", "unknown choices fall back");
        assert_eq!(saved.text_size, 20, "sizes stay in range");

        // A page holding an older copy of the settings can't undo it.
        let stale = AppSettings {
            send_typing: false,
            ..AppSettings::default()
        };
        let after = core.set_app_settings(stale).unwrap();
        assert!(!after.send_typing);
        assert_eq!(after.appearance.theme, "cyberpunk");
        assert_eq!(core.app_settings().appearance.theme, "cyberpunk");

        let bad = Appearance {
            theme: "../etc".into(),
            ..Appearance::default()
        }
        .normalized();
        assert_eq!(bad.theme, "system", "a theme is a folder name, not a path");
    }

    #[tokio::test]
    async fn bouncer_networks_follow_the_account() {
        use crate::bouncer::{BouncerUpdate, parse_attrs};
        let core = Core::in_memory();
        let mut settings = NetworkSettings::new("bnc.example", 6697, true, "me");
        settings.autoconnect = false;
        settings.sasl_username = Some("me".into());
        settings.channels = vec!["#mine".into()];
        let account = core
            .add_network(NetworkForm {
                settings,
                sasl_password: Some("pw".into()),
                server_password: None,
            })
            .await
            .unwrap()
            .id;
        let list = |ids: &[(&str, &str)]| {
            BouncerUpdate::List(
                ids.iter()
                    .map(|(id, attrs)| (id.to_string(), parse_attrs(attrs)))
                    .collect(),
            )
        };
        let children = |core: &Core| {
            let mut v: Vec<(String, NetworkSettings)> = core
                .nets()
                .values()
                .filter_map(|n| {
                    Some((
                        n.settings.bouncer.as_ref()?.netid.clone(),
                        n.settings.clone(),
                    ))
                })
                .collect();
            v.sort_by(|a, b| a.0.cmp(&b.0));
            v
        };

        core.apply_bouncer(
            account,
            list(&[
                (
                    "42",
                    "name=Libera\\sChat;host=irc.libera.chat;nickname=me_;state=connected",
                ),
                ("43", "host=irc.oftc.net"),
            ]),
        )
        .await;
        let c = children(&core);
        assert_eq!(c.len(), 2);
        assert_eq!(
            (c[0].1.name.as_str(), c[0].1.nick.as_str()),
            ("Libera Chat", "me_")
        );
        assert_eq!(c[1].1.name, "irc.oftc.net");
        assert_eq!(c[0].1.bouncer.as_ref().unwrap().account, account);
        assert_eq!(
            core.inner.store.networks().unwrap().len(),
            3,
            "children are saved"
        );

        // A child connects to the account's server with the account's login,
        // bound to itself.
        let libera = core.bouncer_networks(account)["42"];
        let config = core.build_config(libera, &c[0].1).await;
        assert_eq!(
            (config.host.as_str(), config.port, config.tls),
            ("bnc.example", 6697, true)
        );
        assert_eq!(config.nick, "me_");
        assert_eq!(config.bouncer_network.as_deref(), Some("42"));
        assert!(config.channels.is_empty());
        let sasl = config.sasl.expect("the account's login");
        assert_eq!(sasl.username, "me");

        // Changes merge; the same list again changes nothing.
        core.apply_bouncer(
            account,
            BouncerUpdate::Changed(
                "42".into(),
                parse_attrs("name=Libera;state=disconnected;error=gone"),
            ),
        )
        .await;
        let c = children(&core);
        assert_eq!(c[0].1.name, "Libera");
        let attrs = &c[0].1.bouncer.as_ref().unwrap().attrs;
        assert_eq!(attrs.get("error").map(String::as_str), Some("gone"));
        assert_eq!(
            attrs.get("host").map(String::as_str),
            Some("irc.libera.chat")
        );

        // Local edits can't move it off the bouncer or rename it.
        let mut edit = c[0].1.clone();
        edit.bouncer = None;
        edit.name = "Mine".into();
        edit.host = "elsewhere".into();
        edit.autoconnect = false;
        let info = core
            .update_network(
                libera,
                NetworkForm {
                    settings: edit,
                    sasl_password: None,
                    server_password: None,
                },
            )
            .await
            .unwrap();
        assert!(info.settings.bouncer.is_some());
        assert_eq!(
            (info.settings.name.as_str(), info.settings.host.as_str()),
            ("Libera", "bnc.example")
        );
        assert!(!info.settings.autoconnect);

        // Deleted, or missing from a full list: removed.
        core.apply_bouncer(account, BouncerUpdate::Deleted("43".into()))
            .await;
        assert_eq!(children(&core).len(), 1);
        core.apply_bouncer(account, list(&[("44", "host=irc.example.org")]))
            .await;
        let c = children(&core);
        assert_eq!(
            c.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
            ["44"]
        );

        // A bound connection's list is ignored.
        let child = core.bouncer_networks(account)["44"];
        core.apply_bouncer(child, list(&[("99", "host=x")])).await;
        assert_eq!(children(&core).len(), 1);

        // Managing networks needs the account connected.
        assert!(matches!(
            core.bouncer_delete(child),
            Err(CoreError::NotConnected)
        ));
        assert!(matches!(
            core.remove_network(child).await,
            Err(CoreError::NotConnected)
        ));
        assert!(matches!(
            core.bouncer_delete(account),
            Err(CoreError::Invalid(_))
        ));

        // Removing the account removes its networks.
        core.remove_network(account).await.unwrap();
        assert!(core.snapshot().await.unwrap().networks.is_empty());
        assert!(core.inner.store.networks().unwrap().is_empty());
    }

    #[tokio::test]
    async fn networks_are_saved_with_passwords_in_secrets() {
        let core = Core::in_memory();
        let mut settings = NetworkSettings::new("irc.example", 6697, true, "me");
        settings.autoconnect = false;
        settings.sasl_username = Some("me".into());
        let info = core
            .add_network(NetworkForm {
                settings,
                sasl_password: Some("pw".into()),
                server_password: None,
            })
            .await
            .unwrap();
        assert!(info.has_sasl_password && !info.has_server_password);
        let json = core.inner.store.networks().unwrap()[0].1.clone();
        assert!(
            !json.contains("pw"),
            "password must not be in the database: {json}"
        );

        // Updating with sasl_password: None keeps it; Some("") removes it.
        let mut s2 = info.settings.clone();
        s2.name = "Example".into();
        let info = core
            .update_network(
                info.id,
                NetworkForm {
                    settings: s2.clone(),
                    sasl_password: None,
                    server_password: None,
                },
            )
            .await
            .unwrap();
        assert!(info.has_sasl_password);
        assert_eq!(info.settings.name, "Example");
        let info = core
            .update_network(
                info.id,
                NetworkForm {
                    settings: s2,
                    sasl_password: Some(String::new()),
                    server_password: None,
                },
            )
            .await
            .unwrap();
        assert!(!info.has_sasl_password);

        let snap = core.snapshot().await.unwrap();
        assert_eq!(snap.networks.len(), 1);
        core.remove_network(info.id).await.unwrap();
        assert!(core.snapshot().await.unwrap().networks.is_empty());
    }
}
