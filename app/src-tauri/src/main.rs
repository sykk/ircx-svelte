// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod tray;

use chat_core::{Core, CoreEvent, NetworkForm, NetworkId, NetworkInfo, Snapshot, StoredMessage};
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
) -> CmdResult<()> {
    core.input(network, &buffer, &text).map_err(err)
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

/// Forwards core events to the UI, and shows a notification for highlights
/// when the window isn't focused.
async fn forward_events(app: AppHandle, core: Core) {
    let mut events = core.subscribe();
    loop {
        match events.recv().await {
            Ok(event) => {
                if let CoreEvent::Line(line) = &event
                    && line.highlight
                    && !window_focused(&app)
                {
                    notify(&app, line);
                }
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
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        tracing::warn!(error = %e, "couldn't show notification");
    }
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
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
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

            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                // Subscribe before connecting so no early events are missed.
                let forward = tauri::async_runtime::spawn(forward_events(handle, core.clone()));
                core.start();
                let _ = forward.await;
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            // With a tray icon, closing the window keeps the app running there.
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.state::<tray::TrayState>().enabled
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
            search,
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
