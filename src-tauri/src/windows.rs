//! Project windows: besides the main one, a window per folder that only lists the
//! conversations working in it (`index.html?project=<path>`).

use std::hash::{DefaultHasher, Hash, Hasher};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

/// Whether `url` is Odesk's own page. Anything else shown in the window would look like Odesk,
/// with no address to tell it apart.
pub(crate) fn is_own_page(url: &tauri::Url) -> bool {
    match url.scheme() {
        "tauri" => url.host_str() == Some("localhost"),
        "about" => url.path() == "blank",
        // `npm run dev` serves the page from this machine.
        "http" => {
            cfg!(debug_assertions) && matches!(url.host_str(), Some("localhost" | "127.0.0.1"))
        }
        _ => false,
    }
}

/// No window ever leaves Odesk's page: a link clicked in an answer or a preview opens in the
/// browser (the page asks for it), and one the page did not catch goes nowhere.
pub fn stay_home<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri::plugin::Builder::new("stay-home")
        .on_navigation(|_, url| is_own_page(url))
        .build()
}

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

/// Desktop notification on Linux via `notify-send --action=default=Open`: clicking the
/// notification brings this window forward and emits `notif-clicked` with `key` so the UI
/// opens the tab that asked for attention. Returns `false` when `notify-send` is unavailable
/// (or on non-Linux), so the UI falls back to Tauri's notification plugin.
#[tauri::command]
pub fn notify_tab(
    app: AppHandle,
    window: tauri::WebviewWindow,
    key: String,
    title: String,
    body: String,
) -> bool {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (app, window, key, title, body);
        false
    }
    #[cfg(target_os = "linux")]
    {
        use std::process::{Command, Stdio};
        use tauri::Emitter;
        let Ok(child) = Command::new("notify-send")
            .args([
                "--app-name=Odesk",
                "--action=default=Open",
                "--",
                &title,
                &body,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        std::thread::spawn(move || {
            let Ok(out) = child.wait_with_output() else {
                return;
            };
            if String::from_utf8_lossy(&out.stdout).trim() == "default" {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
                if !key.is_empty() {
                    let _ = app.emit_to(window.label(), "notif-clicked", key);
                }
            }
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_odesk_s_own_page_is_shown() {
        let own = |u: &str| is_own_page(&u.parse().unwrap());
        assert!(own("tauri://localhost/index.html?project=%2Fhome%2Fme"));
        assert!(own("about:blank"));
        assert!(!own("https://example.com/"));
        assert!(!own("https://localhost.example.com/"));
        assert!(!own("tauri://example.com/"));
        assert!(!own("file:///etc/passwd"));
        assert!(!own("javascript:alert(1)"));
        assert!(!own("data:text/html,x"));
    }
}
