//! Switching the branch of a repository: the branches offered, and `git switch`, which
//! carries uncommitted changes along and refuses when they would be overwritten.

use super::exec::{git, Opts, NETWORK_TIMEOUT, WRITE_TIMEOUT};
use super::pr::{current_branch, origin_branches, valid_branch};
use super::{root_of, run, GitRun};
use serde::Serialize;
use std::path::Path;

/// Local branches offered, most recently committed first.
const MAX_LOCAL: usize = 15;
/// Branches of `origin` without a local copy offered.
const MAX_REMOTE: usize = 25;

#[derive(Serialize, Debug, Default)]
pub struct Branches {
    current: Option<String>,
    local: Vec<String>,
    /// On `origin` only: switching creates the local branch, tracking it.
    remote: Vec<String>,
}

fn local_branches(root: &Path) -> Vec<String> {
    let args = [
        "for-each-ref",
        "--sort=-committerdate",
        "--format=%(refname:short)",
        "refs/heads",
    ];
    let out = git(root, &args, &Opts::read());
    match out.ok() {
        true => out
            .stdout_text()
            .lines()
            .map(str::trim)
            .filter(|b| valid_branch(b))
            .map(String::from)
            .collect(),
        false => Vec::new(),
    }
}

fn pick(current: Option<String>, local: Vec<String>, origin: Vec<String>) -> Branches {
    let remote = origin
        .into_iter()
        .filter(|b| !local.contains(b))
        .take(MAX_REMOTE)
        .collect();
    let local = local
        .into_iter()
        .filter(|b| current.as_ref() != Some(b))
        .take(MAX_LOCAL)
        .collect();
    Branches {
        current,
        local,
        remote,
    }
}

fn branches(path: &str) -> Result<Branches, String> {
    let root = root_of(path)?;
    Ok(pick(
        current_branch(&root),
        local_branches(&root),
        origin_branches(&root),
    ))
}

fn switch(path: &str, branch: &str) -> GitRun {
    if !valid_branch(branch) {
        return GitRun::fail(format!("Invalid branch name: {branch}"));
    }
    let root = match root_of(path) {
        Ok(root) => root,
        Err(e) => return GitRun::fail(e),
    };
    // A branch of origin is created first, on its own: that writes its upstream in the
    // repository's settings, which the switch and its hooks cannot.
    if !local_branches(&root).iter().any(|b| b == branch) {
        let tracking = format!("origin/{branch}");
        let create = ["branch", "--track", branch, &tracking];
        let made = run(path, &create, Opts::write(WRITE_TIMEOUT).settings());
        if !made.ok {
            return made;
        }
    }
    run(
        path,
        &["switch", "--no-guess", branch, "--"],
        // The files of a big repository, some downloaded by git-lfs, and its hooks.
        Opts::write(NETWORK_TIMEOUT).net(),
    )
}

/// The branches the repository containing `path` can switch to.
#[tauri::command]
pub async fn git_branches(path: String) -> Result<Branches, String> {
    tauri::async_runtime::spawn_blocking(move || branches(&path))
        .await
        .map_err(|e| e.to_string())?
}

/// Switch to `branch`, created from `origin/<branch>` when there is no local one.
#[tauri::command]
pub async fn git_switch(path: String, branch: String) -> GitRun {
    tauri::async_runtime::spawn_blocking(move || switch(&path, &branch))
        .await
        .unwrap_or_else(|e| GitRun::fail(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn offers_other_branches() {
        let b = pick(
            Some("a".into()),
            v(&["a", "b"]),
            v(&["main", "a", "b", "c"]),
        );
        assert_eq!(b.local, v(&["b"]));
        assert_eq!(b.remote, v(&["main", "c"]));
    }

    #[test]
    fn refuses_odd_names() {
        assert!(!switch("/tmp", "-f").ok);
        assert!(!switch("/tmp", "a..b").ok);
    }
}
