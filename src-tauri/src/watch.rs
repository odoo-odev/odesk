//! Watch of the agents' session stores: a conversation appearing (a new one, or the one Claude's
//! `/clear`, `/new` or `/reset` goes on in) is told to the windows at once as `sessions-changed`,
//! instead of waiting for their next look at the list (every 15 s, still the fallback).
//!
//! - Claude Code: a `<session>.jsonl` created in `~/.claude/projects/<project>/`;
//! - GitHub Copilot CLI: a `workspace.yaml` written in `~/.copilot/session-state/<session>/`;
//! - Antigravity CLI: its `conversation_summaries.db` (or its WAL) written in
//!   `~/.gemini/antigravity-cli/`.
//!
//! Appends to a Claude session are left to the regular refresh: they come with every message.

use notify::event::ModifyKind;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};

/// Kept in the app state: the watch stops when the watcher is dropped.
struct SessionWatch(#[allow(dead_code)] Mutex<RecommendedWatcher>);

/// Whether `event` on `path` may show a new conversation (or a renamed one, for the stores
/// keeping titles in a file written again).
fn relevant(kind: &EventKind, path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let created = matches!(
        kind,
        EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_))
    );
    let written = created || matches!(kind, EventKind::Modify(_));
    (created && name.ends_with(".jsonl") && !name.starts_with("events"))
        || (written && name == "workspace.yaml")
        || (written && name.starts_with("conversation_summaries.db"))
        || (written && name.starts_with("opencode.db"))
        || (written && name.ends_with(".json"))
}

/// The stores to watch, the missing ones (agent never run) left out, and whether to go down
/// into their folders.
fn stores() -> Vec<(PathBuf, RecursiveMode)> {
    let home = dirs::home_dir().unwrap_or_default();
    [
        (crate::sessions::projects_dir(), RecursiveMode::Recursive),
        (
            home.join(".copilot").join("session-state"),
            RecursiveMode::Recursive,
        ),
        (
            home.join(".gemini").join("antigravity-cli"),
            RecursiveMode::NonRecursive,
        ),
        (
            home.join(".local").join("share").join("opencode"),
            RecursiveMode::NonRecursive,
        ),
        (
            home.join(".local")
                .join("share")
                .join("opencode")
                .join("storage")
                .join("session"),
            RecursiveMode::Recursive,
        ),
    ]
    .into_iter()
    .filter(|(dir, _)| dir.is_dir())
    .collect()
}

/// Start the watch. A store it cannot watch (no inotify watch left…) is still listed at the
/// windows' regular refresh.
pub fn start(app: &AppHandle) {
    let handle = app.clone();
    let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(event) = res else { return };
        if event.paths.iter().any(|p| relevant(&event.kind, p)) {
            let _ = handle.emit("sessions-changed", ());
        }
    });
    let Ok(mut watcher) = watcher else { return };
    let mut watching = false;
    for (dir, mode) in stores() {
        watching |= watcher.watch(&dir, mode).is_ok();
    }
    if watching {
        app.manage(SessionWatch(Mutex::new(watcher)));
    }
}
