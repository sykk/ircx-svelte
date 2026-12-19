//! The client core: owns saved networks, their connections and history, and
//! turns everything into a single stream of UI-friendly [`CoreEvent`]s.
//!
//! Frontends (the Tauri app, a CLI, tests) only talk to [`Core`]. Nothing
//! here knows about the UI toolkit, so the same core could later run headless
//! as an always-on daemon.

pub mod events;
pub mod input;
mod network;
pub mod secrets;
pub mod settings;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub use chat_store::{BufferInfo, StoredMessage};
use chat_store::{NewMessage, Store, StoreError};
pub use events::{CoreEvent, Line, LineKind, NetworkId, SERVER_BUFFER, Status, User};
use irc_client::proto::casemap::CaseMapping;
use irc_client::proto::{Message, format, split};
use irc_client::{Client, Config, Event, Sasl};
use serde::Serialize;
pub use settings::{NetworkForm, NetworkInfo, NetworkSettings};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::input::Action;
use crate::network::{NetworkState, server_line};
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
    #[error("internal error: {0}")]
    Internal(String),
}

pub type Result<T> = std::result::Result<T, CoreError>;

/// How many events a slow subscriber can fall behind before it misses some.
const EVENT_BUFFER: usize = 8192;
/// Longest wait between reconnect attempts.
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// Buffer keys in the database are folded with RFC 1459 rules everywhere, so
/// they don't depend on a server's CASEMAPPING being known yet.
const STORE_CASEMAP: CaseMapping = CaseMapping::Rfc1459;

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
}

struct Net {
    settings: NetworkSettings,
    status: Status,
    nick: Option<String>,
    server_name: Option<String>,
    joined: Vec<String>,
    client: Option<Client>,
    /// Set while a connection task runs; cancelling stops reconnects.
    cancel: Option<CancellationToken>,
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
}

impl Core {
    /// Opens the core with its database in `data_dir` and passwords in the OS keyring.
    pub fn open(data_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(data_dir).map_err(|e| {
            CoreError::Internal(format!("can't create {}: {e}", data_dir.display()))
        })?;
        let store = Store::open(&data_dir.join("ircclient.db"))?;
        Self::with(store, Arc::new(KeyringSecrets::new("ircclient")))
    }

    /// A core with nothing saved to disk, for tests and the CLI.
    pub fn in_memory() -> Self {
        let store = Store::in_memory().expect("in-memory database");
        Self::with(store, Arc::new(MemorySecrets::default())).expect("in-memory core")
    }

    pub fn with(store: Store, secrets: Arc<dyn Secrets>) -> Result<Self> {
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
        let (events, _) = broadcast::channel(EVENT_BUFFER);
        Ok(Self {
            inner: Arc::new(Inner {
                events,
                store,
                secrets,
                networks: Mutex::new(networks),
            }),
        })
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
            let (status, nick, server_name, joined) = self.with_net(id, |n| {
                (
                    n.status.clone(),
                    n.nick.clone(),
                    n.server_name.clone(),
                    n.joined.clone(),
                )
            })?;
            networks.push(NetworkSnapshot {
                info,
                status,
                nick,
                server_name,
                joined,
            });
        }
        let store = self.inner.store.clone();
        let buffers = tokio::task::spawn_blocking(move || store.open_buffers())
            .await
            .map_err(|e| CoreError::Internal(e.to_string()))??;
        Ok(Snapshot { networks, buffers })
    }

    pub async fn add_network(&self, form: NetworkForm) -> Result<NetworkInfo> {
        let settings = validate(form.settings)?;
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
        let settings = validate(form.settings)?;
        self.with_net(id, |n| n.settings = settings)?;
        self.save_settings(id)?;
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
    pub async fn remove_network(&self, id: NetworkId) -> Result<()> {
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
        self.emit(CoreEvent::NetworkRemoved { network: id });
        Ok(())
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

            let mut sts_port = None;
            let connected = tokio::select! {
                _ = cancel.cancelled() => break,
                result = Client::connect(config) => result,
            };
            match connected {
                Ok((client, mut events)) => {
                    let _ = self.with_net(id, |n| n.client = Some(client.clone()));
                    let mut state = NetworkState::new(id, settings.nick.clone());
                    while let Some(event) = events.recv().await {
                        match &event {
                            Event::Registered { .. } => attempt = 0,
                            Event::StsUpgrade { port } => sts_port = Some(*port),
                            _ => {}
                        }
                        for e in state.handle(event) {
                            self.process(id, e);
                        }
                        for m in state.take_outgoing() {
                            let _ = client.send(m);
                        }
                    }
                    let _ = self.with_net(id, |n| n.client = None);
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
        let mut config = Config::new(s.host.clone(), s.port, s.tls, s.nick.clone());
        config.tls_verify = s.tls_verify;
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
    fn process(&self, id: NetworkId, event: CoreEvent) {
        let mut settings_changed = false;
        let _ = self.with_net(id, |n| match &event {
            CoreEvent::Status { status, .. } => {
                if !matches!(status, Status::Connected { .. }) {
                    n.joined.clear();
                }
                n.status = status.clone();
            }
            CoreEvent::Nick { nick, .. } => n.nick = Some(nick.clone()),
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
            CoreEvent::Parted { channel, .. } => {
                let key = buffer_key(channel);
                n.joined.retain(|c| buffer_key(c) != key);
                let before = n.settings.channels.len();
                n.settings.channels.retain(|c| buffer_key(c) != key);
                settings_changed = n.settings.channels.len() != before;
            }
            _ => {}
        });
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
            };
            if let Err(e) = self.inner.store.insert(message) {
                tracing::error!(error = %e, "couldn't store message");
            }
        }
        self.emit(event);
    }

    // ---- input ----

    /// Handles a line the user typed into `buffer` (a channel, a private
    /// buffer, or [`SERVER_BUFFER`]).
    pub fn input(&self, id: NetworkId, buffer: &str, text: &str) -> Result<()> {
        let action = input::parse(text)?;
        match action {
            Action::Connect => return self.connect(id),
            Action::Quit(reason) => return self.disconnect(id, reason.as_deref()),
            Action::Close => return self.close_buffer(id, buffer),
            _ => {}
        }
        let (client, nick) = self.with_net(id, |n| {
            (
                n.client.clone(),
                n.nick.clone().unwrap_or_else(|| n.settings.nick.clone()),
            )
        })?;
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
        let say = |command: &str, target: &str, text: &str, wrap: (&str, &str)| -> Result<()> {
            let budget = split::text_budget(command, &nick, target)
                .saturating_sub(wrap.0.len() + wrap.1.len());
            for line in text.lines().filter(|l| !l.is_empty()) {
                for piece in split::split_text(line, budget) {
                    send(Message::new(
                        command,
                        [target.to_owned(), format!("{}{piece}{}", wrap.0, wrap.1)],
                    ))?;
                }
            }
            Ok(())
        };

        match action {
            Action::Say(text) => say("PRIVMSG", &target()?, &text, ("", ""))?,
            Action::Me(text) => say("PRIVMSG", &target()?, &text, ("\x01ACTION ", "\x01"))?,
            Action::Msg { target, text } => say("PRIVMSG", &target, &text, ("", ""))?,
            Action::Notice { target, text } => say("NOTICE", &target, &text, ("", ""))?,
            Action::Query { target, text } => {
                self.emit(CoreEvent::BufferOpened {
                    network: id,
                    buffer: target.clone(),
                });
                if let Some(text) = text {
                    say("PRIVMSG", &target, &text, ("", ""))?;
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
            Action::Unknown { command, args } => {
                let line = format!("{} {args}", command.to_ascii_uppercase());
                send(Message::parse(&line).map_err(|e| CoreError::BadRaw(e.to_string()))?)?;
            }
            Action::Connect | Action::Quit(_) | Action::Close => unreachable!("handled above"),
        }
        Ok(())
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
            client: None,
            cancel: None,
        }
    }
}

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
