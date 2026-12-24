//! Pull requests of the current branch, through the GitHub CLI: the open one if any, the
//! bases and commits the creation form offers (`gh pr create` itself runs in the UI's Output
//! terminal, where the push before it can ask for a passphrase).

use super::exec::{git, program, Opts};
use super::remote::github_slug;
use super::root_of;
use crate::odev::PrSuggestion;
use crate::system::run_with;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

const GH_TIMEOUT: Duration = Duration::from_secs(15);
/// Branches offered as base, most recently updated first.
const MAX_BASES: usize = 400;
const MAX_COMMITS: usize = 50;
/// Pull requests of the user read per repository for the list's badges, newest first.
const MAX_LISTED: &str = "200";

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

pub(super) fn gh(root: &Path, args: &[&str], opts: Opts) -> Result<super::exec::GitOut, String> {
    let gh = gh_path().ok_or("The GitHub CLI (gh) is not installed.")?;
    // gh runs git in the repository, with its settings.
    if let Some(why) = super::guard::online_refusal(root) {
        return Err(why);
    }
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

/// A branch name safe to pass to git, gh and a shell: no option, no range, no odd character.
pub(crate) fn valid_branch(name: &str) -> bool {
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

pub(super) fn current_branch(root: &Path) -> Option<String> {
    read_lines(root, &["symbolic-ref", "--quiet", "--short", "HEAD"]).pop()
}

pub(super) fn origin_branches(root: &Path) -> Vec<String> {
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

/// A pull request as the list's badges show it, by the branch it comes from.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BranchPr {
    number: u64,
    url: String,
    title: String,
    /// OPEN, CLOSED or MERGED.
    state: String,
    is_draft: bool,
    head_ref_name: String,
    /// The runners' overall result on its last commit (Forgejo): success, failure, error,
    /// pending or warning; `None` when unknown or without runners.
    #[serde(default)]
    ci: Option<String>,
    #[serde(default)]
    checks: Vec<super::forgejo::Check>,
}

impl BranchPr {
    pub(super) fn new(
        number: u64,
        url: String,
        title: String,
        state: String,
        is_draft: bool,
        head: String,
    ) -> Self {
        BranchPr {
            number,
            url,
            title,
            state,
            is_draft,
            head_ref_name: head,
            ci: None,
            checks: Vec::new(),
        }
    }
    pub(super) fn is_open(&self) -> bool {
        self.state == "OPEN"
    }
    #[cfg(test)]
    pub(super) fn state(&self) -> &str {
        &self.state
    }
    #[cfg(test)]
    pub(super) fn is_draft(&self) -> bool {
        self.is_draft
    }
    pub(super) fn set_ci(&mut self, ci: String, checks: Vec<super::forgejo::Check>) {
        self.ci = Some(ci);
        self.checks = checks;
    }
}

/// The newest pull request of each branch among `prs` (newest first, as `gh pr list` gives them).
fn newest_by_branch(prs: Vec<BranchPr>) -> HashMap<String, BranchPr> {
    let mut out = HashMap::new();
    for pr in prs {
        out.entry(pr.head_ref_name.clone()).or_insert(pr);
    }
    out
}

/// The pull requests of the repository of `path`, by branch (read only): the user's own on
/// GitHub (`gh`), the repository's on a Forgejo or Gitea server `tea` knows. Empty without
/// them; `None` when the server did not answer, to be asked again sooner.
fn branch_prs(path: &str) -> Option<HashMap<String, BranchPr>> {
    let Ok(root) = root_of(path) else {
        return Some(HashMap::new());
    };
    let Some(url) = read_lines(&root, &["remote", "get-url", "origin"]).pop() else {
        return Some(HashMap::new());
    };
    if github_slug(&url).is_none() {
        return super::forgejo::pull_requests(&root, &url).map(newest_by_branch);
    }
    let args = [
        "pr",
        "list",
        "--state",
        "all",
        "--author",
        "@me",
        "--limit",
        MAX_LISTED,
        "--json",
        "number,url,title,state,isDraft,headRefName",
    ];
    // No gh: nothing to read, not a failure.
    let Ok(out) = gh(&root, &args, Opts::read().timeout(GH_TIMEOUT)) else {
        return Some(HashMap::new());
    };
    let prs: Vec<BranchPr> = out
        .ok()
        .then(|| serde_json::from_slice(&out.stdout).ok())??;
    Some(newest_by_branch(prs))
}

/// The newest pull request of each branch, per folder of `paths` (the list's badges); `null`
/// for a folder whose server did not answer.
#[tauri::command]
pub async fn git_branch_prs(
    paths: Vec<String>,
) -> HashMap<String, Option<HashMap<String, BranchPr>>> {
    tauri::async_runtime::spawn_blocking(move || {
        paths
            .into_iter()
            .map(|p| {
                let prs = branch_prs(&p);
                (p, prs)
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// One check of a pull request, GitHub's and Forgejo's alike.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CheckRun {
    name: String,
    workflow: String,
    /// pass, fail, pending, skipping or cancel (`gh pr checks`' buckets).
    bucket: String,
    link: String,
    description: String,
    started_at: String,
    completed_at: String,
}

#[derive(Serialize, Debug, Default)]
pub struct PrChecks {
    /// `github`, `forgejo`, or empty when the repository is on neither.
    forge: String,
    /// The branch's pull request on Forgejo (GitHub's comes with [`git_pr_info`]).
    pr: Option<BranchPr>,
    checks: Vec<CheckRun>,
}

/// Forgejo's status of a runner as `gh pr checks` would bucket it.
fn forgejo_bucket(state: &str) -> &'static str {
    match state {
        "success" | "warning" => "pass",
        "failure" | "error" => "fail",
        _ => "pending",
    }
}

/// `Build & Test / Run Tests (pull_request)` → (`Build & Test`, `Run Tests (pull_request)`).
fn split_context(context: &str) -> (String, String) {
    match context.split_once(" / ") {
        Some((workflow, name)) => (workflow.to_string(), name.to_string()),
        None => (String::new(), context.to_string()),
    }
}

fn forgejo_check(c: &super::forgejo::Check) -> CheckRun {
    let bucket = forgejo_bucket(&c.state);
    let (workflow, name) = split_context(&c.name);
    CheckRun {
        name,
        workflow,
        bucket: bucket.to_string(),
        link: c.url.clone(),
        description: String::new(),
        started_at: c.started_at.clone(),
        completed_at: if bucket == "pending" {
            String::new()
        } else {
            c.updated_at.clone()
        },
    }
}

/// `gh pr checks` with nothing to list: no pull request for the branch, or no check on it.
fn quiet_gh_failure(text: &str) -> bool {
    text.contains("no pull requests found") || text.contains("no checks reported")
}

/// The checks of the current branch's pull request: `gh pr checks` on GitHub, the commit
/// status of its last commit through `tea` on Forgejo. Read only.
fn pr_checks(path: &str) -> Result<PrChecks, String> {
    let root = root_of(path)?;
    let Some(url) = read_lines(&root, &["remote", "get-url", "origin"]).pop() else {
        return Ok(PrChecks::default());
    };
    let Some(branch) = current_branch(&root) else {
        return Ok(PrChecks::default());
    };
    if github_slug(&url).is_some() {
        let args = [
            "pr",
            "checks",
            "--json",
            "name,workflow,bucket,link,description,startedAt,completedAt",
        ];
        let out = gh(&root, &args, Opts::read().timeout(GH_TIMEOUT))?;
        // gh exits 8 while checks run and 1 when one failed, the list still on stdout. Without
        // a pull request or checks there is nothing to show; any other failure is told.
        let checks = match serde_json::from_slice(&out.stdout) {
            Ok(checks) => checks,
            Err(_) if quiet_gh_failure(&out.error()) => Vec::new(),
            Err(_) => return Err(out.error()),
        };
        return Ok(PrChecks {
            forge: "github".into(),
            pr: None,
            checks,
        });
    }
    let prs = super::forgejo::pull_requests(&root, &url).ok_or("The server did not answer.")?;
    let pr = prs.into_iter().find(|p| p.head_ref_name == branch);
    let checks = pr
        .as_ref()
        .map_or_else(Vec::new, |p| p.checks.iter().map(forgejo_check).collect());
    Ok(PrChecks {
        forge: if super::forgejo::has_login(&root, &url) {
            "forgejo".into()
        } else {
            String::new()
        },
        pr,
        checks,
    })
}

#[tauri::command]
pub async fn git_pr_checks(path: String) -> Result<PrChecks, String> {
    tauri::async_runtime::spawn_blocking(move || pr_checks(&path))
        .await
        .map_err(|e| e.to_string())?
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

/// Title and description of the pull request of the current branch against `base`, written
/// by `odev ai --headless` (up to 4 minutes).
#[tauri::command]
pub async fn git_pr_suggest(
    path: String,
    base: String,
    template: Option<String>,
) -> Result<PrSuggestion, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if !valid_branch(&base) {
            return Err(format!("Invalid branch name: {base}"));
        }
        let root = root_of(&path)?;
        if commits(&path, &base)?.is_empty() {
            return Err(format!("No commit on this branch is missing from {base}."));
        }
        crate::odev::suggest_pr(&root, &base, template.as_deref().unwrap_or_default())
    })
    .await
    .map_err(|e| e.to_string())?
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
    fn keeps_the_newest_pr_of_each_branch() {
        let pr = |number, head: &str| {
            BranchPr::new(
                number,
                String::new(),
                String::new(),
                "OPEN".into(),
                false,
                head.into(),
            )
        };
        let map = newest_by_branch(vec![pr(9, "a"), pr(7, "b"), pr(3, "a")]);
        assert_eq!(map["a"].number, 9);
        assert_eq!(map["b"].number, 7);
        assert_eq!(map.len(), 2);
    }

    #[test]
    fn reads_forgejo_checks_as_gh_does() {
        let c = super::super::forgejo::Check {
            name: "Build & Test / Run Tests (pull_request)".into(),
            state: "failure".into(),
            url: "u".into(),
            started_at: "a".into(),
            updated_at: "b".into(),
        };
        let run = forgejo_check(&c);
        assert_eq!(
            (run.workflow.as_str(), run.name.as_str()),
            ("Build & Test", "Run Tests (pull_request)")
        );
        assert_eq!(
            (run.bucket.as_str(), run.completed_at.as_str()),
            ("fail", "b")
        );
        assert_eq!(forgejo_bucket("pending"), "pending");
        assert_eq!(forgejo_bucket("warning"), "pass");
        assert_eq!(split_context("lint").1, "lint");
        let gh: Vec<CheckRun> = serde_json::from_str(
            r#"[{"name":"t","workflow":"w","bucket":"pending","link":"l","startedAt":"s","completedAt":"0001-01-01T00:00:00Z"}]"#,
        )
        .unwrap();
        assert_eq!(gh[0].bucket, "pending");
    }

    #[test]
    fn branch_names() {
        assert!(valid_branch("19.0"));
        assert!(valid_branch("feat/a_b-c.d"));
        assert!(!valid_branch("-x"));
        assert!(!valid_branch("a..b"));
        assert!(!valid_branch("a b"));
        for bad in ["", "/x", ".x", "a;b", "a$(b)"] {
            assert!(!valid_branch(bad), "{bad}");
        }
    }
}
