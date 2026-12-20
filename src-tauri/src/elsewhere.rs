//! Whether a Claude conversation is open in another window (a terminal's Claude Code, another
//! app): resumed here too, two Claudes would write the same conversation. Claude Code records each
//! one it runs in `~/.claude/sessions/<pid>.json` (its conversation, its state); a record counts
//! while its process lives.
//!
//! Also the time its record last changed, so that the page following it redraws only then.

use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use std::time::UNIX_EPOCH;

#[derive(Serialize, Debug, PartialEq, Default)]
pub struct Live {
    /// Open in another window, and what it is doing there ("busy", "idle"…), when it says.
    elsewhere: bool,
    status: String,
    /// When the conversation's record last changed, in ms.
    changed: u64,
}

/// This process's pid namespace, as Claude writes it at the end of `pidDomain`: a pid read from
/// another namespace (a sandboxed Claude) names another process here, so it is not checked.
fn own_pid_domain() -> Option<String> {
    let link = std::fs::read_link("/proc/self/ns/pid").ok()?;
    Some(link.to_string_lossy().into_owned())
}

fn alive(pid: u64) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

/// The status of the live process running `session`, from Claude's records, if one does.
fn running(
    records: impl Iterator<Item = Value>,
    session: &str,
    domain: Option<&str>,
    alive: impl Fn(u64) -> bool,
) -> Option<String> {
    records
        .filter(|r| r["sessionId"] == session)
        .filter(|r| match (domain, r["pidDomain"].as_str()) {
            (Some(d), Some(theirs)) => theirs.ends_with(d),
            _ => true,
        })
        .find(|r| r["pid"].as_u64().is_some_and(&alive))
        .map(|r| r["status"].as_str().unwrap_or_default().to_string())
}

fn records() -> Vec<Value> {
    let Some(dir) = dirs::home_dir().map(|h| h.join(".claude").join("sessions")) else {
        return vec![];
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return vec![];
    };
    entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| serde_json::from_str(&t).ok())
        .collect()
}

/// Asked every 2 s by a page following a conversation: off the main thread, which also draws the
/// window, so that reading Claude's records never holds a click or a drag.
#[tauri::command]
pub async fn chat_live(session: String) -> Result<Live, String> {
    tauri::async_runtime::spawn_blocking(move || live(&session))
        .await
        .map_err(|e| e.to_string())?
}

fn live(session: &str) -> Result<Live, String> {
    let path = crate::sessions::session_path(session)?;
    let changed = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64);
    // Without /proc (macOS), no process can be checked: never "elsewhere", as before.
    let status = Path::new("/proc/self")
        .exists()
        .then(|| {
            running(
                records().into_iter(),
                session,
                own_pid_domain().as_deref(),
                alive,
            )
        })
        .flatten();
    Ok(Live {
        elsewhere: status.is_some(),
        status: status.unwrap_or_default(),
        changed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_live_process_of_this_namespace_counts() {
        let recs = || {
            vec![
                json!({"pid": 1, "sessionId": "s", "status": "busy", "pidDomain": "linux:x:pid:[42]"}),
                json!({"pid": 2, "sessionId": "s", "status": "idle", "pidDomain": "linux:y:pid:[7]"}),
                json!({"pid": 3, "sessionId": "other", "status": "busy"}),
            ]
            .into_iter()
        };
        let domain = Some("pid:[42]");
        assert_eq!(
            running(recs(), "s", domain, |p| p == 1),
            Some("busy".into())
        );
        // Dead, or only alive in another namespace (a sandbox): not open elsewhere.
        assert_eq!(running(recs(), "s", domain, |_| false), None);
        assert_eq!(running(recs(), "s", domain, |p| p == 2), None);
        assert_eq!(running(recs(), "nope", domain, |_| true), None);
    }
}
