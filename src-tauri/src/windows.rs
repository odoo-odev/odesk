//! Project windows: besides the main one, a window per folder that only lists the
//! conversations working in it (`index.html?project=<path>`).

use std::hash::{DefaultHasher, Hash, Hasher};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

/// Percent-encode `s` for a URL query value.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// Open the window of the folder `path`, or bring it forward when it is open already.
/// Async: creating a window from a synchronous command can deadlock on some platforms.
#[tauri::command]
pub async fn open_project_window(app: AppHandle, path: String) -> Result<(), String> {
    let path = path.trim_end_matches('/').to_string();
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    let label = format!("project-{:x}", hasher.finish());
    if let Some(window) = app.get_webview_window(&label) {
        let _ = window.unminimize();
        let _ = window.show();
        return window.set_focus().map_err(|e| e.to_string());
    }
    let name = path
        .rsplit('/')
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or("~");
    let url = WebviewUrl::App(format!("index.html?project={}", encode(&path)).into());
    let builder = WebviewWindowBuilder::new(&app, label, url)
        .title(format!("{name} — Odesk"))
        .inner_size(1100.0, 760.0)
        .min_inner_size(820.0, 520.0);
    // As the main window (tauri.conf.json); macOS needs the private API feature for it.
    #[cfg(not(target_os = "macos"))]
    let builder = builder.transparent(true);
    builder.build().map(|_| ()).map_err(|e| e.to_string())
}

/// Open a window scoped to the profile `id` (`index.html?profile=<id>`), or bring it
/// forward when it is open already.
#[tauri::command]
pub async fn open_profile_window(
    app: AppHandle,
    id: String,
    name: Option<String>,
) -> Result<(), String> {
    let id = id.trim().to_string();
    if id.is_empty() {
        return Err("empty profile id".into());
    }
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    let label = format!("profile-{:x}", hasher.finish());
    if let Some(window) = app.get_webview_window(&label) {
        let _ = window.unminimize();
        let _ = window.show();
        return window.set_focus().map_err(|e| e.to_string());
    }
    let title = name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&id);
    let url = WebviewUrl::App(format!("index.html?profile={}", encode(&id)).into());
    let builder = WebviewWindowBuilder::new(&app, label, url)
        .title(format!("{title} — Odesk"))
        .inner_size(1100.0, 760.0)
        .min_inner_size(820.0, 520.0);
    #[cfg(not(target_os = "macos"))]
    let builder = builder.transparent(true);
    builder.build().map(|_| ()).map_err(|e| e.to_string())
}

/// Bring the window `label` forward: a conversation that runs there was asked for elsewhere.
#[tauri::command]
pub fn focus_window(app: AppHandle, label: String) -> Result<(), String> {
    let window = app
        .get_webview_window(&label)
        .ok_or_else(|| format!("no window {label}"))?;
    let _ = window.unminimize();
    let _ = window.show();
    window.set_focus().map_err(|e| e.to_string())
}

/// Scale the whole calling window, text, buttons and terminal alike (Settings → Interface
/// → Interface size). Bounded so a stray value cannot make the window unusable.
#[tauri::command]
pub fn set_ui_zoom(window: tauri::WebviewWindow, scale: f64) -> Result<(), String> {
    window
        .set_zoom(scale.clamp(0.8, 1.6))
        .map_err(|e| e.to_string())
}
