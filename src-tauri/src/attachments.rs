//! Documents handed to a conversation (a spec as a PDF, a screenshot…), picked in the new
//! conversation dialog or for a task analysis or scaffold: copied to a folder of their own, new
//! for each run, opened to the agent with `odev ai -d`.
//!
//! - Not in the working folder, often a repository where they could end up committed, and not
//!   under Odesk's own config, which no agent may see: `$XDG_DATA_HOME/odesk/attachments/<run>`.
//! - The folder is kept with the conversation's folders, so a restart or a resume opens it again.
//! - They are often customer documents: a folder untouched for a month is deleted at startup, and
//!   the conversations stop naming it (`odev ai -d` refuses a folder that is gone).

use crate::audit;
use crate::config::{desk_dir, home, load_convs, save_convs};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const KEEP_DAYS: u64 = 30;

fn root() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".local/share"))
        .join("odesk")
        .join("attachments")
}

/// A new, empty folder for the documents of one run.
#[tauri::command]
pub fn attachments_dir() -> Result<String, String> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default();
    let dir = root().join(stamp.to_string());
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(dir.to_string_lossy().into_owned())
}

/// Delete the folders untouched for a month, in today's place and in the one tasks used before
/// (`~/.config/odev-desk/task-docs`), then the conversations' references to them.
pub fn prune() {
    let max_age = Duration::from_secs(KEEP_DAYS * 86_400);
    let mut removed = Vec::new();
    for base in [root(), desk_dir().join("task-docs")] {
        let Ok(entries) = fs::read_dir(&base) else {
            continue;
        };
        for entry in entries.flatten() {
            // The entry's own metadata: a link is never followed, nor deleted through.
            let Ok(meta) = entry.metadata() else { continue };
            let old = meta
                .modified()
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > max_age);
            if meta.is_dir() && old && fs::remove_dir_all(entry.path()).is_ok() {
                removed.push(entry.path().to_string_lossy().into_owned());
            }
        }
    }
    if removed.is_empty() {
        return;
    }
    let mut convs = load_convs();
    if forget(&mut convs, &removed) {
        let _ = save_convs(&convs);
    }
    audit::record("attachments.prune", json!({"count": removed.len()}));
}

/// Drop `removed` from every conversation's folders; whether one changed.
fn forget(convs: &mut Map<String, Value>, removed: &[String]) -> bool {
    let mut changed = false;
    for settings in convs.values_mut() {
        let Some(dirs) = settings.get_mut("dirs").and_then(Value::as_array_mut) else {
            continue;
        };
        let before = dirs.len();
        dirs.retain(|d| !d.as_str().is_some_and(|d| removed.iter().any(|r| r == d)));
        changed |= dirs.len() != before;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forget_drops_only_the_removed_folders() {
        let mut convs: Map<String, Value> = serde_json::from_value(json!({
            "a": {"dirs": ["/docs/1", "/repo"], "model": ""},
            "b": {"dirs": ["/repo"]},
            "c": {"model": "opus"}
        }))
        .unwrap();
        assert!(forget(&mut convs, &["/docs/1".to_string()]));
        assert_eq!(convs["a"]["dirs"], json!(["/repo"]));
        assert_eq!(convs["b"]["dirs"], json!(["/repo"]));
        assert!(!forget(&mut convs, &["/docs/1".to_string()]));
    }

    #[test]
    fn root_is_outside_the_protected_folders() {
        assert!(!crate::workdir::is_desk_config_path(
            &root().to_string_lossy()
        ));
    }
}
