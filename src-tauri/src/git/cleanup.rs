//! Which worktrees of a repository can go, and removing them once the user confirmed.
//!
//! Agents leave worktrees behind. One can go only when nothing would be lost: no change in
//! its folder and its commit already on the server (pushed or merged), or its folder already
//! gone. odev's own Odoo worktrees, the main one and the one the panel shows are never offered.

use super::exec::{git, Opts, NETWORK_TIMEOUT, WRITE_TIMEOUT};
use super::worktrees::{self, Listed, Worktree};
use super::{checked_dir, info};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// A worktree git touched this recently may be the one an agent is starting in.
const RECENT: Duration = Duration::from_secs(24 * 3600);

#[derive(Serialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Cleanup {
    /// No change, its commit is on the server: removed with its folder.
    Remove,
    /// Its folder is gone: only git's record of it is left.
    Forget,
    Changes,
    NotPushed,
    Locked,
    /// Shown in the panel now.
    InUse,
    /// Used by git in the last day.
    Recent,
}

impl Cleanup {
    pub(super) fn goes(self) -> bool {
        matches!(self, Cleanup::Remove | Cleanup::Forget)
    }
}

/// What the cleanup would do with a listed worktree, `None` when it is not for the user
/// to remove (the main one, odev's, or one whose state could not be read).
pub(super) fn verdict(
    root: &Path,
    l: &Listed,
    main: bool,
    current: bool,
    changes: Option<u32>,
) -> Option<Cleanup> {
    if main || in_odev_home(&l.path) {
        return None;
    }
    if l.locked {
        return Some(Cleanup::Locked);
    }
    if l.prunable {
        return Some(Cleanup::Forget);
    }
    if current {
        return Some(Cleanup::InUse);
    }
    Some(match changes? {
        0 if recently_used(Path::new(&l.path)) => Cleanup::Recent,
        0 if on_server(root, l.head.as_deref()) => Cleanup::Remove,
        0 => Cleanup::NotPushed,
        _ => Cleanup::Changes,
    })
}

fn in_odev_home(path: &str) -> bool {
    let Some(home) = dirs::home_dir() else {
        return false;
    };
    Path::new(path).starts_with(crate::workdir::odev_home(&home).join("worktrees"))
}

/// Whether `head` is in a branch fetched from a remote: pushed, or merged into one. An unborn
/// branch has nothing to lose.
fn on_server(root: &Path, head: Option<&str>) -> bool {
    let Some(head) = head else { return true };
    let args = [
        "for-each-ref",
        "--count=1",
        "--format=%(refname)",
        "--contains",
        head,
        "refs/remotes",
    ];
    let out = git(root, &args, &Opts::read());
    out.ok() && !out.stdout_text().trim().is_empty()
}

/// The private git folder of a linked worktree, from its `.git` file.
fn admin_dir(worktree: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(worktree.join(".git")).ok()?;
    let dir = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
    Some(match dir.is_absolute() {
        true => dir,
        false => worktree.join(dir),
    })
}

fn recently_used(worktree: &Path) -> bool {
    let Some(admin) = admin_dir(worktree) else {
        return false;
    };
    ["index", "HEAD", "logs/HEAD"]
        .iter()
        .filter_map(|f| fs::metadata(admin.join(f)).and_then(|m| m.modified()).ok())
        .any(|t| {
            SystemTime::now()
                .duration_since(t)
                .is_ok_and(|age| age < RECENT)
        })
}

#[derive(Serialize, Debug, Default)]
pub struct CleanResult {
    removed: u32,
    branches: u32,
    /// `(path, git's message)` of each worktree git refused to remove.
    failed: Vec<(String, String)>,
}

/// Remove the worktrees among `paths` that may still go: their state is read again, so one
/// that changed since the user confirmed stays.
pub(super) fn clean(path: &str, paths: &[String]) -> Result<CleanResult, String> {
    let root = PathBuf::from(&worktrees::list(checked_dir(path)?)?[0].path);
    let items: Vec<Worktree> = worktrees::of_path(path)?
        .into_iter()
        .filter(|w| paths.contains(&w.path) && w.cleanup.is_some_and(Cleanup::goes))
        .collect();
    let mut result = CleanResult::default();
    let mut done: Vec<&Worktree> = Vec::new();
    for w in items.iter().filter(|w| w.cleanup == Some(Cleanup::Remove)) {
        // Outside the jail, which would hold the folder as a mount point: git deletes a
        // folder that is not in the repository. No hook runs, and git checks that the folder
        // points back to this repository before deleting anything.
        let args = ["worktree", "remove", w.path.as_str()];
        let out = git(&root, &args, &Opts::write(NETWORK_TIMEOUT).outside());
        match out.ok() {
            true => done.push(w),
            false => result.failed.push((w.path.clone(), out.error())),
        }
    }
    let forget: Vec<&Worktree> = items
        .iter()
        .filter(|w| w.cleanup == Some(Cleanup::Forget))
        .collect();
    if !forget.is_empty() {
        // Outside the jail too: there, every worktree beside the repository looks gone.
        let out = git(
            &root,
            &["worktree", "prune"],
            &Opts::write(WRITE_TIMEOUT).outside(),
        );
        match out.ok() {
            true => done.extend(forget),
            false => result
                .failed
                .push((root.display().to_string(), out.error())),
        }
    }
    result.removed = done.len() as u32;
    // `-d` keeps a branch that is not merged: one only pushed stays, at no cost.
    for branch in done.iter().filter_map(|w| w.branch.as_deref()) {
        let out = git(
            &root,
            &["branch", "-d", branch],
            &Opts::write(WRITE_TIMEOUT).settings(),
        );
        result.branches += u32::from(out.ok());
    }
    info::invalidate(&root.to_string_lossy());
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// A new, empty folder for one test, removed by the test.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("odesk-cleanup-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // git lists worktrees by their resolved path: macOS's temp folder is behind a link.
        dir.canonicalize().unwrap()
    }

    fn sh(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .current_dir(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .is_ok_and(|o| o.status.success());
        assert!(ok, "git {args:?}");
    }

    /// Makes the worktree look untouched for two days.
    fn age(wt: &Path) {
        let admin = admin_dir(wt).unwrap();
        // Not `touch -d`: macOS's touch does not read "2 days ago".
        let then = SystemTime::now() - Duration::from_secs(2 * 24 * 3600);
        for f in ["index", "HEAD", "logs/HEAD"] {
            if let Ok(file) = fs::File::options().write(true).open(admin.join(f)) {
                file.set_modified(then).unwrap();
            }
        }
    }

    #[test]
    fn removes_only_what_loses_nothing() {
        let tmp = scratch("clean");
        let root = tmp.join("r");
        fs::create_dir(&root).unwrap();
        sh(&root, &["init", "-q", "-b", "main"]);
        sh(&root, &["commit", "-q", "--allow-empty", "-m", "a"]);
        sh(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let wt = |name: &str| tmp.join(name).to_string_lossy().into_owned();
        for name in ["sent", "dirty", "fresh", "gone"] {
            sh(&root, &["worktree", "add", "-q", "-b", name, &wt(name)]);
        }
        for name in ["sent", "dirty"] {
            age(Path::new(&wt(name)));
        }
        fs::write(tmp.join("dirty/new.txt"), "x").unwrap();
        fs::remove_dir_all(tmp.join("gone")).unwrap();
        let all: Vec<String> = ["sent", "dirty", "fresh", "gone"].map(wt).to_vec();
        let res = clean(&root.to_string_lossy(), &all).unwrap();
        assert_eq!(res.removed, 2, "{res:?}");
        assert!(res.failed.is_empty(), "{res:?}");
        assert!(!tmp.join("sent").exists());
        assert!(tmp.join("dirty/new.txt").exists());
        assert!(tmp.join("fresh").exists());
        let left = worktrees::list(&root).unwrap();
        let paths: Vec<&str> = left.iter().map(|l| l.path.as_str()).collect();
        assert!(!paths
            .iter()
            .any(|p| p.ends_with("/sent") || p.ends_with("/gone")));
        // Merged into origin/main: their branches went with them.
        assert_eq!(res.branches, 2);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn finds_the_private_git_folder() {
        let tmp = scratch("admin");
        let wt = tmp.join("wt");
        fs::create_dir(&wt).unwrap();
        assert_eq!(admin_dir(&wt), None);
        fs::write(wt.join(".git"), "gitdir: /r/.git/worktrees/wt\n").unwrap();
        assert_eq!(admin_dir(&wt), Some(PathBuf::from("/r/.git/worktrees/wt")));
        fs::write(wt.join(".git"), "gitdir: ../r/.git/worktrees/wt").unwrap();
        assert_eq!(admin_dir(&wt), Some(wt.join("../r/.git/worktrees/wt")));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn keeps_what_would_be_lost() {
        let tmp = scratch("verdict");
        let root = tmp.join("r");
        fs::create_dir(&root).unwrap();
        sh(&root, &["init", "-q"]);
        sh(&root, &["commit", "-q", "--allow-empty", "-m", "a"]);
        let head = String::from_utf8(
            Command::new("git")
                .current_dir(&root)
                .args(["rev-parse", "HEAD"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let l = |path: &str| Listed {
            path: path.into(),
            head: Some(head.trim().into()),
            ..Listed::default()
        };
        let v = |l: &Listed, current, changes| verdict(&root, l, false, current, changes);
        assert_eq!(verdict(&root, &l("/w/a"), true, false, Some(0)), None);
        assert_eq!(v(&l("/w/a"), false, None), None);
        assert_eq!(v(&l("/w/a"), false, Some(2)), Some(Cleanup::Changes));
        assert_eq!(v(&l("/w/a"), true, Some(0)), Some(Cleanup::InUse));
        // No remote: the commit is only here.
        assert_eq!(v(&l("/w/a"), false, Some(0)), Some(Cleanup::NotPushed));
        sh(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        assert_eq!(v(&l("/w/a"), false, Some(0)), Some(Cleanup::Remove));
        let gone = Listed {
            prunable: true,
            ..l("/w/gone")
        };
        assert_eq!(v(&gone, false, Some(0)), Some(Cleanup::Forget));
        let locked = Listed {
            locked: true,
            prunable: true,
            ..l("/w/l")
        };
        assert_eq!(v(&locked, false, Some(0)), Some(Cleanup::Locked));
        let _ = fs::remove_dir_all(&tmp);
    }
}
