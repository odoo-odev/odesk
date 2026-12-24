//! Detection and installation of `pre-commit` and `lefthook` Git hooks for a workspace.
//!
//! Checks are read-only and local by default: config files on disk (including unversioned
//! `lefthook.yml` / `lefthook-local.yml`), installed hook scripts under the repository's
//! resolved hooks directory (`git rev-parse --git-path hooks`, which handles worktrees and
//! `core.hooksPath`), and optionally whether a Copier-managed `.copier-answers.yml` is behind
//! its upstream template tag (cached for one hour).

use super::exec::{confined, git, Opts, WRITE_TIMEOUT};
use super::remote::host_of;
use super::{checked_dir, nested, repo_root, root_of, GitRun};
use crate::system::strip_ansi;
use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const PRE_COMMIT_CONFIGS: &[&str] = &[".pre-commit-config.yaml", ".pre-commit-config.yml"];
const LEFTHOOK_CONFIGS: &[&str] = &[
    "lefthook.yml",
    ".lefthook.yml",
    "lefthook.yaml",
    ".lefthook.yaml",
    "lefthook.toml",
    ".lefthook.toml",
    "lefthook.json",
    ".lefthook.json",
    "lefthook-local.yml",
    ".lefthook-local.yml",
];
const HOOK_FILES: &[&str] = &["pre-commit", "commit-msg", "pre-push", "prepare-commit-msg"];
const COPIER_ANSWERS_FILE: &str = ".copier-answers.yml";
const REMOTE_CACHE_TTL: Duration = Duration::from_secs(3600);
const REMOTE_TIMEOUT: Duration = Duration::from_secs(5);
const HOOK_READ_CAP: usize = 4096;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct RepoHookStatus {
    pub root: String,
    pub name: String,
    pub pre_commit_config: bool,
    pub lefthook_config: Option<String>,
    pub pre_commit_installed: bool,
    pub lefthook_installed: bool,
    pub copier_commit: Option<String>,
    pub copier_latest: Option<String>,
    pub copier_outdated: bool,
    pub pre_commit_bin: bool,
    pub lefthook_bin: bool,
    pub hooks_dir: Option<String>,
    /// Odoo series of the modules in the repository (`19.0`), from their manifests.
    pub odoo_version: Option<String>,
}

type RemoteCacheEntry = (Instant, Option<String>);
type RemoteCache = Mutex<HashMap<String, RemoteCacheEntry>>;

fn remote_cache() -> &'static RemoteCache {
    static CACHE: OnceLock<RemoteCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn has_binary(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| {
        let candidate = dir.join(name);
        fs::metadata(&candidate)
            .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
            .unwrap_or(false)
    })
}

fn detect_lefthook_config(root: &Path) -> Option<String> {
    LEFTHOOK_CONFIGS
        .iter()
        .find(|name| root.join(name).is_file())
        .map(|name| (*name).to_string())
}

pub(super) fn resolve_hooks_dir(root: &Path) -> Option<PathBuf> {
    let out = git(root, &["rev-parse", "--git-path", "hooks"], &Opts::read());
    if !out.ok() {
        return None;
    }
    let raw = out.stdout_text().trim().to_string();
    if raw.is_empty() {
        return None;
    }
    let path = PathBuf::from(&raw);
    Some(if path.is_absolute() {
        path
    } else {
        root.join(path)
    })
}

fn scan_installed_hooks(hooks_dir: &Path) -> (bool, bool) {
    let mut pre_commit = false;
    let mut lefthook = false;
    for name in HOOK_FILES {
        let path = hooks_dir.join(name);
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() || (meta.permissions().mode() & 0o111 == 0) {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let slice = &bytes[..bytes.len().min(HOOK_READ_CAP)];
        let text = String::from_utf8_lossy(slice);
        // A lefthook script names the hook it runs, which must not count as pre-commit's.
        if text.contains("lefthook") {
            lefthook = true;
        } else if text.contains("pre-commit") || text.contains("pre_commit") {
            pre_commit = true;
        }
    }
    (pre_commit, lefthook)
}

fn unquote_yaml_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}

fn parse_copier_answers(text: &str) -> (Option<String>, Option<String>) {
    let mut commit = None;
    let mut src_path = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("_commit:") {
            let val = unquote_yaml_value(rest);
            if !val.is_empty() {
                commit = Some(val);
            }
        } else if let Some(rest) = line.strip_prefix("_src_path:") {
            let val = unquote_yaml_value(rest);
            if !val.is_empty() {
                src_path = Some(val);
            }
        }
    }
    (commit, src_path)
}

/// A template URL git may contact: the answers file is in the work tree, which the agent
/// can write, so nothing else (a local path, an `ext::` command) is ever passed to git, nor a
/// server the repository itself (`origin`) is not on: it would learn who asks, from where.
fn may_contact(src: &str, origin: Option<&str>) -> bool {
    let remote = ["https://", "ssh://", "git@"]
        .iter()
        .any(|p| src.starts_with(p));
    let host = host_of(src);
    remote && host.is_some() && host == origin.and_then(host_of)
}

fn origin_url(root: &Path) -> Option<String> {
    let out = git(root, &["remote", "get-url", "origin"], &Opts::read());
    out.ok().then(|| out.stdout_text().trim().to_string())
}

fn parse_version_key(tag: &str) -> Option<Vec<u64>> {
    let cleaned = tag.trim_start_matches('v');
    let parts: Option<Vec<u64>> = cleaned.split('.').map(|p| p.parse::<u64>().ok()).collect();
    parts.filter(|v| !v.is_empty())
}

fn latest_tag_from_ls_remote(stdout: &str) -> Option<String> {
    let tags: Vec<String> = stdout
        .lines()
        .filter_map(|line| {
            let ref_name = line.split_whitespace().nth(1)?;
            let tag = ref_name.strip_prefix("refs/tags/")?;
            if tag.ends_with("^{}") {
                None
            } else {
                Some(tag.to_string())
            }
        })
        .collect();
    if tags.is_empty() {
        return None;
    }
    let mut versioned: Vec<(Vec<u64>, &String)> = tags
        .iter()
        .filter_map(|t| parse_version_key(t).map(|k| (k, t)))
        .collect();
    if !versioned.is_empty() {
        versioned.sort_by(|a, b| a.0.cmp(&b.0));
        return versioned.last().map(|(_, t)| (*t).clone());
    }
    tags.last().cloned()
}

fn latest_copier_tag(root: &Path, src_path: &str) -> Option<String> {
    if let Ok(guard) = remote_cache().lock() {
        if let Some((at, cached)) = guard.get(src_path) {
            if at.elapsed() < REMOTE_CACHE_TTL {
                return cached.clone();
            }
        }
    }
    let out = git(
        root,
        &["ls-remote", "--tags", "--refs", "--", src_path],
        &Opts::read().timeout(REMOTE_TIMEOUT).online(),
    );
    let latest = if out.ok() {
        latest_tag_from_ls_remote(&out.stdout_text())
    } else {
        None
    };
    if let Ok(mut guard) = remote_cache().lock() {
        guard.insert(src_path.to_string(), (Instant::now(), latest.clone()));
    }
    latest
}

fn inspect_repo(
    root: &Path,
    check_remote: bool,
    pre_commit_bin: bool,
    lefthook_bin: bool,
) -> RepoHookStatus {
    let name = root
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_string();
    let pre_commit_config = PRE_COMMIT_CONFIGS.iter().any(|f| root.join(f).is_file());
    let lefthook_config = detect_lefthook_config(root);
    let hooks_dir = resolve_hooks_dir(root);
    let (pre_commit_installed, lefthook_installed) = hooks_dir
        .as_deref()
        .map(scan_installed_hooks)
        .unwrap_or((false, false));

    let (copier_commit, copier_src) = fs::read_to_string(root.join(COPIER_ANSWERS_FILE))
        .ok()
        .map(|text| parse_copier_answers(&text))
        .unwrap_or((None, None));

    let copier_latest = match (check_remote, copier_src.as_deref()) {
        (true, Some(src)) if may_contact(src, origin_url(root).as_deref()) => {
            latest_copier_tag(root, src)
        }
        _ => None,
    };
    let copier_outdated = match (copier_commit.as_deref(), copier_latest.as_deref()) {
        (Some(cur), Some(latest)) => cur != latest,
        _ => false,
    };

    RepoHookStatus {
        root: root.to_string_lossy().into_owned(),
        name,
        pre_commit_config,
        lefthook_config,
        pre_commit_installed,
        lefthook_installed,
        copier_commit,
        copier_latest,
        copier_outdated,
        pre_commit_bin,
        lefthook_bin,
        hooks_dir: hooks_dir.map(|p| p.to_string_lossy().into_owned()),
        odoo_version: super::odoo::odoo_series(root),
    }
}

/// Inspect hook configuration and installation for the repository at `path`, or for every
/// nested repository inside `path` when `path` is a multi-repo workspace folder.
#[tauri::command]
pub async fn git_hooks_status(
    path: String,
    check_remote: Option<bool>,
) -> Result<Vec<RepoHookStatus>, String> {
    let check_remote = check_remote.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        let dir = checked_dir(&path)?;
        let repos: Vec<PathBuf> = match repo_root(dir) {
            Ok(root) => vec![PathBuf::from(root)],
            Err(_) => nested::find(dir).into_iter().map(PathBuf::from).collect(),
        };
        if repos.is_empty() {
            return Ok(Vec::new());
        }
        let pre_commit_bin = has_binary("pre-commit");
        let lefthook_bin = has_binary("lefthook");
        Ok(repos
            .iter()
            .map(|r| inspect_repo(r, check_remote, pre_commit_bin, lefthook_bin))
            .collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Run `pre-commit install` or `lefthook install` in `repo`, confined like a commit's hooks:
/// both read the repository's configuration, which the agent can write.
#[tauri::command]
pub async fn git_hooks_install(repo: String, tool: String) -> Result<GitRun, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let root = root_of(&repo)?;
        let (program, args): (&str, &[&str]) = match tool.as_str() {
            // Ignore global core.hooksPath so pre-commit installs cleanly into the repo.
            "pre-commit" => ("env", &["GIT_CONFIG=/dev/null", "pre-commit", "install"]),
            "lefthook" => ("lefthook", &["install"]),
            other => return Err(format!("Unsupported hook tool: {other}")),
        };
        // Installing writes the hooks, which a commit's own hooks cannot.
        let opts = Opts::write(WRITE_TIMEOUT).settings().net();
        let out = confined(Path::new(program), &root, args, &opts);
        let mut combined = out.stdout_text();
        let err = String::from_utf8_lossy(&out.stderr);
        if !err.trim().is_empty() {
            if !combined.is_empty() && !combined.ends_with('\n') {
                combined.push('\n');
            }
            combined.push_str(err.trim());
        }
        Ok(GitRun {
            ok: out.ok(),
            output: strip_ansi(&combined).trim().to_string(),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copier_answers_extracts_commit_and_source() {
        let yaml = "\
# Changes here will be overwritten by Copier
_commit: v1.4.2
_src_path: git@github.com:odoo-ps/psbe-ps-tech-tools.git
odoo_version: '19.0'
";
        assert_eq!(
            parse_copier_answers(yaml),
            (
                Some("v1.4.2".to_string()),
                Some("git@github.com:odoo-ps/psbe-ps-tech-tools.git".to_string()),
            )
        );
    }

    #[test]
    fn a_template_is_asked_about_only_on_the_repositorys_server() {
        let origin = Some("git@github.com:odoo-ps/psbe-x.git");
        assert!(may_contact("https://github.com/odoo-ps/tools.git", origin));
        assert!(may_contact("git@github.com:odoo-ps/tools.git", origin));
        assert!(!may_contact("https://evil.example/tools.git", origin));
        assert!(!may_contact(
            "https://github.com@evil.example/t.git",
            origin
        ));
        assert!(!may_contact("https://github.com/odoo-ps/tools.git", None));
        assert!(!may_contact("/home/me/tools", Some("/home/me/repo")));
        assert!(!may_contact("ext::sh -c id", origin));
    }

    #[test]
    fn latest_tag_prefers_highest_semver() {
        let out = "\
aaa\trefs/tags/v1.9.0
bbb\trefs/tags/v1.10.0
ccc\trefs/tags/v1.10.0^{}
ddd\trefs/tags/v1.2.5
";
        assert_eq!(latest_tag_from_ls_remote(out).as_deref(), Some("v1.10.0"));
    }

    #[test]
    fn detects_unversioned_lefthook_and_installed_scripts() {
        let tmp = std::env::temp_dir().join(format!("odesk-hooks-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let hooks = tmp.join("hooks");
        fs::create_dir_all(&hooks).unwrap();
        fs::write(tmp.join("lefthook.yml"), "pre-commit:\n  commands: {}\n").unwrap();
        let hook_file = hooks.join("pre-commit");
        fs::write(&hook_file, "#!/bin/sh\nlefthook run pre-commit\n").unwrap();
        fs::set_permissions(&hook_file, fs::Permissions::from_mode(0o755)).unwrap();

        assert_eq!(
            detect_lefthook_config(&tmp).as_deref(),
            Some("lefthook.yml")
        );
        assert_eq!(scan_installed_hooks(&hooks), (false, true));

        let _ = fs::remove_dir_all(&tmp);
    }
}
