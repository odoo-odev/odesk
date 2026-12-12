//! The page that installs Odesk's browser button: a bookmark which, on an Odoo task, copies it
//! with a mark Odesk recognises (see [`crate::task_copy`]).
//!
//! The button has to be dragged to the browser's bookmarks bar, which only works from a page
//! open in that browser: the page, written by the front-end in the user's language, is saved
//! under Odesk's settings folder and opened there. Nothing else is written or run.
//!
//! Once it copied a task, the button opens `odesk://task`: the link starts Odesk, or brings the
//! running one forward, which then reads the clipboard. The link carries nothing (the task is on
//! the clipboard) and any other `odesk://` link is ignored, so a page can make it do no more than
//! the user's own click on the button.
//!
//! All of it is off until the command line turns it on (`odesk --bookmarklet on`, see
//! [`crate::gates`]).

use std::fs;
use tauri::{AppHandle, Emitter, Manager};

const PAGE: &str = "bookmarklet.html";

/// `path` as a `file://` url, every byte but the unreserved ones percent-encoded.
fn file_url(path: &std::path::Path) -> String {
    let encoded: String = path
        .to_string_lossy()
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    format!("file://{encoded}")
}

/// Write the install page `html` and open it in the user's browser (`browser`, as for links).
#[tauri::command]
pub async fn open_bookmarklet_page(
    app: tauri::AppHandle,
    html: String,
    browser: Option<String>,
    lang: Option<String>,
) -> Result<(), String> {
    if !crate::gates::bookmarklet_authorized() {
        return Err("The browser button is not turned on (odesk --bookmarklet on).".into());
    }
    let dir = crate::config::desk_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(PAGE);
    fs::write(&path, html).map_err(|e| format!("{}: {e}", path.display()))?;
    crate::system::open_in_browser(app, file_url(&path), browser, lang).await
}

fn is_task_link(url: &str) -> bool {
    url.trim_end_matches('/')
        .eq_ignore_ascii_case("odesk://task")
}

/// Show the main window and give it the focus (the desktop may only flag it as waiting).
pub fn bring_forward(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn on_links(app: &AppHandle, urls: &[String]) {
    if crate::gates::bookmarklet_authorized() && urls.iter().any(|u| is_task_link(u)) {
        bring_forward(app);
        let _ = app.emit_to("main", "task-link", ());
    }
}

/// Listen to the `odesk://` links. A dev build points them at itself: installed, the package's
/// desktop entry declares them.
pub fn setup_links(app: &tauri::App) {
    use tauri_plugin_deep_link::DeepLinkExt;
    #[cfg(all(debug_assertions, target_os = "linux"))]
    if let Err(e) = app.deep_link().register_all() {
        eprintln!("odesk:// links: {e}");
    }
    let handle = app.handle().clone();
    app.deep_link().on_open_url(move |event| {
        let urls: Vec<String> = event.urls().iter().map(|u| u.to_string()).collect();
        on_links(&handle, &urls);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_task_link() {
        assert!(is_task_link("odesk://task"));
        assert!(is_task_link("odesk://task/"));
        assert!(!is_task_link("odesk://task?x=1"));
        assert!(!is_task_link("odesk://run"));
        assert!(!is_task_link("https://odesk/task"));
    }

    #[test]
    fn file_urls_are_encoded() {
        assert_eq!(
            file_url(std::path::Path::new(
                "/home/a b/.config/odev-desk/bookmarklet.html"
            )),
            "file:///home/a%20b/.config/odev-desk/bookmarklet.html"
        );
    }
}
