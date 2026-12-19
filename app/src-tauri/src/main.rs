// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod themes;
mod tray;

use std::collections::{HashMap, HashSet};

use chat_core::{
    AppSettings, Appearance, BouncerNetworkForm, Core, CoreEvent, NetworkForm, NetworkId,
    NetworkInfo, NotifyLevel, Snapshot, Status, StoredMessage, TypingState,
};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WindowEvent};
use tauri_plugin_notification::NotificationExt;
use tokio::sync::broadcast::error::RecvError;

/// The event name the UI listens to. Every [`CoreEvent`] is sent on it.
const CORE_EVENT: &str = "core-event";

type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

// Commands are async so they run on Tauri's Tokio runtime (the core spawns tasks).

#[tauri::command]
async fn snapshot(core: State<'_, Core>) -> CmdResult<Snapshot> {
    core.snapshot().await.map_err(err)
}

#[tauri::command]
async fn add_network(core: State<'_, Core>, form: NetworkForm) -> CmdResult<NetworkInfo> {
    core.add_network(form).await.map_err(err)
}

#[tauri::command]
async fn update_network(
    core: State<'_, Core>,
    network: NetworkId,
    form: NetworkForm,
) -> CmdResult<NetworkInfo> {
    core.update_network(network, form).await.map_err(err)
}

#[tauri::command]
async fn remove_network(core: State<'_, Core>, network: NetworkId) -> CmdResult<()> {
    core.remove_network(network).await.map_err(err)
}

#[tauri::command]
async fn connect_network(core: State<'_, Core>, network: NetworkId) -> CmdResult<()> {
    core.connect(network).map_err(err)
}

#[tauri::command]
async fn disconnect_network(core: State<'_, Core>, network: NetworkId) -> CmdResult<()> {
    core.disconnect(network, None).map_err(err)
}

#[tauri::command]
async fn send_input(
    core: State<'_, Core>,
    network: NetworkId,
    buffer: String,
    text: String,
    reply_to: Option<String>,
) -> CmdResult<()> {
    // Plugins may handle it (their /commands, or rewriting what you send).
    blocking(&core, move |c| {
        c.input_reply(network, &buffer, &text, reply_to.as_deref())
    })
    .await
}

#[tauri::command]
async fn redact(
    core: State<'_, Core>,
    network: NetworkId,
    buffer: String,
    msgid: String,
    reason: Option<String>,
) -> CmdResult<()> {
    core.redact(network, &buffer, &msgid, reason.as_deref())
        .map_err(err)
}

/// Asks the server for messages older than the oldest one shown.
#[tauri::command]
async fn fetch_older(
    core: State<'_, Core>,
    network: NetworkId,
    buffer: String,
    msgid: Option<String>,
    time: Option<i64>,
    limit: Option<usize>,
) -> CmdResult<bool> {
    core.fetch_older(
        network,
        &buffer,
        msgid.as_deref(),
        time,
        limit.unwrap_or(100),
    )
    .map_err(err)
}

/// Adds a network to a soju bouncer account.
#[tauri::command]
async fn bouncer_add(
    core: State<'_, Core>,
    account: NetworkId,
    form: BouncerNetworkForm,
) -> CmdResult<()> {
    core.bouncer_add(account, form).map_err(err)
}

/// Changes a network on its soju bouncer.
#[tauri::command]
async fn bouncer_update(
    core: State<'_, Core>,
    network: NetworkId,
    form: BouncerNetworkForm,
) -> CmdResult<()> {
    core.bouncer_update(network, form).map_err(err)
}

#[tauri::command]
async fn typing(
    core: State<'_, Core>,
    network: NetworkId,
    buffer: String,
    state: TypingState,
) -> CmdResult<()> {
    core.typing(network, &buffer, state).map_err(err)
}

#[tauri::command]
async fn react(
    core: State<'_, Core>,
    network: NetworkId,
    buffer: String,
    msgid: String,
    emoji: String,
    remove: bool,
) -> CmdResult<()> {
    core.react(network, &buffer, &msgid, &emoji, remove)
        .map_err(err)
}

#[tauri::command]
async fn close_buffer(core: State<'_, Core>, network: NetworkId, buffer: String) -> CmdResult<()> {
    core.close_buffer(network, &buffer).map_err(err)
}

#[tauri::command]
async fn backlog(
    core: State<'_, Core>,
    network: NetworkId,
    buffer: String,
    before: Option<i64>,
    limit: Option<u32>,
) -> CmdResult<Vec<StoredMessage>> {
    core.backlog(network, &buffer, before, limit.unwrap_or(200).min(1000))
        .await
        .map_err(err)
}

#[tauri::command]
async fn search(
    core: State<'_, Core>,
    query: String,
    network: Option<NetworkId>,
    buffer: Option<String>,
) -> CmdResult<Vec<StoredMessage>> {
    core.search(&query, network, buffer.as_deref(), 200)
        .await
        .map_err(err)
}

#[tauri::command]
async fn mark_read(
    core: State<'_, Core>,
    network: NetworkId,
    buffer: String,
    time: i64,
) -> CmdResult<()> {
    core.mark_read(network, &buffer, time).map_err(err)
}

#[tauri::command]
async fn trust_certificate(
    core: State<'_, Core>,
    network: NetworkId,
    fingerprint: String,
) -> CmdResult<()> {
    core.trust_certificate(network, &fingerprint)
        .await
        .map_err(err)
}

#[tauri::command]
async fn set_watched(
    core: State<'_, Core>,
    network: NetworkId,
    nick: String,
    watch: bool,
) -> CmdResult<()> {
    core.set_watched(network, &nick, watch).map_err(err)
}

/// App settings plus whether this desktop gave us a tray icon.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AppSettingsView {
    #[serde(flatten)]
    settings: AppSettings,
    tray_available: bool,
}

/// Saves how the window looks.
#[tauri::command]
async fn set_appearance(core: State<'_, Core>, appearance: Appearance) -> CmdResult<Appearance> {
    core.set_appearance(appearance).map_err(err)
}

/// The installed themes (see `themes.rs`).
#[tauri::command]
async fn themes(app: AppHandle) -> CmdResult<Vec<themes::ThemeSource>> {
    themes::read(&themes::directory(&app)?)
}

/// Copies a theme folder in and returns its id.
#[tauri::command]
async fn install_theme(app: AppHandle, source: String) -> CmdResult<String> {
    themes::install(&themes::directory(&app)?, std::path::Path::new(&source))
}

/// Opens the themes folder in the file manager.
#[tauri::command]
async fn open_themes_folder(app: AppHandle) -> CmdResult<()> {
    use tauri_plugin_opener::OpenerExt;
    let dir = themes::directory(&app)?;
    app.opener()
        .open_path(dir.to_string_lossy(), None::<&str>)
        .map_err(|e| format!("Couldn't open {}: {e}", dir.display()))
}

/// Runs a core call that waits for the plugins' thread (starting a plugin
/// compiles it) off the async runtime.
async fn blocking<T: Send + 'static>(
    core: &Core,
    f: impl FnOnce(Core) -> chat_core::Result<T> + Send + 'static,
) -> CmdResult<T> {
    let core = core.clone();
    tauri::async_runtime::spawn_blocking(move || f(core))
        .await
        .map_err(err)?
        .map_err(err)
}

/// The installed plugins.
#[tauri::command]
async fn plugins(core: State<'_, Core>) -> CmdResult<Vec<chat_core::PluginInfo>> {
    blocking(&core, |c| Ok(c.plugins())).await
}

/// Turns a plugin on (granting what it asks for) or off.
#[tauri::command]
async fn set_plugin(
    core: State<'_, Core>,
    id: String,
    on: bool,
) -> CmdResult<chat_core::PluginInfo> {
    blocking(&core, move |c| c.set_plugin(&id, on)).await
}

/// Sets where a plugin may act: everywhere, or only some conversations and networks.
#[tauri::command]
async fn set_plugin_scope(
    core: State<'_, Core>,
    id: String,
    scope: chat_core::PluginScope,
) -> CmdResult<chat_core::PluginInfo> {
    blocking(&core, move |c| c.set_plugin_scope(&id, scope)).await
}

#[tauri::command]
async fn install_plugin(core: State<'_, Core>, source: String) -> CmdResult<chat_core::PluginInfo> {
    blocking(&core, move |c| {
        c.install_plugin(std::path::Path::new(&source))
    })
    .await
}

#[tauri::command]
async fn remove_plugin(core: State<'_, Core>, id: String) -> CmdResult<()> {
    blocking(&core, move |c| c.remove_plugin(&id)).await
}

/// Opens the plugins folder in the file manager.
#[tauri::command]
async fn open_plugins_folder(app: AppHandle, core: State<'_, Core>) -> CmdResult<()> {
    use tauri_plugin_opener::OpenerExt;
    let dir = core
        .plugins_dir()
        .ok_or("This ircx has no plugins folder.")?
        .to_owned();
    app.opener()
        .open_path(dir.to_string_lossy(), None::<&str>)
        .map_err(|e| format!("Couldn't open {}: {e}", dir.display()))
}

#[tauri::command]
async fn app_settings(
    core: State<'_, Core>,
    tray: State<'_, tray::TrayState>,
) -> CmdResult<AppSettingsView> {
    Ok(AppSettingsView {
        settings: core.app_settings(),
        tray_available: tray.enabled,
    })
}

#[tauri::command]
async fn set_app_settings(
    app: AppHandle,
    core: State<'_, Core>,
    tray: State<'_, tray::TrayState>,
    settings: AppSettings,
) -> CmdResult<AppSettingsView> {
    let turning_on = |new: bool, old: bool| new && !old;
    let before = core.app_settings();
    if turning_on(settings.notify_highlights, before.notify_highlights)
        || turning_on(
            settings.notify_direct_messages,
            before.notify_direct_messages,
        )
        || turning_on(settings.notify_watched_online, before.notify_watched_online)
    {
        ask_to_notify(&app)?;
    }
    Ok(AppSettingsView {
        settings: core.set_app_settings(settings).map_err(err)?,
        tray_available: tray.enabled,
    })
}

/// Sets how much a conversation, or with no buffer a whole network, may
/// interrupt you. No level goes back to the defaults.
#[tauri::command]
async fn set_notify_level(
    app: AppHandle,
    core: State<'_, Core>,
    tray: State<'_, tray::TrayState>,
    network: NetworkId,
    buffer: Option<String>,
    level: Option<NotifyLevel>,
) -> CmdResult<AppSettingsView> {
    if matches!(level, Some(NotifyLevel::All | NotifyLevel::Highlights)) {
        ask_to_notify(&app)?;
    }
    Ok(AppSettingsView {
        settings: core
            .set_notify_level(network, buffer.as_deref(), level)
            .map_err(err)?,
        tray_available: tray.enabled,
    })
}

/// You used the window (typed, clicked, scrolled, focused it). The UI sends
/// this at most every 30 seconds; it brings you back from auto-away.
#[tauri::command]
fn activity(core: State<'_, Core>) {
    core.activity();
}

/// Asks the desktop for permission to notify, if it hasn't given it yet.
fn ask_to_notify(app: &AppHandle) -> CmdResult<()> {
    use tauri_plugin_notification::PermissionState;
    if app.notification().permission_state().map_err(err)? != PermissionState::Granted
        && app.notification().request_permission().map_err(err)? != PermissionState::Granted
    {
        return Err("Your desktop refused notifications for ircx. Allow them in its settings and try again.".into());
    }
    Ok(())
}

/// Decides which events become desktop notifications.
#[derive(Default)]
struct Notifier {
    /// Watched nicks whose status we've heard since each network connected.
    /// The first status after connecting is silent; later changes notify.
    presence_seen: HashMap<NetworkId, HashSet<String>>,
}

impl Notifier {
    fn on_event(&mut self, app: &AppHandle, settings: &AppSettings, event: &CoreEvent) {
        match event {
            CoreEvent::Status {
                network,
                status: Status::Connected { .. },
            } => {
                self.presence_seen.remove(network);
            }
            CoreEvent::Presence {
                network,
                nick,
                online,
            } => {
                let first = self
                    .presence_seen
                    .entry(*network)
                    .or_default()
                    .insert(chat_core::buffer_key(nick));
                if !first && *online && settings.notify_watched_online && !quiet(settings) {
                    show(app, format!("{nick} is online"), String::new());
                }
            }
            // The levels and defaults decide; history (sent while we were away) never notifies.
            CoreEvent::Line(line)
                if settings.wants_notification(line)
                    && !quiet(settings)
                    && !window_focused(app) =>
            {
                notify(app, line);
            }
            _ => {}
        }
    }
}

/// Whether quiet hours are on and it's within them, in local time.
fn quiet(settings: &AppSettings) -> bool {
    settings.quiet_hours.as_ref().is_some_and(|q| {
        let now = jiff::Zoned::now();
        q.contains(&format!("{:02}:{:02}", now.hour(), now.minute()))
    })
}

/// Forwards core events to the UI and shows desktop notifications.
async fn forward_events(app: AppHandle, core: Core) {
    let mut events = core.subscribe();
    let mut notifier = Notifier::default();
    loop {
        match events.recv().await {
            Ok(event) => {
                notifier.on_event(&app, &core.app_settings(), &event);
                // TODO(phase 2): batch events per animation frame for busy channels.
                if let Err(e) = app.emit(CORE_EVENT, &event) {
                    tracing::warn!(error = %e, "failed to emit event to UI");
                }
            }
            Err(RecvError::Lagged(n)) => tracing::warn!("UI fell behind; {n} events dropped"),
            Err(RecvError::Closed) => break,
        }
    }
}

fn window_focused(app: &AppHandle) -> bool {
    app.get_webview_window("main")
        .and_then(|w| Some(w.is_visible().ok()? && w.is_focused().ok()?))
        .unwrap_or(false)
}

fn notify(app: &AppHandle, line: &chat_core::Line) {
    let nick = line.nick.as_deref().unwrap_or("Someone");
    let title = if line.buffer.starts_with(['#', '&']) {
        format!("{nick} in {}", line.buffer)
    } else {
        nick.to_owned()
    };
    let mut body = chat_core::strip_formatting(&line.text);
    if body.chars().count() > 200 {
        body = body.chars().take(200).collect::<String>() + "…";
    }
    show(app, title, body);
}

fn show(app: &AppHandle, title: String, body: String) {
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        tracing::warn!(error = %e, "couldn't show notification");
    }
}

/// Before it was named ircx, the app used the identifier `dev.ircclient.desktop`.
/// Move its database (settings and history) into the new data folder once.
/// Only the database: the new folder may already exist (the webview creates
/// it), and the core renames `ircclient.db` to `ircx.db` when it opens.
fn migrate_legacy_data_dir(data_dir: &std::path::Path) {
    let Some(old) = data_dir.parent().map(|p| p.join("dev.ircclient.desktop")) else {
        return;
    };
    let has_db =
        |dir: &std::path::Path| dir.join("ircx.db").exists() || dir.join("ircclient.db").exists();
    if has_db(data_dir) || !old.join("ircclient.db").exists() {
        return;
    }
    if let Err(e) = std::fs::create_dir_all(data_dir) {
        tracing::warn!(error = %e, "couldn't create the data folder");
        return;
    }
    for suffix in ["", "-wal", "-shm"] {
        let name = format!("ircclient.db{suffix}");
        let from = old.join(&name);
        if from.exists()
            && let Err(e) = std::fs::rename(&from, data_dir.join(&name))
        {
            tracing::warn!(error = %e, file = %from.display(), "couldn't move the old database");
            return;
        }
    }
    tracing::info!(from = %old.display(), "moved the database from the old app folder");
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            migrate_legacy_data_dir(&data_dir);
            let core = match Core::open(&data_dir) {
                Ok(core) => core,
                Err(e) => {
                    // Still start, so the user sees the problem instead of nothing.
                    tracing::error!(error = %e, dir = %data_dir.display(), "couldn't open storage; nothing will be saved");
                    Core::in_memory()
                }
            };
            tracing::info!(dir = %data_dir.display(), "data directory");
            app.manage(core.clone());

            let has_tray = tray::create(app.handle());
            app.manage(tray::TrayState { enabled: has_tray });
            themes::watch(app.handle().clone());

            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                // Subscribe before connecting so no early events are missed.
                let forward = tauri::async_runtime::spawn(forward_events(handle, core.clone()));
                core.start();
                // Auto-away: idle long enough goes away on every network.
                let idle_core = core.clone();
                tauri::async_runtime::spawn(async move {
                    let mut every = tokio::time::interval(std::time::Duration::from_secs(15));
                    loop {
                        every.tick().await;
                        idle_core.check_idle();
                    }
                });
                let _ = forward.await;
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            // With a tray icon, closing the window can keep the app running there.
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.state::<tray::TrayState>().enabled
                && window.state::<Core>().app_settings().close_to_tray
            {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            snapshot,
            add_network,
            update_network,
            remove_network,
            connect_network,
            disconnect_network,
            send_input,
            close_buffer,
            backlog,
            fetch_older,
            search,
            trust_certificate,
            mark_read,
            react,
            typing,
            redact,
            bouncer_add,
            bouncer_update,
            set_watched,
            app_settings,
            set_app_settings,
            set_appearance,
            themes,
            install_theme,
            open_themes_folder,
            plugins,
            set_plugin,
            install_plugin,
            remove_plugin,
            open_plugins_folder,
            set_notify_level,
            set_plugin_scope,
            activity,
        ])
        .build(tauri::generate_context!())
        .expect("error while building the app");

    app.run(|app, event| {
        if let RunEvent::ExitRequested { .. } = event {
            // Send QUIT everywhere and write pending history before exiting.
            let core = app.state::<Core>().inner().clone();
            tauri::async_runtime::block_on(core.shutdown());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_the_old_database_even_if_the_new_folder_exists() {
        let root = std::env::temp_dir().join(format!("ircx-migrate-{}", std::process::id()));
        let old = root.join("dev.ircclient.desktop");
        let new = root.join("io.github.sykk.ircx");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(new.join("WebKitCache")).unwrap(); // the webview got there first
        std::fs::write(old.join("ircclient.db"), "db").unwrap();
        std::fs::write(old.join("ircclient.db-wal"), "wal").unwrap();

        migrate_legacy_data_dir(&new);
        assert_eq!(
            std::fs::read_to_string(new.join("ircclient.db")).unwrap(),
            "db"
        );
        assert_eq!(
            std::fs::read_to_string(new.join("ircclient.db-wal")).unwrap(),
            "wal"
        );
        assert!(!old.join("ircclient.db").exists());

        // A database already in the new folder is never replaced.
        std::fs::write(old.join("ircclient.db"), "older").unwrap();
        migrate_legacy_data_dir(&new);
        assert_eq!(
            std::fs::read_to_string(new.join("ircclient.db")).unwrap(),
            "db"
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
