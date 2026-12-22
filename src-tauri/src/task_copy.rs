//! Whether the clipboard holds a task copied out of Odoo, for the task step of the wizard.
//!
//! Odoo's html editor files what it copies under its own type, which the browser carries in a
//! custom-data flavour next to the HTML; Chromium also gives the page it was copied on, so the
//! task's number. Only those flavours are read: never the description itself, which odev reads.
//!
//! Odesk's browser button (see [`crate::bookmarklet`]) adds its own mark to the copy,
//! `odesk-task:<id>:<stamp>[:<database>[:<title>]];`, the title percent-encoded: the stamp tells one click from the next, so a copy is
//! offered once, the id comes along in any browser, Firefox included, and so does the host of the
//! client's database when the task names one, and the task's title, shown so the user sees which
//! task they copied. The database only fills a field the user checks.

use serde::Serialize;

const ODOO_MARK: &[u8] = b"vnd.odoo.odoo-editor";
const ODESK_MARK: &[u8] = b"odesk-task:";
#[cfg(not(target_os = "macos"))]
const CUSTOM_DATA: &[&str] = &[
    "chromium/x-web-custom-data",
    "application/x-moz-custom-clipdata",
];
/// The same on macOS, where each browser names them its own way: Chromium, Firefox, Safari.
#[cfg(target_os = "macos")]
const CUSTOM_DATA: &[&str] = &[
    "org.chromium.web-custom-data",
    "org.mozilla.custom-clipdata",
    "com.apple.WebKit.custom-pasteboard-data",
];
/// Firefox's flavour names only the site (https://www.odoo.com), so no task from it.
#[cfg(not(target_os = "macos"))]
const SOURCE_URL: &[&str] = &["chromium/x-source-url", "text/x-moz-url-priv"];
#[cfg(target_os = "macos")]
const SOURCE_URL: &[&str] = &["org.chromium.source-url"];

#[derive(Serialize, Default, PartialEq, Debug)]
pub struct TaskCopy {
    /// Copied in an Odoo editor: odev reads it at once, with no Enter to press.
    odoo: bool,
    /// The odoo.com task it was copied from, when the browser or Odesk's button says.
    task: Option<String>,
    /// Copied with Odesk's browser button: the stamp of that click.
    stamp: Option<String>,
    /// The host of the client's database (acme.odoo.com), when the button found it on the task.
    db: Option<String>,
    /// The task's title, when Odesk's button copied it (older buttons do not).
    title: Option<String>,
}

/// What Odesk's mark carries: the task id (empty off odoo.com), the click's stamp, the database.
#[derive(PartialEq, Debug)]
struct Mark {
    id: String,
    stamp: String,
    db: Option<String>,
    title: Option<String>,
}

/// A host name, and only that: it ends up in a field of the wizard, then in `odev info`.
fn is_host(s: &str) -> bool {
    s.len() <= 253
        && s.contains('.')
        && s.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// The longest title shown: it only tells one task from another.
const TITLE_MAX: usize = 200;

/// A title as the wizard shows it: decoded, on one line, without control characters, cut short.
fn clean_title(raw: &str) -> Option<String> {
    let text = crate::agents::percent_decode(raw);
    let one_line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(TITLE_MAX)
        .collect();
    let title = one_line.split_whitespace().collect::<Vec<_>>().join(" ");
    (!title.is_empty()).then_some(title)
}

/// Odesk's mark, when the copy carries it. A database that is not a plain host is dropped.
fn odesk_mark(raw: &[u8]) -> Option<Mark> {
    let text = ascii(raw);
    let at = text
        .windows(ODESK_MARK.len())
        .position(|w| w == ODESK_MARK)?;
    let rest = &text[at + ODESK_MARK.len()..];
    let end = rest.iter().position(|b| *b == b';')?;
    let (id, rest) = std::str::from_utf8(&rest[..end]).ok()?.split_once(':')?;
    let mut fields = rest.splitn(3, ':');
    let stamp = fields.next().unwrap_or_default();
    let db = fields.next();
    let title = fields.next();
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    (digits(id) && !stamp.is_empty() && digits(stamp)).then(|| Mark {
        id: id.to_string(),
        stamp: stamp.to_string(),
        db: db.filter(|d| is_host(d)).map(str::to_string),
        title: title.and_then(clean_title),
    })
}

/// One clipboard flavour, read through GTK inside Odesk. Not with wl-paste: on GNOME it opens a
/// window of its own, which takes the focus; Odesk checks the clipboard each time it gets the
/// focus back, so each check started another, and the dock filled with them.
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
    rx.recv_timeout(crate::system::CLIP_TIMEOUT)
        .ok()
        .filter(|raw| !raw.is_empty())
}
/// One clipboard flavour, read from the pasteboard. Its types are looked at first: macOS may ask
/// the user before an app reads what another one copied, which only a browser's copy is worth.
/// For the same reason, nothing is read until the browser button is turned on.
#[cfg(target_os = "macos")]
fn flavour(app: &tauri::AppHandle, uti: &'static str) -> Option<Vec<u8>> {
    use objc2_app_kit::NSPasteboard;
    use objc2_foundation::NSString;
    if !crate::gates::bookmarklet_authorized() {
        return None;
    }
    let (tx, rx) = std::sync::mpsc::channel::<Option<Vec<u8>>>();
    app.run_on_main_thread(move || {
        let board = NSPasteboard::generalPasteboard();
        let uti = NSString::from_str(uti);
        let there = board.types().is_some_and(|t| t.containsObject(&uti));
        let data = there.then(|| board.dataForType(&uti)).flatten();
        let _ = tx.send(data.map(|d| d.to_vec()));
    })
    .ok()?;
    // No short timeout: the user may be answering macOS's question.
    rx.recv().ok().flatten().filter(|raw| !raw.is_empty())
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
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
/// `/web#id=123&model=project.task`), None for any other page. On a sub-task the url names its
/// parent first (`/tasks/1/project.task/2`): the last id is the open one.
pub fn task_id(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = rest[..end].split(':').next()?.to_ascii_lowercase();
    if host != "odoo.com" && !host.ends_with(".odoo.com") {
        return None;
    }
    let after = &rest[end..];
    let last = ["/tasks/", "/task/", "/my-tasks/", "/project.task/"]
        .iter()
        .flat_map(|marker| after.match_indices(marker))
        .filter_map(|(i, m)| Some((i, leading_id(&after[i + m.len()..])?)))
        .max_by_key(|(i, _)| *i);
    if let Some((_, id)) = last {
        return Some(id);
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
    let Some(custom) = CUSTOM_DATA
        .iter()
        .filter_map(|m| flavour(app, m))
        .find(|raw| has_odoo_mark(raw))
    else {
        return TaskCopy::default();
    };
    let mark = odesk_mark(&custom);
    let task = SOURCE_URL
        .iter()
        .find_map(|m| flavour(app, m).as_deref().and_then(source_url))
        .and_then(|url| task_id(&url))
        .or_else(|| {
            mark.as_ref()
                .map(|m| m.id.clone())
                .filter(|id| !id.is_empty())
        });
    let (stamp, db, title) = mark.map_or((None, None, None), |m| (Some(m.stamp), m.db, m.title));
    TaskCopy {
        odoo: true,
        task,
        stamp,
        db,
        title,
    }
}

/// What the clipboard says about a task copied out of Odoo (see [`TaskCopy`]). Async: it is read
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
    fn marks_in_safari_custom_data() {
        // WebKit: a 4-byte length, a byte saying one byte per character, then the text.
        let mut safari = vec![1, 0, 0, 0];
        for part in [
            "https://www.odoo.com",
            "application/vnd.odoo.odoo-editor",
            "text/x-odesk-task",
            "odesk-task:7:42:cykero.odoo.com:Stock;",
        ] {
            safari.extend((part.len() as u32).to_le_bytes());
            safari.push(1);
            safari.extend(part.as_bytes());
        }
        assert!(has_odoo_mark(&safari));
        let mark = odesk_mark(&safari).unwrap();
        assert_eq!((mark.id.as_str(), mark.stamp.as_str()), ("7", "42"));
        assert_eq!(mark.title.as_deref(), Some("Stock"));
    }

    #[test]
    fn odesk_mark_in_custom_data() {
        let mut chromium = vec![0x40, 0, 0, 0, 2, 0, 0, 0];
        chromium.extend(utf16le("text/x-odesk-task"));
        chromium.extend([0x1c, 0, 0, 0]);
        chromium.extend(utf16le("odesk-task:6763413:1733790000000;"));
        let mark = |id: &str, stamp: &str, db: Option<&str>| {
            Some(Mark {
                id: id.into(),
                stamp: stamp.into(),
                db: db.map(Into::into),
                title: None,
            })
        };
        assert_eq!(
            odesk_mark(&chromium),
            mark("6763413", "1733790000000", None)
        );
        assert_eq!(odesk_mark(b"odesk-task::42;"), mark("", "42", None));
        assert_eq!(
            odesk_mark(b"odesk-task:7:42:cykero.odoo.com;"),
            mark("7", "42", Some("cykero.odoo.com"))
        );
        assert_eq!(
            odesk_mark(b"odesk-task:7:42:x.odoo.com/../evil;"),
            mark("7", "42", None)
        );
        assert_eq!(
            odesk_mark(b"odesk-task:7:42:-bad.com;"),
            mark("7", "42", None)
        );
        assert_eq!(
            odesk_mark(b"odesk-task:7:42:localhost;"),
            mark("7", "42", None)
        );
        // The title, after the database (empty when the task names none), percent-encoded.
        let titled = odesk_mark(b"odesk-task:7:42::Stock%20%3A%20report%0Aon%3B%20sales;").unwrap();
        assert_eq!(titled.db, None);
        assert_eq!(titled.title.as_deref(), Some("Stock : report on; sales"));
        let titled = odesk_mark(b"odesk-task:7:42:cykero.odoo.com:%C3%89t%C3%A9;").unwrap();
        assert_eq!(titled.db.as_deref(), Some("cykero.odoo.com"));
        assert_eq!(titled.title.as_deref(), Some("Été"));
        assert_eq!(odesk_mark(b"odesk-task:7:42::%20;").unwrap().title, None);
        assert_eq!(odesk_mark(b"odesk-task:12:;"), None);
        assert_eq!(odesk_mark(b"odesk-task:1a:2;"), None);
        assert_eq!(odesk_mark(b"odesk-task:12:34"), None);
        assert_eq!(odesk_mark(&utf16le("text/x-odesk-task")), None);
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
        assert_eq!(
            id("https://www.odoo.com/odoo/project/549/tasks/6537289/project.task/6802167")
                .as_deref(),
            Some("6802167")
        );
        assert_eq!(id("https://www.odoo.com"), None);
        assert_eq!(id("https://www.odoo.com/odoo/project/549"), None);
        assert_eq!(id("https://www.odoo.com/web#id=99&model=res.partner"), None);
        assert_eq!(id("https://evil.com/odoo.com/tasks/1"), None);
        assert_eq!(id("https://odoo.com.evil.com/tasks/1"), None);
        assert_eq!(id("https://www.odoo.com/tasks/12abc"), None);
    }
}
