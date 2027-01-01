//! Git state of a conversation's folder, and the few actions the Changes panel offers:
//! stage, unstage, commit, push, fetch and switching the branch. Nothing else ever modifies
//! a repository.

pub mod branches;
mod cleanup;
mod exec;
mod forgejo;
mod guard;
pub mod hooks;
mod info;
mod jail;
pub(crate) mod marks;
mod nested;
#[cfg(target_os = "linux")]
pub(crate) mod net;
mod odoo;
mod porcelain;
pub mod pr;
mod prepush;
mod remote;
mod script;
mod usage;
mod worktrees;

use crate::odev::{self, CommitSuggestion};
use crate::system::strip_ansi;
use cleanup::CleanResult;
use exec::{git, GitOut, Opts, COMMIT_TIMEOUT, NETWORK_TIMEOUT, WRITE_TIMEOUT};
use porcelain::{GitFile, Parsed};
pub(crate) use pr::valid_branch;
use remote::GitRemote;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use worktrees::{ConvWorktrees, Worktree};

/// Bytes of diff sent to the UI.
const DIFF_CAP: usize = 300 * 1024;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct GitBrief {
    root: String,
    /// `None` when detached.
    branch: Option<String>,
    /// Short sha, `""` on an unborn branch.
    head: String,
    upstream: Option<String>,
    ahead: u32,
    behind: u32,
    /// Changed, untracked and conflicted entries.
    changes: u32,
    /// Main working tree when `root` is a linked worktree (`git worktree add`, odev's
    /// version worktrees), `None` for the main one.
    main_repo: Option<String>,
}

#[derive(Serialize, Debug, Clone)]
pub struct GitCommit {
    hash: String,
    short: String,
    subject: String,
    date: String,
}

#[derive(Serialize, Debug)]
pub struct GitStatus {
    root: String,
    branch: Option<String>,
    head: String,
    upstream: Option<String>,
    ahead: u32,
    behind: u32,
    files: Vec<GitFile>,
    outgoing: Vec<GitCommit>,
    main_repo: Option<String>,
}

#[derive(Serialize, Debug)]
pub struct GitRun {
    ok: bool,
    /// stdout and stderr, without ANSI escapes, capped to 100 KB.
    output: String,
}

impl GitRun {
    fn fail(output: impl Into<String>) -> Self {
        GitRun {
            ok: false,
            output: output.into(),
        }
    }

    fn from_out(out: &GitOut) -> Self {
        let mut output = strip_ansi(&out.stdout_text());
        if out.truncated {
            output.push_str("\n… (output truncated)");
        }
        let err = String::from_utf8_lossy(&out.stderr);
        if !err.trim().is_empty() {
            output.push('\n');
            output.push_str(err.trim());
        }
        GitRun {
            ok: out.ok(),
            output: output.trim().to_string(),
        }
    }
}

// ---------------------------------------------------------------- helpers

fn checked_dir(path: &str) -> Result<&Path, String> {
    let dir = Path::new(path);
    if path.is_empty() || !dir.is_dir() {
        return Err(format!("Not a folder: {path}"));
    }
    Ok(dir)
}

/// Top-level folder of the work tree containing `dir`.
fn repo_root(dir: &Path) -> Result<String, String> {
    let out = git(dir, &["rev-parse", "--show-toplevel"], &Opts::read());
    let root = out.stdout_text().trim().to_string();
    let odev = dirs::home_dir().map(|h| crate::workdir::odev_home(&h));
    if !out.ok()
        || root.is_empty()
        || odev.is_some_and(|o| in_odev_clone(dir, Path::new(&root), &o))
    {
        return Err(format!("Not in a git repository: {}", dir.display()));
    }
    Ok(root)
}

/// odev keeps its data (playground, browsers, worktrees…) in its home folder, which installs
/// made in `~/odev` also use as odev's own clone. A folder in there belongs to the user, not to
/// odev's repository: showing that repository would let them commit their playground into odev.
fn in_odev_clone(dir: &Path, root: &Path, odev: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let root = real(root);
    root == real(odev) && real(dir) != root
}

/// Root of the repository containing `path`, which must be an existing folder.
fn root_of(path: &str) -> Result<PathBuf, String> {
    repo_root(checked_dir(path)?).map(PathBuf::from)
}

fn read_status(root: &Path) -> Result<Parsed, String> {
    status_with(root, &[])
}

fn status_with(root: &Path, extra: &[&str]) -> Result<Parsed, String> {
    let mut args = vec![
        "status",
        "--porcelain=v2",
        "--branch",
        "-z",
        "--untracked-files=normal",
    ];
    args.extend_from_slice(extra);
    let out = git(root, &args, &Opts::read());
    if !out.ok() {
        return Err(out.error());
    }
    Ok(porcelain::parse(&out.stdout))
}

/// Main working tree of a linked worktree: its git dir differs from the common one, whose
/// parent is the main tree (or the common dir itself for a bare repository).
fn main_worktree(root: &Path) -> Option<String> {
    let args = [
        "rev-parse",
        "--path-format=absolute",
        "--git-dir",
        "--git-common-dir",
    ];
    let out = git(root, &args, &Opts::read());
    if !out.ok() {
        return None;
    }
    let text = out.stdout_text();
    let mut lines = text.lines().map(str::trim);
    main_from_dirs(lines.next()?, lines.next()?)
}

fn main_from_dirs(git_dir: &str, common: &str) -> Option<String> {
    if git_dir == common {
        return None;
    }
    let common = Path::new(common);
    let main = match common.file_name().is_some_and(|n| n == ".git") {
        true => common.parent()?,
        false => common,
    };
    Some(main.to_string_lossy().into_owned())
}

/// Commits a push would send: ahead of the upstream, or, on a branch never pushed, those on
/// no remote branch (git gives no count without an upstream, and Push showed none).
fn to_push(root: &Path, p: &Parsed) -> u32 {
    if p.upstream.is_some() || p.branch.is_none() || p.head().is_empty() {
        return p.ahead;
    }
    let out = git(
        root,
        &["rev-list", "--count", "HEAD", "--not", "--remotes"],
        &Opts::read(),
    );
    match out.ok() {
        true => out.stdout_text().trim().parse().unwrap_or(0),
        false => 0,
    }
}

fn brief(root: &str, p: &Parsed) -> GitBrief {
    GitBrief {
        root: root.to_string(),
        branch: p.branch.clone(),
        head: p.head(),
        upstream: p.upstream.clone(),
        ahead: to_push(Path::new(root), p),
        behind: p.behind,
        changes: p.files.len() as u32,
        main_repo: main_worktree(Path::new(root)),
    }
}

/// A path relative to the root, without `..`.
fn check_file(file: &str) -> Result<(), String> {
    let path = Path::new(file);
    let bad = file.is_empty()
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir));
    match bad {
        true => Err(format!("Invalid file path: {file}")),
        false => Ok(()),
    }
}

fn check_files(files: &[String]) -> Result<(), String> {
    files.iter().try_for_each(|f| check_file(f))
}

/// Run a command changing the repository; its errors become `Err`.
fn change(root: &Path, args: &[&str]) -> Result<(), String> {
    let out = git(root, args, &Opts::write(WRITE_TIMEOUT));
    info::invalidate(&root.to_string_lossy());
    match out.ok() {
        true => Ok(()),
        false => match GitRun::from_out(&out).output {
            text if text.is_empty() => Err(out.error()),
            text => Err(text),
        },
    }
}

fn with_files<'a>(mut args: Vec<&'a str>, files: &'a [String]) -> Vec<&'a str> {
    args.push("--");
    args.extend(files.iter().map(String::as_str));
    args
}

fn is_unborn(root: &Path) -> bool {
    !git(
        root,
        &["rev-parse", "--verify", "-q", "HEAD"],
        &Opts::read(),
    )
    .ok()
}

fn is_tracked(root: &Path, file: &str) -> Result<bool, String> {
    let args = ["--literal-pathspecs", "ls-files", "--cached", "--", file];
    let out = git(root, &args, &Opts::read());
    match out.ok() {
        true => Ok(!out.stdout.is_empty()),
        false => Err(out.error()),
    }
}

/// Cut `text` (already capped in bytes) at its last full line and say so.
fn truncated(text: &str) -> String {
    let end = text.rfind('\n').map_or(0, |i| i + 1);
    format!("{}… (diff truncated)", &text[..end])
}

// ---------------------------------------------------------------- operations

fn outgoing_commits(root: &Path, p: &Parsed, ahead: u32) -> Vec<GitCommit> {
    if ahead == 0 || p.head().is_empty() {
        return Vec::new();
    }
    let args: Vec<&str> = if p.upstream.is_some() {
        vec![
            "log",
            "-n",
            "30",
            "--format=%H%x1f%h%x1f%ad%x1f%s",
            "--date=short",
            "@{u}..HEAD",
        ]
    } else {
        vec![
            "log",
            "-n",
            "30",
            "--format=%H%x1f%h%x1f%ad%x1f%s",
            "--date=short",
            "HEAD",
            "--not",
            "--remotes",
        ]
    };
    let out = git(root, &args, &Opts::read());
    if !out.ok() {
        return Vec::new();
    }
    out.stdout_text()
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(4, '\x1f');
            Some(GitCommit {
                hash: parts.next()?.to_string(),
                short: parts.next()?.to_string(),
                date: parts.next()?.to_string(),
                subject: parts.next()?.to_string(),
            })
        })
        .collect()
}

fn status(path: &str) -> Result<GitStatus, String> {
    let root = root_of(path)?;
    let p = read_status(&root)?;
    let ahead = to_push(&root, &p);
    let outgoing = outgoing_commits(&root, &p, ahead);
    Ok(GitStatus {
        root: root.to_string_lossy().into_owned(),
        head: p.head(),
        ahead,
        branch: p.branch,
        upstream: p.upstream,
        behind: p.behind,
        files: p.files,
        outgoing,
        main_repo: main_worktree(&root),
    })
}

fn commit_diff(path: &str, hash: &str) -> Result<String, String> {
    if hash.len() < 7 || hash.len() > 40 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("invalid commit hash".into());
    }
    let root = root_of(path)?;
    let opts = Opts::read().cap(DIFF_CAP);
    let out = git(
        &root,
        &[
            "show",
            "--stat",
            "--patch",
            "--no-color",
            "--no-ext-diff",
            hash,
        ],
        &opts,
    );
    if !out.ok() {
        return Err(out.error());
    }
    let text = out.stdout_text();
    Ok(if out.truncated {
        truncated(&text)
    } else {
        text
    })
}

fn diff(path: &str, file: &str, staged: bool) -> Result<String, String> {
    check_file(file)?;
    let root = root_of(path)?;
    let untracked = !staged && !is_tracked(&root, file)?;
    if untracked && root.join(file).is_dir() {
        return Err(format!(
            "{file} is an untracked folder: open its files one by one."
        ));
    }
    let opts = Opts::read().cap(DIFF_CAP);
    let out = if untracked {
        let args = [
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-index",
            "--",
            "/dev/null",
            file,
        ];
        git(&root, &args, &opts)
    } else {
        let mut args = vec!["--literal-pathspecs", "diff", "--no-color", "--no-ext-diff"];
        if staged {
            args.push("--cached");
        }
        git(&root, &with_files(args, &[file.to_string()]), &opts)
    };
    // `diff --no-index` exits with 1 when the files differ.
    if !(out.ok() || (untracked && out.code == Some(1))) {
        return Err(out.error());
    }
    let text = out.stdout_text();
    Ok(if out.truncated {
        truncated(&text)
    } else {
        text
    })
}

fn stage(path: &str, files: &[String]) -> Result<(), String> {
    check_files(files)?;
    let root = root_of(path)?;
    if files.is_empty() {
        return Ok(());
    }
    change(
        &root,
        &with_files(vec!["--literal-pathspecs", "add", "-A"], files),
    )
}

fn unstage(path: &str, files: &[String]) -> Result<(), String> {
    check_files(files)?;
    let root = root_of(path)?;
    if files.is_empty() {
        return Ok(());
    }
    let args = match is_unborn(&root) {
        true => vec!["--literal-pathspecs", "rm", "--cached", "-r", "--quiet"],
        false => vec!["--literal-pathspecs", "restore", "--staged"],
    };
    change(&root, &with_files(args, files))
}

/// Throw away the work-tree changes of `files`: a new (untracked) file or folder is deleted, a
/// tracked one goes back to its staged or last committed content. Staged changes are kept.
fn discard(path: &str, files: &[String], untracked: bool) -> Result<(), String> {
    check_files(files)?;
    let root = root_of(path)?;
    if files.is_empty() {
        return Ok(());
    }
    // `clean` without `-x` or a second `-f` never touches an ignored file or a nested repository.
    let args = match untracked {
        true => vec!["--literal-pathspecs", "clean", "-f", "-d", "-q"],
        false => vec!["--literal-pathspecs", "restore", "--worktree"],
    };
    change(&root, &with_files(args, files))
}

/// Run `args` in the repository of `path` and forget its cached state.
fn run(path: &str, args: &[&str], opts: Opts) -> GitRun {
    let root = match root_of(path) {
        Ok(root) => root,
        Err(e) => return GitRun::fail(e),
    };
    let run = GitRun::from_out(&git(&root, args, &opts));
    info::invalidate(&root.to_string_lossy());
    run
}

fn commit(path: &str, message: &str) -> GitRun {
    if message.trim().is_empty() {
        return GitRun::fail("Write a commit message.");
    }
    let opts = Opts::write(COMMIT_TIMEOUT).net().stdin(message);
    run(path, &["commit", "-F", "-"], opts)
}

fn push(path: &str) -> GitRun {
    let root = match root_of(path) {
        Ok(root) => root,
        Err(e) => return GitRun::fail(e),
    };
    let upstream = ["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"];
    let has_upstream = git(&root, &upstream, &Opts::read()).ok();
    let has_origin = git(&root, &["remote", "get-url", "origin"], &Opts::read()).ok();
    let args: &[&str] = match (has_upstream, has_origin) {
        (true, _) => &["push"],
        (false, true) => &["push", "-u", "origin", "HEAD"],
        (false, false) => {
            return GitRun::fail("No upstream branch and no \"origin\" remote to push to.")
        }
    };
    if let Some(hook) = prepush::run(&root, has_upstream) {
        if !hook.ok() {
            return GitRun::from_out(&hook);
        }
    }
    run(path, args, Opts::write(NETWORK_TIMEOUT).online())
}

// ---------------------------------------------------------------- for other modules

fn result(out: &GitOut) -> Result<String, String> {
    match out.ok() {
        true => Ok(out.stdout_text().trim().to_string()),
        false => Err(match GitRun::from_out(out).output {
            text if text.is_empty() => out.error(),
            text => text,
        }),
    }
}

/// git for the rest of the app, through the same runner (settings check, timeouts): a
/// read-only command, its stdout.
pub(crate) fn read_git(dir: &Path, args: &[&str]) -> Result<String, String> {
    result(&git(dir, args, &Opts::read()))
}

/// A command changing the repository, confined to it with its hooks (see [`jail`]).
pub(crate) fn change_git(dir: &Path, args: &[&str]) -> Result<String, String> {
    result(&git(dir, args, &Opts::write(COMMIT_TIMEOUT).net()))
}

/// A command writing the repository's settings (a branch and its upstream): confined, without
/// hooks, which could otherwise leave a setting behind for the next git on the host.
pub(crate) fn settings_git(dir: &Path, args: &[&str]) -> Result<String, String> {
    result(&git(dir, args, &Opts::write(COMMIT_TIMEOUT).settings()))
}

/// A command reaching a remote (fetch, push) or writing outside the repository (adding a
/// worktree): outside the jail, without hooks.
pub(crate) fn remote_git(dir: &Path, args: &[&str]) -> Result<String, String> {
    result(&git(dir, args, &Opts::write(NETWORK_TIMEOUT).online()))
}

/// `gh args` in `dir`, refused like git when the repository's settings run a command.
pub(crate) fn gh_cli(dir: &Path, args: &[&str]) -> Result<String, String> {
    result(&pr::gh(dir, args, Opts::write(NETWORK_TIMEOUT))?)
}

// ---------------------------------------------------------------- commands

/// Brief git state of each path (key: the path as given), `None` outside a work tree.
#[tauri::command]
pub async fn git_info(paths: Vec<String>) -> HashMap<String, Option<GitBrief>> {
    tauri::async_runtime::spawn_blocking(move || info::collect(paths))
        .await
        .unwrap_or_default()
}

/// The repositories inside `path` when it is not one itself (see [`nested`]); none when it is.
#[tauri::command]
pub async fn git_repos_in(path: String) -> Vec<String> {
    tauri::async_runtime::spawn_blocking(move || {
        if root_of(&path).is_ok() {
            return Vec::new();
        }
        nested::find(Path::new(&path))
    })
    .await
    .unwrap_or_default()
}

/// The setting of `path`'s repository that keeps Odesk from running git in it (see [`guard`]),
/// if any: the panel says so rather than "no repository".
#[tauri::command]
pub async fn git_refused(path: String) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || guard::unsafe_setting(checked_dir(&path).ok()?))
        .await
        .ok()
        .flatten()
}

#[tauri::command]
pub async fn git_status(path: String) -> Result<GitStatus, String> {
    tauri::async_runtime::spawn_blocking(move || status(&path))
        .await
        .map_err(|e| e.to_string())?
}

/// Unified diff of `file` (relative to the root): the index's when `staged`.
#[tauri::command]
pub async fn git_diff(path: String, file: String, staged: bool) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || diff(&path, &file, staged))
        .await
        .map_err(|e| e.to_string())?
}

/// Stat + unified diff of one commit (`git show`).
#[tauri::command]
pub async fn git_commit_diff(path: String, hash: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || commit_diff(&path, &hash))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn git_stage(path: String, files: Vec<String>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || stage(&path, &files))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn git_unstage(path: String, files: Vec<String>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || unstage(&path, &files))
        .await
        .map_err(|e| e.to_string())?
}

/// Throw away the changes of `files` not yet staged (see [`discard`]).
#[tauri::command]
pub async fn git_discard(path: String, files: Vec<String>, untracked: bool) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let done = discard(&path, &files, untracked);
        crate::audit::record(
            "git.discard",
            serde_json::json!({"path": path, "files": files, "untracked": untracked, "ok": done.is_ok()}),
        );
        done
    })
    .await
    .map_err(|e| e.to_string())?
}

/// `git commit -F -`, hooks included.
#[tauri::command]
pub async fn git_commit(path: String, message: String) -> GitRun {
    tauri::async_runtime::spawn_blocking(move || commit(&path, &message))
        .await
        .unwrap_or_else(|e| GitRun::fail(e.to_string()))
}

/// `git push`, setting `origin` as upstream when there is none.
#[tauri::command]
pub async fn git_push(path: String) -> GitRun {
    tauri::async_runtime::spawn_blocking(move || {
        let run = push(&path);
        let remote = git(Path::new(&path), &["remote", "get-url", "origin"], &Opts::read());
        crate::audit::record(
            "git.push",
            serde_json::json!({"path": path, "ok": run.ok, "remote": crate::audit::clean_url(remote.stdout_text().trim())}),
        );
        run
    })
    .await
    .unwrap_or_else(|e| GitRun::fail(e.to_string()))
}

/// The shell line the Output panel runs for `cmd` (`git_commit`, `git_push`, `git_fetch`, `git_pull`):
/// written here so it follows the rules of every git command (see [`script`]).
#[tauri::command]
pub async fn git_script(
    path: String,
    cmd: String,
    message: Option<String>,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        script::line(&path, &cmd, message.as_deref().unwrap_or_default()).map(crate::trust::issue)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The shell line the Output panel runs to open a pull request (see [`script`]).
#[tauri::command]
pub async fn pr_script(path: String, pr: script::Pr) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        script::pr_line(&path, &pr).map(crate::trust::issue)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn git_fetch(path: String) -> GitRun {
    tauri::async_runtime::spawn_blocking(move || {
        run(
            &path,
            &["fetch", "--prune"],
            Opts::write(NETWORK_TIMEOUT).online(),
        )
    })
    .await
    .unwrap_or_else(|e| GitRun::fail(e.to_string()))
}

#[tauri::command]
pub async fn git_remote(path: String) -> GitRemote {
    tauri::async_runtime::spawn_blocking(move || match root_of(&path) {
        Ok(root) => remote::remote(&root),
        Err(_) => GitRemote::default(),
    })
    .await
    .unwrap_or_default()
}

/// Worktrees of the repository containing `path`; `current` is the one holding `path`.
#[tauri::command]
pub async fn git_worktrees(path: String) -> Result<Vec<Worktree>, String> {
    tauri::async_runtime::spawn_blocking(move || worktrees::of_path(&path))
        .await
        .map_err(|e| e.to_string())?
}

/// The worktree `path` is in, when it is one of a repository of `dirs` (see [`worktrees::holding`]).
#[tauri::command]
pub async fn worktree_holding(path: String, dirs: Vec<String>) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || worktrees::holding(&path, &dirs))
        .await
        .ok()
        .flatten()
}

/// Whether the index of the repository `root` differs from `HEAD` (or, on an unborn
/// branch, holds anything).
fn has_staged(root: &Path) -> Result<bool, String> {
    let out = git(root, &["diff", "--cached", "--quiet"], &Opts::read());
    match out.code {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err(out.error()),
    }
}

fn commit_message(path: &str) -> Result<CommitSuggestion, String> {
    let root = root_of(path)?;
    if !has_staged(&root)? {
        return Err("Stage some changes first.".into());
    }
    odev::suggest_commit(&root)
}

/// Commit message for the staged changes of the repository containing `path`, written
/// by `odev ai --headless` (up to 4 minutes).
#[tauri::command]
pub async fn generate_commit_message(path: String) -> Result<CommitSuggestion, String> {
    tauri::async_runtime::spawn_blocking(move || commit_message(&path))
        .await
        .map_err(|e| e.to_string())?
}

/// Remove the worktrees among `paths` of the repository containing `path` that lose nothing
/// (see [`cleanup`]), once the user confirmed the list.
#[tauri::command]
pub async fn git_clean_worktrees(path: String, paths: Vec<String>) -> Result<CleanResult, String> {
    tauri::async_runtime::spawn_blocking(move || cleanup::clean(&path, &paths))
        .await
        .map_err(|e| e.to_string())?
}

/// Worktrees of the repository a conversation works in, with those it touched.
#[tauri::command]
pub async fn conversation_worktrees(id: String) -> Result<ConvWorktrees, String> {
    tauri::async_runtime::spawn_blocking(move || worktrees::of_conversation(&id))
        .await
        .map_err(|e| e.to_string())?
}

/// Active worktree path of another agent's conversation, read from its transcript.
pub(crate) fn agent_worktree_cwd(s: &crate::sessions::Session) -> Option<String> {
    worktrees::agent_cwd(s)
}

#[cfg(test)]
mod tests {

    #[test]
    fn main_repo_of_worktrees() {
        assert_eq!(main_from_dirs("/r/.git", "/r/.git"), None);
        assert_eq!(
            main_from_dirs("/r/odoo/.git/worktrees/odoo2", "/r/odoo/.git").as_deref(),
            Some("/r/odoo")
        );
        assert_eq!(
            main_from_dirs("/r/bare.git/worktrees/w", "/r/bare.git").as_deref(),
            Some("/r/bare.git")
        );
    }

    use super::*;

    #[test]
    fn checks_file_paths() {
        assert!(check_file("src/main.rs").is_ok());
        assert!(check_file("./a b/c").is_ok());
        assert!(check_file("").is_err());
        assert!(check_file("/etc/passwd").is_err());
        assert!(check_file("../x").is_err());
        assert!(check_file("a/../../x").is_err());
    }

    #[test]
    fn hides_the_odev_clone_below_its_root() {
        let odev = Path::new("/nowhere/odev");
        let other = Path::new("/nowhere/project");
        assert!(in_odev_clone(&odev.join("playground"), odev, odev));
        assert!(in_odev_clone(&odev.join("playground/a/b"), odev, odev));
        assert!(!in_odev_clone(odev, odev, odev));
        assert!(!in_odev_clone(&other.join("src"), other, odev));
    }

    #[test]
    fn truncates_at_a_line() {
        assert_eq!(truncated("a\nb\npartial"), "a\nb\n… (diff truncated)");
        assert_eq!(truncated("nolines"), "… (diff truncated)");
    }

    #[test]
    fn commit_message_needs_staged_changes() {
        let dir = std::env::temp_dir().join(format!("odev-desk-staged-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().to_string();
        assert!(commit_message(&path)
            .unwrap_err()
            .starts_with("Not in a git repository"));
        let ok = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            assert_eq!(
                commit_message(&path).unwrap_err(),
                "Stage some changes first."
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn discard_deletes_new_files_and_restores_tracked_ones() {
        let dir = std::env::temp_dir().join(format!("odev-desk-discard-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("new/sub")).unwrap();
        let sh = |cmd: &str| {
            std::process::Command::new("sh")
                .args(["-c", cmd])
                .current_dir(&dir)
                .status()
                .is_ok_and(|s| s.success())
        };
        let ready = sh("git init -q && echo a > kept && echo ignored > .gitignore \
            && git add -A && git -c user.name=t -c user.email=t@t commit -qm init");
        if ready {
            let path = dir.to_string_lossy().to_string();
            std::fs::write(dir.join("kept"), "changed").unwrap();
            std::fs::write(dir.join("new/sub/f"), "x").unwrap();
            std::fs::write(dir.join("ignored"), "x").unwrap();
            discard(&path, &["kept".into()], false).unwrap();
            discard(&path, &["new/".into()], true).unwrap();
            assert_eq!(std::fs::read_to_string(dir.join("kept")).unwrap(), "a\n");
            assert!(!dir.join("new").exists());
            assert!(dir.join("ignored").exists());
            assert!(discard(&path, &["../x".into()], true).is_err());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_bad_paths() {
        assert!(status("/nonexistent/odev-desk").is_err());
        assert!(diff("/", "../x", false).is_err());
        assert!(!commit("/tmp", "  \n").ok);
        assert_eq!(commit("/tmp", "").output, "Write a commit message.");
    }
}
