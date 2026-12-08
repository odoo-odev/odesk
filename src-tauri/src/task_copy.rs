//! Whether the clipboard holds a task copied out of Odoo, for the task step of the wizard.
//!
//! Odoo's html editor files what it copies under its own type, which the browser carries in a
//! custom-data flavour next to the HTML; Chromium also gives the page it was copied on, so the
//! task's number. Only those flavours are read: never the description itself, which odev reads.

use crate::system::CLIP_TIMEOUT;
use serde::Serialize;

const ODOO_MARK: &[u8] = b"vnd.odoo.odoo-editor";
const CUSTOM_DATA: [&str; 2] = [
    "chromium/x-web-custom-data",
    "application/x-moz-custom-clipdata",
];
/// Firefox's flavour names only the site (https://www.odoo.com), so no task from it.
const SOURCE_URL: [&str; 2] = ["chromium/x-source-url", "text/x-moz-url-priv"];

#[derive(Serialize, Default, PartialEq, Debug)]
pub struct TaskCopy {
    /// Copied in an Odoo editor: odev reads it at once, with no Enter to press.
    odoo: bool,
    /// The odoo.com task it was copied from, when the browser says (Chromium).
    task: Option<String>,
}

/// One clipboard flavour, read through GTK inside Odesk. Not with wl-paste: on GNOME it opens a
/// window of its own, which takes the focus; Odesk checks the clipboard each time it gets the
/// focus back, so each check started another, and the dock filled with them. macOS names the
/// flavours otherwise: not read there yet.
#[cfg(target_os = "linux")]
fn flavour(app: &tauri::AppHandle, mime: &'static str) -> Option<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    app.run_on_main_thread(move || {
        let board = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
        board.request_contents(&gtk::gdk::Atom::intern(mime), move |_, data| {
            let _ = tx.send(if data.length() > 0 {
                data.data()
            } else {
                Vec::new()
            });
        });
    })
    .ok()?;
    rx.recv_timeout(CLIP_TIMEOUT)
        .ok()
        .filter(|raw| !raw.is_empty())
}
#[cfg(not(target_os = "linux"))]
fn flavour(_: &tauri::AppHandle, _: &'static str) -> Option<Vec<u8>> {
    None
}

/// The bytes without their NULs: Chromium writes UTF-16, which leaves ASCII readable this way.
fn ascii(raw: &[u8]) -> Vec<u8> {
    raw.iter().copied().filter(|b| *b != 0).collect()
}

fn has_odoo_mark(raw: &[u8]) -> bool {
    ascii(raw).windows(ODOO_MARK.len()).any(|w| w == ODOO_MARK)
}

fn source_url(raw: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(&ascii(raw)).into_owned();
    let url = text.trim_start_matches('\u{feff}').lines().next()?.trim();
    (url.starts_with("https://") || url.starts_with("http://")).then(|| url.to_string())
}

/// The digits starting `s`, when they run to its end or to a `/`, `?`, `#` or `&`.
fn leading_id(s: &str) -> Option<String> {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let rest = &s[end..];
    (end > 0 && (rest.is_empty() || rest.starts_with(['/', '?', '#', '&'])))
        .then(|| s[..end].to_string())
}

/// The task id of an odoo.com task url (`/odoo/project/549/tasks/123`, `/my-tasks/123`,
/// `/web#id=123&model=project.task`), None for any other page.
pub fn task_id(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = rest[..end].split(':').next()?.to_ascii_lowercase();
    if host != "odoo.com" && !host.ends_with(".odoo.com") {
        return None;
    }
    let after = &rest[end..];
    for marker in ["/tasks/", "/task/", "/my-tasks/", "/project.task/"] {
        if let Some(id) = after
            .match_indices(marker)
            .find_map(|(i, m)| leading_id(&after[i + m.len()..]))
        {
            return Some(id);
        }
    }
    if !after.contains("model=project.task") {
        return None;
    }
    ["#id=", "?id=", "&id="].iter().find_map(|m| {
        after
            .find(m)
            .and_then(|i| leading_id(&after[i + m.len()..]))
    })
}

fn read_task_copy(app: &tauri::AppHandle) -> TaskCopy {
    let odoo = CUSTOM_DATA
        .iter()
        .any(|m| flavour(app, m).is_some_and(|raw| has_odoo_mark(&raw)));
    if !odoo {
        return TaskCopy::default();
    }
    let task = SOURCE_URL
        .iter()
        .find_map(|m| flavour(app, m).as_deref().and_then(source_url))
        .and_then(|url| task_id(&url));
    TaskCopy { odoo, task }
}

/// What the clipboard says about a task copied out of Odoo (see [`TaskCopy`]). Async: GTK answers
/// on the main thread, which must stay free meanwhile.
#[tauri::command]
pub async fn task_copy(app: tauri::AppHandle) -> TaskCopy {
    tauri::async_runtime::spawn_blocking(move || read_task_copy(&app))
        .await
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16le(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn odoo_mark_through_utf16_and_length_prefixes() {
        let mut chromium = vec![0x40, 0, 0, 0, 1, 0, 0, 0];
        chromium.extend(utf16le("application/vnd.odoo.odoo-editor"));
        assert!(has_odoo_mark(&chromium));
        let mut firefox = vec![0, 0, 0, 1, 0, 0, 0, 0x40];
        firefox.extend(
            "application/vnd.odoo.odoo-editor"
                .encode_utf16()
                .flat_map(u16::to_be_bytes),
        );
        assert!(has_odoo_mark(&firefox));
        assert!(!has_odoo_mark(&utf16le("text/x-other-editor")));
    }

    #[test]
    fn source_url_first_line_only() {
        assert_eq!(
            source_url(b"https://www.odoo.com/odoo/project/549/tasks/6763413\nThe task").as_deref(),
            Some("https://www.odoo.com/odoo/project/549/tasks/6763413")
        );
        assert_eq!(
            source_url(&utf16le("https://www.odoo.com")).as_deref(),
            Some("https://www.odoo.com")
        );
        assert_eq!(source_url(b"about:blank"), None);
    }

    #[test]
    fn task_ids_of_odoo_com_urls() {
        let id = |u| task_id(u);
        assert_eq!(
            id("https://www.odoo.com/odoo/project/549/tasks/6763413").as_deref(),
            Some("6763413")
        );
        assert_eq!(
            id("https://www.odoo.com/odoo/my-tasks/123456?debug=1").as_deref(),
            Some("123456")
        );
        assert_eq!(
            id("https://www.odoo.com/odoo/project.task/42/").as_deref(),
            Some("42")
        );
        assert_eq!(
            id("https://www.odoo.com/web#id=99&model=project.task&view_type=form").as_deref(),
            Some("99")
        );
        assert_eq!(id("https://www.odoo.com"), None);
        assert_eq!(id("https://www.odoo.com/odoo/project/549"), None);
        assert_eq!(id("https://www.odoo.com/web#id=99&model=res.partner"), None);
        assert_eq!(id("https://evil.com/odoo.com/tasks/1"), None);
        assert_eq!(id("https://odoo.com.evil.com/tasks/1"), None);
        assert_eq!(id("https://www.odoo.com/tasks/12abc"), None);
    }
}
