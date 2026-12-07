//! Pull requests and their runners on a Forgejo or Gitea server, through `tea`, the user's
//! own CLI: Odesk keeps no token. Only read requests (`tea api` GETs), and only to the server
//! of a `tea` login whose host is that of `origin`: never `tea`'s default login, which would
//! send the repository's name to another server.

use super::exec::{program, Opts};
use super::pr::BranchPr;
use super::remote::{host_of, host_slug};
use crate::system::run_with;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

const TEA_TIMEOUT: Duration = Duration::from_secs(15);
/// Most recently updated pull requests read per repository.
const LISTED: &str = "50";
/// Open pull requests whose runners are read, each one request.
const MAX_CI: usize = 10;

static TEA_PATH: Mutex<Option<Option<PathBuf>>> = Mutex::new(None);

/// Absolute path of `tea`, found once through the login shell; `None` when not installed.
fn tea_path() -> Option<PathBuf> {
    let mut cached = TEA_PATH.lock().unwrap_or_else(|e| e.into_inner());
    cached
        .get_or_insert_with(|| {
            let out = run_with("command -v tea", Duration::from_secs(6));
            let line = out
                .text
                .lines()
                .map(str::trim)
                .rfind(|l| l.starts_with('/'));
            line.filter(|_| out.ok()).map(PathBuf::from)
        })
        .clone()
}

/// One runner's result on a commit (a Forgejo Actions job, or any commit status).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct Check {
    pub name: String,
    /// success, failure, error, pending or warning.
    pub state: String,
    pub url: String,
    /// When the runner started, and last changed (its end once done), ISO 8601.
    #[serde(default)]
    pub started_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Deserialize)]
struct Login {
    name: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    ssh_host: String,
}

/// The `tea` login for `host`: its URL's host or its SSH host is that one.
fn login_for(logins: &[Login], host: &str) -> Option<String> {
    logins
        .iter()
        .find(|l| {
            host_of(&l.url).as_deref() == Some(host)
                || host_of(&l.ssh_host).as_deref() == Some(host)
        })
        .map(|l| l.name.clone())
}

struct Tea {
    path: PathBuf,
    login: String,
    slug: String,
}

impl Tea {
    /// `tea api` GET of `endpoint` on the login's server, parsed; `None` on any failure.
    fn get(&self, root: &Path, endpoint: &str) -> Option<Value> {
        let args = [
            "api",
            "--login",
            self.login.as_str(),
            "--repo",
            self.slug.as_str(),
            endpoint,
        ];
        let out = program(&self.path, root, &args, &Opts::read().timeout(TEA_TIMEOUT));
        out.ok()
            .then(|| serde_json::from_slice(&out.stdout).ok())
            .flatten()
    }
}

fn tea_for(root: &Path, origin: &str) -> Option<Tea> {
    let (host, slug) = host_slug(origin)?;
    let path = tea_path()?;
    let out = program(
        &path,
        root,
        &["logins", "list", "--output", "json"],
        &Opts::read().timeout(TEA_TIMEOUT),
    );
    let logins: Vec<Login> = serde_json::from_slice(&out.stdout).ok()?;
    let login = login_for(&logins, &host)?;
    Some(Tea { path, login, slug })
}

/// `tea` has a login for the server of `origin`.
pub(super) fn has_login(root: &Path, origin: &str) -> bool {
    tea_for(root, origin).is_some()
}

/// A Forgejo pull request as the list shows it. Forgejo says `closed` for a merged one and
/// marks drafts with a `WIP:` title (or `draft` on newer servers).
fn branch_pr(v: &Value) -> Option<(BranchPr, String)> {
    let title = v["title"].as_str().unwrap_or_default().to_string();
    let state = match (v["state"].as_str(), v["merged"].as_bool()) {
        (_, Some(true)) => "MERGED",
        (Some("open"), _) => "OPEN",
        _ => "CLOSED",
    };
    let draft = v["draft"].as_bool() == Some(true)
        || ["WIP:", "[WIP]"]
            .iter()
            .any(|p| title.to_uppercase().starts_with(p));
    let pr = BranchPr::new(
        v["number"].as_u64()?,
        v["html_url"].as_str().unwrap_or_default().to_string(),
        title,
        state.to_string(),
        draft,
        v["head"]["ref"].as_str()?.to_string(),
    );
    Some((
        pr,
        v["head"]["sha"].as_str().unwrap_or_default().to_string(),
    ))
}

fn valid_sha(sha: &str) -> bool {
    (7..=64).contains(&sha.len()) && sha.chars().all(|c| c.is_ascii_hexdigit())
}

/// The runners of commit `sha`: Forgejo's combined status, `None` when there are none.
fn checks_of(v: &Value) -> Option<(String, Vec<Check>)> {
    let list = v["statuses"].as_array().filter(|l| !l.is_empty())?;
    let checks = list
        .iter()
        .map(|c| Check {
            name: c["context"].as_str().unwrap_or_default().to_string(),
            state: c["status"].as_str().unwrap_or_default().to_string(),
            url: c["target_url"].as_str().unwrap_or_default().to_string(),
            started_at: c["created_at"].as_str().unwrap_or_default().to_string(),
            updated_at: c["updated_at"].as_str().unwrap_or_default().to_string(),
        })
        .collect();
    Some((v["state"].as_str().unwrap_or("pending").to_string(), checks))
}

/// The pull requests of the repository at `root` (its `origin` is `origin`), newest updated
/// first, with the runners of the open ones. None at all without `tea` or a login for its
/// server; `None` when the server did not answer.
pub(super) fn pull_requests(root: &Path, origin: &str) -> Option<Vec<BranchPr>> {
    let Some(tea) = tea_for(root, origin) else {
        return Some(Vec::new());
    };
    let endpoint =
        format!("/repos/{{owner}}/{{repo}}/pulls?state=all&sort=recentupdate&limit={LISTED}");
    let list = tea.get(root, &endpoint)?;
    let mut prs: Vec<(BranchPr, String)> = list.as_array()?.iter().filter_map(branch_pr).collect();
    for (pr, sha) in prs
        .iter_mut()
        .filter(|(pr, sha)| pr.is_open() && valid_sha(sha))
        .take(MAX_CI)
    {
        let status = tea.get(
            root,
            &format!("/repos/{{owner}}/{{repo}}/commits/{sha}/status"),
        );
        if let Some((ci, checks)) = status.as_ref().and_then(checks_of) {
            pr.set_ci(ci, checks);
        }
    }
    Some(prs.into_iter().map(|(pr, _)| pr).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn picks_the_login_of_the_remote_host_only() {
        let logins = vec![
            Login {
                name: "codeberg".into(),
                url: "https://codeberg.org".into(),
                ssh_host: "codeberg.org".into(),
            },
            Login {
                name: "soez".into(),
                url: "https://git.soez.be".into(),
                ssh_host: "git.soez.be:2222".into(),
            },
        ];
        assert_eq!(login_for(&logins, "git.soez.be").as_deref(), Some("soez"));
        assert_eq!(login_for(&logins, "github.com"), None);
        let (host, slug) = host_slug("ssh://git@git.soez.be/SoEz/odev-desk.git").unwrap();
        assert_eq!(
            (host.as_str(), slug.as_str()),
            ("git.soez.be", "SoEz/odev-desk")
        );
    }

    #[test]
    fn reads_merged_and_draft_pull_requests() {
        let pr = |state: &str, merged: bool, title: &str| {
            json!({"number": 4, "html_url": "u", "title": title, "state": state, "merged": merged,
                   "head": {"ref": "feat", "sha": "abc1234"}})
        };
        let (merged, sha) = branch_pr(&pr("closed", true, "x")).unwrap();
        assert_eq!((merged.state(), sha.as_str()), ("MERGED", "abc1234"));
        assert_eq!(
            branch_pr(&pr("closed", false, "x")).unwrap().0.state(),
            "CLOSED"
        );
        let (wip, _) = branch_pr(&pr("open", false, "WIP: x")).unwrap();
        assert!(wip.is_open() && wip.is_draft());
    }

    #[test]
    fn reads_the_runners() {
        let v = json!({"state": "failure", "statuses": [
            {"status": "success", "context": "build / lint", "target_url": "http://h/1"},
            {"status": "failure", "context": "build / test", "target_url": "http://h/2"}]});
        let (ci, checks) = checks_of(&v).unwrap();
        assert_eq!(ci, "failure");
        assert_eq!(checks[1].name, "build / test");
        assert_eq!(checks_of(&json!({"state": "", "statuses": []})), None);
        assert!(valid_sha("abc1234") && !valid_sha("abc") && !valid_sha("../x/y/z"));
    }
}
