//! Journal of the decisions that widen what an agent can reach or send: network answers,
//! pushes, secrets found before a launch, databases chosen. One JSON object per line, appended to
//! `audit.jsonl` in Odesk's folder, readable only by the user. Nothing here is a secret: a record
//! names what was decided (a host, a rule, a repository), never the content it concerned.

use crate::config::desk_dir;
use chrono::Local;
use serde_json::{json, Map, Value};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Past this size the journal is rotated to `audit.jsonl.1` (replacing the older one).
const MAX_BYTES: u64 = 2 * 1024 * 1024;
/// Records returned at most by [`audit_log`].
const MAX_READ: usize = 2000;

static WRITE: Mutex<()> = Mutex::new(());

fn file() -> PathBuf {
    desk_dir().join("audit.jsonl")
}

/// Append a record of `kind`, with `detail` fields (an object; anything else is ignored).
pub(crate) fn record(kind: &str, detail: Value) {
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let path = file();
    let _ = fs::create_dir_all(desk_dir());
    if fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = fs::rename(&path, path.with_extension("jsonl.1"));
    }
    let mut entry = Map::new();
    entry.insert("at".into(), json!(Local::now().to_rfc3339()));
    entry.insert("kind".into(), json!(kind));
    if let Value::Object(fields) = detail {
        for (k, v) in fields {
            if k != "at" && k != "kind" {
                entry.insert(k, v);
            }
        }
    }
    let line = Value::Object(entry).to_string();
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    if let Ok(mut f) = options.open(&path) {
        let _ = writeln!(f, "{line}");
    }
}

/// A remote URL without the credentials some embed (`https://user:token@host/…`).
pub(crate) fn clean_url(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) => match rest.split_once('@') {
            Some((_, host))
                if !rest.split('/').next().unwrap_or("").is_empty()
                    && rest.find('@') < rest.find('/') =>
            {
                format!("{scheme}://{host}")
            }
            _ => url.to_string(),
        },
        None => url.to_string(),
    }
}

/// The most recent records, newest first, of the kinds starting with `prefix` (all when empty).
fn read(prefix: &str, limit: usize) -> Vec<Value> {
    read_from(&file(), prefix, limit)
}

fn read_from(path: &Path, prefix: &str, limit: usize) -> Vec<Value> {
    let text = fs::read_to_string(path).unwrap_or_default();
    text.lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["kind"].as_str().is_some_and(|k| k.starts_with(prefix)))
        .take(limit.min(MAX_READ))
        .collect()
}

#[tauri::command]
pub fn audit_log(prefix: String, limit: usize) -> Vec<Value> {
    read(&prefix, limit)
}

/// Kinds the window may journal itself: what only it sees (a pull request created in its terminal,
/// a warning the user went on past).
const FROM_UI: &[&str] = &[
    "git.pr",
    "secrets.override",
    "secrets.not_secret",
    "db.choice",
];

#[tauri::command]
pub fn audit_add(kind: String, detail: Value) -> Result<(), String> {
    if !FROM_UI.contains(&kind.as_str()) {
        return Err(format!("{kind} is not a kind the window may journal"));
    }
    record(&kind, detail);
    Ok(())
}

/// Where the journal lives, for the "open the folder" button of its view.
#[tauri::command]
pub fn audit_path() -> String {
    file().to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_cannot_forge_what_the_backend_journals() {
        assert!(audit_add("secrets.scan".into(), json!({})).is_err());
    }

    #[test]
    fn strips_credentials_from_a_url() {
        assert_eq!(
            clean_url("https://me:tok@github.com/a/b.git"),
            "https://github.com/a/b.git"
        );
        assert_eq!(
            clean_url("git@github.com:a/b.git"),
            "git@github.com:a/b.git"
        );
        assert_eq!(
            clean_url("ssh://git@git.soez.be/a/b"),
            "ssh://git.soez.be/a/b"
        );
    }

    #[test]
    fn reads_newest_first_and_filters_by_kind() {
        let dir = std::env::temp_dir().join(format!("odesk-audit-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("audit.jsonl");
        fs::write(
            &path,
            "{\"kind\":\"net.answer\",\"host\":\"a\"}\nnot json\n{\"kind\":\"git.push\"}\n{\"kind\":\"net.grant\",\"host\":\"b\"}\n",
        )
        .unwrap();
        let hosts: Vec<_> = read_from(&path, "net.", 10)
            .iter()
            .map(|v| v["host"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(hosts, ["b", "a"]);
        assert_eq!(read_from(&path, "", 1).len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }
}
