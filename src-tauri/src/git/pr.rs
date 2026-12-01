//! Pull requests of the current branch, through the GitHub CLI: the open one if any, and
//! `gh pr create` (after pushing the branch when GitHub does not have its last commits).

use super::exec::{git, program, Opts, NETWORK_TIMEOUT};
use super::remote::github_slug;
use super::{push, root_of, GitRun};
use crate::system::run_with;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

const GH_TIMEOUT: Duration = Duration::from_secs(15);
/// Branches offered as base, most recently updated first.
const MAX_BASES: usize = 400;
const MAX_COMMITS: usize = 50;

static GH_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Absolute path of `gh`, found once through the login shell (its PATH may differ from
/// the app's); `None` when it is not installed.
fn gh_path() -> Option<PathBuf> {
    let mut cached = GH_PATH.lock().unwrap_or_else(|e| e.into_inner());
    if cached.is_none() {
        let out = run_with("command -v gh", Duration::from_secs(6));
        let line = out
            .text
            .lines()
            .map(str::trim)
            .rfind(|l| l.starts_with('/'));
        *cached = line.filter(|_| out.ok()).map(PathBuf::from);
    }
    cached.clone()
}

fn gh(root: &Path, args: &[&str], opts: Opts) -> Result<super::exec::GitOut, String> {
    let gh = gh_path().ok_or("The GitHub CLI (gh) is not installed.")?;
    Ok(program(&gh, root, args, &opts))
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Pr {
    number: u64,
    url: String,
    title: String,
    /// OPEN, CLOSED or MERGED.
    state: String,
    is_draft: bool,
    base_ref_name: String,
}

#[derive(Serialize, Debug, Default)]
pub struct PrInfo {
    /// `gh` is installed.
    gh: bool,
    /// `owner/repo` of a github.com `origin`.
    slug: Option<String>,
    branch: Option<String>,
    /// Branch suggested as base.
    base: Option<String>,
    /// Branches of `origin`, most recently updated first.
    bases: Vec<String>,
    /// Last pull request of the branch (open, merged or closed).
    pr: Option<Pr>,
    /// The repository's pull request template, or its owner's (`<owner>/.github`).
    template: Option<String>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Commit {
    subject: String,
    body: String,
}

/// A branch name safe to pass to git and gh: no option, no range, no odd character.
fn valid_branch(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '/', '.'])
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
}

fn read_lines(root: &Path, args: &[&str]) -> Vec<String> {
    let out = git(root, args, &Opts::read());
    match out.ok() {
        true => out
            .stdout_text()
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect(),
        false => Vec::new(),
    }
}

fn current_branch(root: &Path) -> Option<String> {
    read_lines(root, &["symbolic-ref", "--quiet", "--short", "HEAD"]).pop()
}

/// Branch of `origin` the current branch tracks (`origin/x` → `x`).
fn upstream_branch(root: &Path) -> Option<String> {
    let up = read_lines(
        root,
        &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
    )
    .pop()?;
    up.strip_prefix("origin/").map(str::to_string)
}

fn origin_branches(root: &Path) -> Vec<String> {
    let args = [
        "for-each-ref",
        "--sort=-committerdate",
        "--format=%(refname:lstrip=3)",
        "refs/remotes/origin",
    ];
    read_lines(root, &args)
        .into_iter()
        .filter(|b| b != "HEAD" && valid_branch(b))
        .take(MAX_BASES)
        .collect()
}

/// `19.0-fix-sea` → `19.0`, `saas-17.4-x` → `saas-17.4`: Odoo's version branches.
fn version_prefix(branch: &str) -> Option<&str> {
    let rest = branch.strip_prefix("saas-").unwrap_or(branch);
    let num = &rest[..rest.find('-')?];
    let (major, minor) = num.split_once('.')?;
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    (digits(major) && digits(minor)).then(|| &branch[..branch.len() - rest.len() + num.len()])
}

fn suggested_base(root: &Path, branch: Option<&str>, bases: &[String]) -> Option<String> {
    let has = |b: &str| bases.iter().any(|x| x == b);
    if let Some(v) = branch.and_then(version_prefix).filter(|v| has(v)) {
        return Some(v.to_string());
    }
    let head = read_lines(
        root,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
    )
    .pop();
    if let Some(b) = head.and_then(|h| h.strip_prefix("origin/").map(str::to_string)) {
        return Some(b);
    }
    ["main", "master"]
        .into_iter()
        .find(|b| has(b))
        .map(str::to_string)
}

const TEMPLATES: [&str; 6] = [
    ".github/pull_request_template.md",
    ".github/PULL_REQUEST_TEMPLATE.md",
    "pull_request_template.md",
    "PULL_REQUEST_TEMPLATE.md",
    "docs/pull_request_template.md",
    "docs/PULL_REQUEST_TEMPLATE.md",
];

fn template(root: &Path, slug: Option<&str>) -> Option<String> {
    let local = TEMPLATES
        .iter()
        .find_map(|t| std::fs::read_to_string(root.join(t)).ok());
    if local.is_some() {
        return local;
    }
    // GitHub falls back on the owner's `.github` repository (odoo-ps keeps it there).
    let owner = slug?.split('/').next()?;
    TEMPLATES[..3].iter().find_map(|t| {
        let api = format!("repos/{owner}/.github/contents/{t}");
        let args = [
            "api",
            "-H",
            "Accept: application/vnd.github.raw",
            api.as_str(),
        ];
        let out = gh(root, &args, Opts::read().timeout(GH_TIMEOUT)).ok()?;
        out.ok()
            .then(|| out.stdout_text())
            .filter(|t| !t.trim().is_empty())
    })
}

fn current_pr(root: &Path) -> Option<Pr> {
    let args = [
        "pr",
        "view",
        "--json",
        "number,url,title,state,isDraft,baseRefName",
    ];
    let out = gh(root, &args, Opts::read().timeout(GH_TIMEOUT)).ok()?;
    out.ok()
        .then(|| serde_json::from_slice(&out.stdout).ok())
        .flatten()
}

fn info(path: &str) -> Result<PrInfo, String> {
    let root = root_of(path)?;
    let url = read_lines(&root, &["remote", "get-url", "origin"]).pop();
    let slug = url.as_deref().and_then(github_slug);
    let branch = current_branch(&root);
    let bases: Vec<String> = origin_branches(&root)
        .into_iter()
        .filter(|b| Some(b) != branch.as_ref())
        .collect();
    let gh_ok = gh_path().is_some();
    let ready = gh_ok && slug.is_some() && branch.is_some();
    Ok(PrInfo {
        gh: gh_ok,
        base: suggested_base(&root, branch.as_deref(), &bases),
        pr: if ready { current_pr(&root) } else { None },
        template: if ready {
            template(&root, slug.as_deref())
        } else {
            None
        },
        slug,
        branch,
        bases,
    })
}

/// Commits of the current branch missing from `origin/<base>`, newest first.
fn commits(path: &str, base: &str) -> Result<Vec<Commit>, String> {
    if !valid_branch(base) {
        return Err(format!("Invalid branch name: {base}"));
    }
    let root = root_of(path)?;
    let range = format!("refs/remotes/origin/{base}..HEAD");
    let max = format!("--max-count={MAX_COMMITS}");
    let out = git(
        &root,
        &[
            "log",
            max.as_str(),
            "--format=%s%x1f%b%x1e",
            range.as_str(),
            "--",
        ],
        &Opts::read(),
    );
    if !out.ok() {
        return Err(out.error());
    }
    Ok(out
        .stdout_text()
        .split('\x1e')
        .filter_map(|c| {
            let (subject, body) = c.trim_start_matches('\n').split_once('\x1f')?;
            Some(Commit {
                subject: subject.trim().to_string(),
                body: body.trim().to_string(),
            })
        })
        .collect())
}

fn create(path: &str, base: &str, title: &str, body: &str, draft: bool) -> GitRun {
    if title.trim().is_empty() {
        return GitRun::fail("Write a title.");
    }
    if !valid_branch(base) {
        return GitRun::fail(format!("Invalid base branch: {base}"));
    }
    let root = match root_of(path) {
        Ok(root) => root,
        Err(e) => return GitRun::fail(e),
    };
    let Some(branch) = current_branch(&root) else {
        return GitRun::fail("Not on a branch (detached HEAD).");
    };
    if branch == base {
        return GitRun::fail(format!("The branch is the base itself: {base}."));
    }
    // gh cannot push without a prompt: push first when GitHub lacks the last commits.
    let unpushed = read_lines(&root, &["rev-list", "--count", "@{u}..HEAD"]).pop();
    let mut log = String::new();
    if unpushed.as_deref() != Some("0") {
        let pushed = push(path);
        log = pushed.output.clone();
        if !pushed.ok {
            return pushed;
        }
    }
    let head = upstream_branch(&root).unwrap_or(branch);
    let mut args = vec![
        "pr",
        "create",
        "--base",
        base,
        "--head",
        head.as_str(),
        "--title",
        title,
        "--body-file",
        "-",
    ];
    if draft {
        args.push("--draft");
    }
    let run = match gh(&root, &args, Opts::write(NETWORK_TIMEOUT).stdin(body)) {
        Ok(out) => GitRun::from_out(&out),
        Err(e) => GitRun::fail(e),
    };
    super::info::invalidate(&root.to_string_lossy());
    match log.is_empty() {
        true => run,
        false => GitRun {
            ok: run.ok,
            output: format!("{log}\n\n{}", run.output),
        },
    }
}

#[tauri::command]
pub async fn git_pr_info(path: String) -> Result<PrInfo, String> {
    tauri::async_runtime::spawn_blocking(move || info(&path))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn git_pr_commits(path: String, base: String) -> Result<Vec<Commit>, String> {
    tauri::async_runtime::spawn_blocking(move || commits(&path, &base))
        .await
        .map_err(|e| e.to_string())?
}

/// `gh pr create` for the current branch, pushed first when needed.
#[tauri::command]
pub async fn git_pr_create(
    path: String,
    base: String,
    title: String,
    body: String,
    draft: bool,
) -> GitRun {
    tauri::async_runtime::spawn_blocking(move || create(&path, &base, &title, &body, draft))
        .await
        .unwrap_or_else(|e| GitRun::fail(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_prefixes() {
        assert_eq!(version_prefix("19.0-merge-branches-sea"), Some("19.0"));
        assert_eq!(version_prefix("saas-17.4-fix"), Some("saas-17.4"));
        assert_eq!(version_prefix("19.0"), None);
        assert_eq!(version_prefix("feature-x"), None);
        assert_eq!(version_prefix("main"), None);
        assert_eq!(version_prefix("saas-x"), None);
    }

    #[test]
    fn branch_names() {
        assert!(valid_branch("19.0"));
        assert!(valid_branch("feat/a_b-c.d"));
        assert!(!valid_branch("-x"));
        assert!(!valid_branch("a..b"));
        assert!(!valid_branch("a b"));
        assert!(!valid_branch(""));
    }
}
