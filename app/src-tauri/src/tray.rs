//! System tray icon: show/hide the window, quit.

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

pub struct TrayState {
    /// Whether the tray icon exists; if not, closing the window quits.
    pub enabled: bool,
}

/// Creates the tray icon. Returns false if the platform can't show one.
pub fn create(app: &AppHandle) -> bool {
    if !tray_supported() {
        tracing::info!(
            "no tray support (install libayatana-appindicator); closing the window will quit"
        );
        return false;
    }
    match build(app) {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!(error = %e, "couldn't create tray icon");
            false
        }
    }
}

fn build(app: &AppHandle) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "Show window", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;
    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip("ircclient")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => show_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

fn show_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn toggle_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        if w.is_visible().unwrap_or(false) {
            let _ = w.hide();
        } else {
            show_window(app);
        }
    }
}

/// On Linux the tray needs libayatana-appindicator (or libappindicator) at
/// runtime; without it, creating the icon aborts the app. Check first.
#[cfg(target_os = "linux")]
fn tray_supported() -> bool {
    const LIBS: &[&str] = &["libayatana-appindicator3.so.1", "libappindicator3.so.1"];
    const DIRS: &[&str] = &[
        "/usr/lib",
        "/usr/lib64",
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib/aarch64-linux-gnu",
        "/usr/local/lib",
    ];
    DIRS.iter().any(|d| {
        LIBS.iter()
            .any(|l| std::path::Path::new(d).join(l).exists())
    })
}

#[cfg(not(target_os = "linux"))]
fn tray_supported() -> bool {
    true
}
