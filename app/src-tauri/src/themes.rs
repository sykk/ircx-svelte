//! The themes folder, laid out as in ircx-old: one folder per theme, holding
//! `theme.json` (name, author, version, appearance), `theme.css` (tokens on
//! `:root`) and optionally `ui.css` (extra rules). This only reads and copies
//! files; the UI checks what's in them (`app/src/lib/theme.js`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

/// The event the UI gets when the folder changes.
pub const CHANGED: &str = "themes-changed";

/// How often the folder is checked for edits: often enough that saving a
/// stylesheet seems to take effect at once.
const POLL: Duration = Duration::from_secs(2);

/// The files a theme is made of. `ui.css` is optional.
const FILES: [&str; 3] = ["theme.json", "theme.css", "ui.css"];

/// A theme's files as they are on disk (missing ones empty, so the UI can
/// say which is missing).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeSource {
    /// The folder name.
    pub id: String,
    pub manifest: String,
    pub stylesheet: String,
    pub ui_stylesheet: String,
}

pub fn directory(app: &AppHandle) -> Result<PathBuf, String> {
    let data = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Couldn't find ircx's data folder: {e}"))?;
    let themes = data.join("themes");
    std::fs::create_dir_all(&themes)
        .map_err(|e| format!("Couldn't open {}: {e}", themes.display()))?;
    Ok(themes)
}

/// One entry per theme folder, sorted by name.
pub fn read(directory: &Path) -> Result<Vec<ThemeSource>, String> {
    let entries = std::fs::read_dir(directory)
        .map_err(|e| format!("Couldn't read {}: {e}", directory.display()))?;
    let mut themes = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(id) = theme_id(&path) else { continue };
        let file = |name: &str| std::fs::read_to_string(path.join(name)).unwrap_or_default();
        themes.push(ThemeSource {
            manifest: file("theme.json"),
            stylesheet: file("theme.css"),
            ui_stylesheet: file("ui.css"),
            id,
        });
    }
    themes.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(themes)
}

/// A folder's name, if it can be a theme (not hidden, and not a name the
/// built-in themes use).
fn theme_id(path: &Path) -> Option<String> {
    if !path.is_dir() {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    if name.starts_with('.') || ["system", "dark", "light"].contains(&name) {
        return None;
    }
    Some(name.to_owned())
}

/// Copies a theme folder in (only its theme files) and returns its id.
pub fn install(directory: &Path, source: &Path) -> Result<String, String> {
    let Some(id) = theme_id(source) else {
        return Err(format!(
            "{} isn't a theme folder. Pick the folder holding theme.json and theme.css.",
            source.display()
        ));
    };
    for required in ["theme.json", "theme.css"] {
        if !source.join(required).is_file() {
            return Err(format!(
                "{id} has no {required}. A theme is a folder holding theme.json and theme.css."
            ));
        }
    }
    let target = directory.join(&id);
    if same_place(source, &target) {
        return Err(format!("{id} is already installed."));
    }
    std::fs::create_dir_all(&target)
        .map_err(|e| format!("Couldn't create {}: {e}", target.display()))?;
    for name in FILES {
        let from = source.join(name);
        if !from.is_file() {
            // A reinstall without ui.css mustn't keep the old one.
            let _ = std::fs::remove_file(target.join(name));
            continue;
        }
        std::fs::copy(&from, target.join(name))
            .map_err(|e| format!("Couldn't copy {}: {e}", from.display()))?;
    }
    Ok(id)
}

fn same_place(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// Tells the UI whenever the folder changes on disk. Polling metadata is
/// enough for a handful of small files (and editors that save through a
/// temporary file would trip a watcher twice anyway).
pub fn watch(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let Ok(dir) = directory(&app).inspect_err(|e| tracing::warn!(error = %e)) else {
            return;
        };
        let mut known = fingerprint(&dir);
        loop {
            tokio::time::sleep(POLL).await;
            let now = fingerprint(&dir);
            if now == known {
                continue;
            }
            known = now;
            match read(&dir) {
                Ok(themes) => {
                    let _ = app.emit(CHANGED, &themes);
                }
                Err(e) => tracing::warn!(error = %e),
            }
        }
    });
}

type Mark = (String, u64, Option<std::time::SystemTime>);

fn fingerprint(dir: &Path) -> Vec<Mark> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut marks = Vec::new();
    for entry in entries.flatten() {
        let Some(id) = theme_id(&entry.path()) else {
            continue;
        };
        for name in FILES {
            if let Ok(meta) = std::fs::metadata(entry.path().join(name)) {
                marks.push((format!("{id}/{name}"), meta.len(), meta.modified().ok()));
            }
        }
    }
    marks.sort();
    marks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, body) in files {
            std::fs::write(dir.path().join(name), body).unwrap();
        }
        dir
    }

    #[test]
    fn installs_only_theme_files_and_reads_them_back() {
        let themes = tempfile::tempdir().unwrap();
        let parent = tempfile::tempdir().unwrap();
        let source = parent.path().join("neon");
        std::fs::create_dir(&source).unwrap();
        for (name, body) in [
            ("theme.json", "{}"),
            ("theme.css", ":root{}"),
            ("ui.css", "a{}"),
            ("notes.txt", "x"),
        ] {
            std::fs::write(source.join(name), body).unwrap();
        }
        assert_eq!(install(themes.path(), &source).unwrap(), "neon");
        assert!(!themes.path().join("neon/notes.txt").exists());

        // Reinstalling without ui.css drops the old one.
        std::fs::remove_file(source.join("ui.css")).unwrap();
        install(themes.path(), &source).unwrap();
        let read = read(themes.path()).unwrap();
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].stylesheet, ":root{}");
        assert_eq!(read[0].ui_stylesheet, "");

        // Installing the installed folder onto itself is refused.
        let again = install(themes.path(), &themes.path().join("neon")).unwrap_err();
        assert!(again.contains("already installed"), "{again}");
    }

    #[test]
    fn refuses_folders_that_are_not_themes() {
        let themes = tempfile::tempdir().unwrap();
        let no_css = folder(&[("theme.json", "{}")]);
        let e = install(themes.path(), no_css.path()).unwrap_err();
        assert!(e.contains("theme.css"), "{e}");
        let file = no_css.path().join("theme.json");
        assert!(install(themes.path(), &file).is_err());
        // Built-in names and hidden folders aren't read as themes.
        for name in ["dark", ".hidden"] {
            std::fs::create_dir(themes.path().join(name)).unwrap();
        }
        assert!(read(themes.path()).unwrap().is_empty());
    }
}
