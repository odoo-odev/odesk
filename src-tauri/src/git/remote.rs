//! The `origin` remote: its URL without credentials, its GitHub slug and whether the
//! user may push to it.

use super::exec::{git, Opts};
use crate::system::run_with;
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const GH_TIMEOUT: Duration = Duration::from_secs(6);
const PUSH_TTL: Duration = Duration::from_secs(10 * 60);

static CAN_PUSH: LazyLock<Mutex<HashMap<String, (Instant, bool)>>> =
    LazyLock::new(Default::default);

#[derive(Serialize, Debug, Default, PartialEq)]
pub struct GitRemote {
    /// URL of `origin`, credentials stripped from http(s) URLs.
    pub url: Option<String>,
    /// `owner/repo` for github.com remotes.
    pub slug: Option<String>,
    /// `None` when unknown (no gh, not GitHub, offline).
    pub can_push: Option<bool>,
    /// The repository's page, `https://host/owner/repo`, for any host (GitHub, Forgejo…).
    pub web_url: Option<String>,
}

/// `https://user:token@host/path` → `https://host/path`.
pub(super) fn strip_credentials(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") {
        return url.to_string();
    }
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = authority.rsplit('@').next().unwrap_or(authority);
    format!("{scheme}://{host}{path}")
}

/// (host, path) of `scheme://[user@]host[:port]/path` or scp-like `[user@]host:path`.
fn host_and_path(url: &str) -> Option<(&str, &str)> {
    let (authority, path) = match url.split_once("://") {
        Some((_, rest)) => rest.split_once('/')?,
        None => url
            .split_once(':')
            .filter(|(host, _)| !host.contains('/'))?,
    };
    let host = authority.rsplit('@').next()?;
    Some((host.split(':').next()?, path))
}

fn valid_segment(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// (host, `owner/repo`) of any remote URL, ssh or https: a Forgejo or Gitea one, say.
pub(super) fn host_slug(url: &str) -> Option<(String, String)> {
    let (host, path) = host_and_path(url.trim())?;
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, repo) = path.split_once('/')?;
    (!host.is_empty() && valid_segment(owner) && valid_segment(repo))
        .then(|| (host.to_ascii_lowercase(), format!("{owner}/{repo}")))
}

/// `https://host/owner/repo` of a remote URL, ssh or https; `None` for a local path.
pub(super) fn web_url(url: &str) -> Option<String> {
    host_slug(url).map(|(host, slug)| format!("https://{host}/{slug}"))
}

/// The host of a URL or `host[:port]`, lowercased: `https://git.x.be:3000/` → `git.x.be`.
pub(super) fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split('/').next()?;
    let host = authority.rsplit('@').next()?.split(':').next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// `owner/repo` of a github.com remote URL, ssh or https.
pub(super) fn github_slug(url: &str) -> Option<String> {
    let (host, path) = host_and_path(url.trim())?;
    if !host.eq_ignore_ascii_case("github.com") && !host.eq_ignore_ascii_case("www.github.com") {
        return None;
    }
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, repo) = path.split_once('/')?;
    (valid_segment(owner) && valid_segment(repo)).then(|| format!("{owner}/{repo}"))
}

/// Ask `gh` whether the user may push to `slug` (already restricted to shell-safe chars).
fn query_can_push(slug: &str) -> Option<bool> {
    let out = run_with(
        &format!("gh api repos/{slug} --jq .permissions.push"),
        GH_TIMEOUT,
    );
    if !out.ok() {
        return None;
    }
    match out.text.lines().last().map(str::trim) {
        Some("true") => Some(true),
        Some("false") => Some(false),
        _ => None,
    }
}

/// [`query_can_push`], definite answers cached [`PUSH_TTL`].
fn can_push(slug: &str) -> Option<bool> {
    let cache = || CAN_PUSH.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, value)) = cache().get(slug) {
        if at.elapsed() < PUSH_TTL {
            return Some(*value);
        }
    }
    let value = query_can_push(slug)?;
    cache().insert(slug.to_string(), (Instant::now(), value));
    Some(value)
}

pub(super) fn remote(root: &Path) -> GitRemote {
    let out = git(root, &["remote", "get-url", "origin"], &Opts::read());
    let url = out.stdout_text().trim().to_string();
    if !out.ok() || url.is_empty() {
        return GitRemote::default();
    }
    let slug = github_slug(&url);
    GitRemote {
        web_url: web_url(&url),
        url: Some(strip_credentials(&url)),
        can_push: slug.as_deref().and_then(can_push),
        slug,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_urls() {
        assert_eq!(
            web_url("git@github.com:odoo-ps/psbe-a.git").as_deref(),
            Some("https://github.com/odoo-ps/psbe-a")
        );
        assert_eq!(
            web_url("https://x:tok@git.soez.be/o/r.git").as_deref(),
            Some("https://git.soez.be/o/r")
        );
        assert_eq!(
            web_url("ssh://git@git.soez.be:2222/o/r.git").as_deref(),
            Some("https://git.soez.be/o/r")
        );
        assert_eq!(web_url("/srv/git/r.git"), None);
    }

    #[test]
    fn parses_github_slugs() {
        let slug = |u| github_slug(u);
        assert_eq!(slug("git@github.com:o/r.git").as_deref(), Some("o/r"));
        assert_eq!(slug("git@github.com:o/r").as_deref(), Some("o/r"));
        assert_eq!(slug("https://github.com/o/r").as_deref(), Some("o/r"));
        assert_eq!(slug("https://github.com/o/r.git").as_deref(), Some("o/r"));
        assert_eq!(slug("https://github.com/o/r/").as_deref(), Some("o/r"));
        assert_eq!(
            slug("https://x:tok@GitHub.com/odoo-ps/psbe-a.b.git").as_deref(),
            Some("odoo-ps/psbe-a.b")
        );
        assert_eq!(slug("ssh://git@github.com/o/r.git").as_deref(), Some("o/r"));
        assert_eq!(
            slug("ssh://git@github.com:22/o/r.git").as_deref(),
            Some("o/r")
        );
    }

    #[test]
    fn rejects_other_remotes() {
        let slug = |u| github_slug(u);
        assert_eq!(slug("git@gitlab.com:o/r.git"), None);
        assert_eq!(slug("https://gitlab.com/o/r.git"), None);
        assert_eq!(slug("https://github.com.evil.io/o/r"), None);
        assert_eq!(slug("/srv/git/r.git"), None);
        assert_eq!(slug("../r"), None);
        assert_eq!(slug("https://github.com/o"), None);
        assert_eq!(slug("https://github.com/o/r/tree/x"), None);
        assert_eq!(slug("git@github.com:o/r;rm -rf ~"), None);
    }

    #[test]
    fn strips_credentials() {
        assert_eq!(
            strip_credentials("https://user:tok@github.com/o/r.git"),
            "https://github.com/o/r.git"
        );
        assert_eq!(
            strip_credentials("https://github.com/o/r"),
            "https://github.com/o/r"
        );
        assert_eq!(
            strip_credentials("git@github.com:o/r.git"),
            "git@github.com:o/r.git"
        );
        assert_eq!(strip_credentials("http://tok@host"), "http://host");
    }
}
