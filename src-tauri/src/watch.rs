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

// ------------------------------------------------------------ Source control (.git/ watch)

/// Lightweight watcher on `.git/` of the repositories currently shown in the Source control
/// panel: catches commits, staging, branch switches, fetches and pushes immediately without
/// watching the working tree recursively (which would exhaust inotify on large repos).
#[derive(Default)]
pub struct GitWatch(Mutex<(Vec<String>, Option<RecommendedWatcher>)>);

fn resolve_git_dir(repo: &Path) -> Option<PathBuf> {
    let dot_git = repo.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    let text = std::fs::read_to_string(&dot_git).ok()?;
    let raw = text.lines().next()?.strip_prefix("gitdir:")?.trim();
    if raw.is_empty() {
        return None;
    }
    let p = PathBuf::from(raw);
    let resolved = if p.is_absolute() { p } else { repo.join(p) };
    resolved.is_dir().then_some(resolved)
}

fn git_watch_dirs(repo: &Path) -> Vec<(PathBuf, RecursiveMode)> {
    let Some(git_dir) = resolve_git_dir(repo) else {
        return Vec::new();
    };
    let mut dirs = vec![(git_dir.clone(), RecursiveMode::NonRecursive)];
    // Worktrees keep refs in commondir; regular repos keep them directly under git_dir.
    let common = std::fs::read_to_string(git_dir.join("commondir"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| {
            let p = PathBuf::from(&s);
            if p.is_absolute() {
                p
            } else {
                git_dir.join(p)
            }
        })
        .filter(|p| p.is_dir())
        .unwrap_or(git_dir);
    for (sub, mode) in [
        ("refs/heads", RecursiveMode::NonRecursive),
        ("refs/remotes", RecursiveMode::Recursive),
    ] {
        let p = common.join(sub);
        if p.is_dir() {
            dirs.push((p, mode));
        }
    }
    dirs
}

fn git_relevant(kind: &EventKind, path: &Path) -> bool {
    if !matches!(
        kind,
        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
    ) {
        return false;
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    !name.is_empty() && !name.ends_with(".lock")
}

/// Watch `.git/` of the repositories currently shown in the Source control panel.
/// Passing an empty list drops the watcher when the panel is closed.
#[tauri::command]
pub fn git_watch_repos(app: AppHandle, state: tauri::State<'_, GitWatch>, mut paths: Vec<String>) {
    paths.sort();
    paths.dedup();
    let mut guard = state.0.lock().unwrap_or_else(|e| e.into_inner());
    if guard.0 == paths {
        return;
    }
    guard.0 = paths.clone();
    guard.1 = None;
    if paths.is_empty() {
        return;
    }
    let handle = app.clone();
    let Ok(mut watcher) = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(event) = res else { return };
        if event.paths.iter().any(|p| git_relevant(&event.kind, p)) {
            let _ = handle.emit("git-changed", ());
        }
    }) else {
        return;
    };
    let mut watching = false;
    for repo in &paths {
        for (dir, mode) in git_watch_dirs(Path::new(repo)) {
            watching |= watcher.watch(&dir, mode).is_ok();
        }
    }
    if watching {
        guard.1 = Some(watcher);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_git_lock_files() {
        let mod_ev = EventKind::Modify(ModifyKind::Any);
        assert!(!git_relevant(&mod_ev, Path::new("/r/.git/index.lock")));
        assert!(git_relevant(&mod_ev, Path::new("/r/.git/index")));
        assert!(git_relevant(&mod_ev, Path::new("/r/.git/HEAD")));
    }

    #[test]
    fn resolves_gitdir_for_worktrees() {
        let base = std::env::temp_dir().join(format!("odev-desk-wt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let wt = base.join("wt");
        let real = base.join("main/.git/worktrees/wt");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", real.display())).unwrap();
        assert_eq!(resolve_git_dir(&wt).as_deref(), Some(real.as_path()));
        let _ = std::fs::remove_dir_all(&base);
    }
}
