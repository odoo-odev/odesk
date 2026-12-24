//! Pasting an image into a conversation (Linux). The sandbox no longer reaches the display, so
//! the agent cannot read the clipboard itself: odev (`--clipboard`) puts `xclip` / `wl-paste`
//! stand-ins in a folder of the conversation that serve only `image.png` there. When the user
//! pastes an image, Odesk saves it there for a few seconds, then sends Ctrl+V.
//!
//! The agent so only ever sees an image the user pasted, never the rest of the clipboard.
//! The folder is `$XDG_DATA_HOME/odesk/clipboard/<conversation>`: not under Odesk's config,
//! which no agent may see.

use crate::config::home;
use crate::files::encode_base64;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The plugin file whose presence says odev knows `--clipboard`.
const PLUGIN_FEATURE: &str = ".config/odev/plugins/odev_plugin_ai/common/clipboard.py";
/// How long a pasted image stays readable: the agent reads it right after Ctrl+V.
const IMAGE_TTL: Duration = Duration::from_secs(30);
/// A folder untouched this long is dropped (a conversation long gone).
const FOLDER_TTL: Duration = Duration::from_secs(30 * 24 * 3600);

fn root() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| home().join(".local/share"))
        .join("odesk")
        .join("clipboard")
}

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A folder of `root()`, one level down, and nothing else.
fn own_folder(folder: &str) -> Option<PathBuf> {
    let path = PathBuf::from(folder);
    let name = path.file_name()?.to_str()?;
    (valid_key(name) && path.parent()? == root()).then_some(path)
}

fn prune(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|age| age > FOLDER_TTL);
        if old {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// The clipboard folder of the conversation run under `key`, for `odev ai --clipboard`, or
/// nothing where it does not apply: not Linux, or an odev without the option.
#[tauri::command]
pub fn clip_folder(key: String) -> Option<String> {
    if !cfg!(target_os = "linux") || !valid_key(&key) || !home().join(PLUGIN_FEATURE).is_file() {
        return None;
    }
    let root = root();
    prune(&root);
    let folder = root.join(&key);
    let _ = fs::remove_file(folder.join("image.png"));
    fs::create_dir_all(&folder).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&folder, fs::Permissions::from_mode(0o700));
    }
    Some(folder.to_string_lossy().into_owned())
}

/// Save the clipboard's image into `folder` (see [`clip_folder`]) for the agent's next read, and
/// drop it again after [`IMAGE_TTL`]. True when an image was saved.
#[tauri::command]
pub async fn clip_stage(app: tauri::AppHandle, folder: String) -> Result<bool, String> {
    let Some(folder) = own_folder(&folder) else {
        return Err("Not a clipboard folder of Odesk".into());
    };
    let Some(png) = clipboard_png(&app) else {
        return Ok(false);
    };
    let image = folder.join("image.png");
    write_image(&image, &png).map_err(|e| e.to_string())?;
    std::thread::spawn(move || {
        std::thread::sleep(IMAGE_TTL);
        let fresh = fs::metadata(&image)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|age| age < IMAGE_TTL);
        if !fresh {
            let _ = fs::remove_file(&image);
        }
    });
    Ok(true)
}

/// The clipboard's image as a PNG `data:` URL, for a paste in the chat the webview shows nothing
/// of. None when it holds no image, and where GTK does not read it (not Linux).
#[tauri::command]
pub async fn clip_image(app: tauri::AppHandle) -> Option<String> {
    let png = tauri::async_runtime::spawn_blocking(move || clipboard_png(&app));
    let png = png.await.ok().flatten()?;
    Some(format!("data:image/png;base64,{}", encode_base64(&png)))
}

fn write_image(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    }
    fs::rename(&tmp, path)
}

/// The clipboard's image as PNG, read by GTK as Odesk's own window (see `system::gtk_clip`).
#[cfg(target_os = "linux")]
fn clipboard_png(app: &tauri::AppHandle) -> Option<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::channel::<Option<Vec<u8>>>();
    app.run_on_main_thread(move || {
        let board = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
        board.request_image(move |_, image| {
            let png = image.and_then(|i| i.save_to_bufferv("png", &[]).ok());
            let _ = tx.send(png);
        });
    })
    .ok()?;
    rx.recv_timeout(Duration::from_secs(5)).ok().flatten()
}

#[cfg(not(target_os = "linux"))]
fn clipboard_png(_app: &tauri::AppHandle) -> Option<Vec<u8>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_folder_of_odesk_is_written() {
        let ok = root().join("new-123");
        assert_eq!(own_folder(&ok.to_string_lossy()), Some(ok));
        assert!(own_folder(&root().join("a/b").to_string_lossy()).is_none());
        assert!(own_folder(&root().join("..").to_string_lossy()).is_none());
        assert!(own_folder("/home/me/.ssh").is_none());
        assert!(own_folder(&root().to_string_lossy()).is_none());
        assert!(!valid_key("../x"));
        assert!(!valid_key(""));
    }

    #[test]
    fn root_is_outside_the_protected_folders() {
        assert!(!crate::workdir::is_desk_config_path(
            &root().to_string_lossy()
        ));
    }
}
