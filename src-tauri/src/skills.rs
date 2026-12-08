//! Skills of the repositories odev syncs, and pull requests proposing changes to them.
//!
//! Repositories come from `[skills] repositories` in odev.cfg when set, otherwise the two
//! PS/BS repositories. They are read from odev's own clones under `[paths] repositories`;
//! a pull request is prepared in a throwaway git worktree, so the clone odev force-pulls
//! is never touched.

use crate::config::{cfg_get, set_odev_cfg};
use crate::git::{change_git, gh_cli, read_git, remote_git};
use chrono::Local;
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

const DEFAULT_REPOS: &[&str] = &["odoo-ps/ps-ai-skills", "odoo-ps/bs-ai-skills"];

#[derive(Serialize)]
pub struct Skill {
    name: String,
    dir: String,
    description: String,
    repo: String,
    path: String,
    enabled: bool,
}

#[derive(Serialize)]
pub struct Repo {
    repo: String,
    cloned: bool,
    path: String,
}

#[derive(Serialize)]
pub struct SkillList {
    repos: Vec<Repo>,
    skills: Vec<Skill>,
    branch: String,
}

pub(crate) fn repositories_root() -> PathBuf {
    cfg_get("paths", "repositories")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            dirs::home_dir()
                .unwrap_or_default()
                .join("odoo")
                .join("repositories")
        })
}

fn repos() -> Vec<String> {
    cfg_get("skills", "repositories")
        .map(|v| {
            v.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .filter(|v: &Vec<String>| !v.is_empty())
        .unwrap_or_else(|| DEFAULT_REPOS.iter().map(|s| s.to_string()).collect())
}

fn disabled() -> Vec<String> {
    cfg_get("skills", "disabled")
        .map(|v| {
            v.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// A top-level value of the YAML front matter. Besides `key: value`, it reads the value on
/// the indented lines after `key:` (plain or quoted, or a `>` / `|` block), joined with spaces.
fn frontmatter(text: &str, key: &str) -> Option<String> {
    let body = text.strip_prefix("---")?;
    let end = body.find("\n---")?;
    let mut lines = body[..end].lines().skip_while(|l| {
        l.starts_with([' ', '\t']) || l.split_once(':').is_none_or(|(k, _)| k.trim_end() != key)
    });
    let (_, first) = lines.next()?.split_once(':')?;
    let first = first.trim();
    let mut parts: Vec<&str> = Vec::new();
    if !matches!(first, "" | ">" | "|" | ">-" | "|-" | ">+" | "|+") {
        parts.push(first);
    }
    if parts.is_empty() {
        parts.extend(
            lines
                .take_while(|l| l.trim().is_empty() || l.starts_with([' ', '\t']))
                .map(str::trim)
                .filter(|l| !l.is_empty()),
        );
    }
    let value = parts.join(" ");
    let value = value.trim();
    let unquoted = [('"', '"'), ('\'', '\'')]
        .iter()
        .find_map(|&(a, b)| value.strip_prefix(a)?.strip_suffix(b))
        .unwrap_or(value);
    (!unquoted.is_empty()).then(|| unquoted.to_string())
}

fn collect_skills_in(dir: &Path, label: &str, off: &[String]) -> Vec<Skill> {
    let scan_dir = if dir.join("skills").is_dir() {
        dir.join("skills")
    } else {
        dir.to_path_buf()
    };
    let Ok(entries) = fs::read_dir(scan_dir) else {
        return vec![];
    };
    let mut skills: Vec<Skill> = entries
        .flatten()
        .filter_map(|e| {
            let file = e.path().join("SKILL.md");
            let text = fs::read_to_string(&file).ok()?;
            let dir = e.file_name().to_string_lossy().to_string();
            let name = frontmatter(&text, "name").unwrap_or_else(|| dir.clone());
            Some(Skill {
                enabled: !off.contains(&name) && !off.contains(&dir),
                description: frontmatter(&text, "description").unwrap_or_default(),
                path: file.display().to_string(),
                repo: label.to_string(),
                name,
                dir,
            })
        })
        .collect();
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills
}

#[tauri::command]
pub fn list_skills() -> SkillList {
    let off = disabled();
    let mut out = SkillList {
        repos: vec![],
        skills: vec![],
        branch: cfg_get("skills", "branch").unwrap_or_default(),
    };
    let root = repositories_root();
    for repo in repos() {
        let path = root.join(&repo);
        out.repos.push(Repo {
            repo: repo.clone(),
            cloned: path.is_dir(),
            path: path.display().to_string(),
        });
        out.skills.extend(collect_skills_in(&path, &repo, &off));
    }
    out
}

/// Add or remove a skill from `[skills] disabled`, which odev reads on its next sync.
#[tauri::command]
pub fn set_skill_enabled(name: String, enabled: bool) -> Result<(), String> {
    let mut off = disabled();
    off.retain(|s| s != &name);
    if !enabled {
        off.push(name);
    }
    set_odev_cfg("skills".into(), "disabled".into(), off.join(","))
}

fn valid_branch(name: &str) -> bool {
    name.is_empty()
        || (!name.starts_with('-')
            && !name.contains("..")
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/')))
}

/// Set `[skills] branch` in `odev.cfg` and switch the local `ps-ai-skills` clone in place so
/// existing odev symlinks keep pointing to the same directory.
#[tauri::command]
pub async fn set_skills_branch(branch: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || set_skills_branch_sync(branch))
        .await
        .map_err(|e| e.to_string())?
}

fn set_skills_branch_sync(branch: String) -> Result<String, String> {
    let clean = branch.trim().to_string();
    if !valid_branch(&clean) {
        return Err(format!("Invalid branch name: {clean}"));
    }
    set_odev_cfg("skills".into(), "branch".into(), clean.clone())?;
    let clone = repositories_root().join(DEFAULT_REPOS[0]);
    if clone.is_dir() {
        remote_git(&clone, &["fetch", "origin"])?;
        let target = if clean.is_empty() {
            read_git(
                &clone,
                &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
            )
            .ok()
            .and_then(|s| s.strip_prefix("origin/").map(str::to_string))
            .unwrap_or_else(|| "main".into())
        } else {
            clean.clone()
        };
        let remote_ref = format!("origin/{target}");
        change_git(&clone, &["checkout", "-B", &target, &remote_ref, "--"])?;
    }
    Ok(clean)
}

#[tauri::command]
pub fn read_skill(path: String) -> Result<String, String> {
    // Canonical paths: `<root>/../..` would pass a plain prefix check.
    let root = repositories_root()
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let file = Path::new(&path).canonicalize().map_err(|e| e.to_string())?;
    if !file.starts_with(&root) {
        return Err("path outside the odev repositories".into());
    }
    fs::read_to_string(file).map_err(|e| e.to_string())
}

/// A new, empty folder of the temporary directory for a worktree, only the user's: created
/// in one step, so a folder someone else prepared under the same name is never used.
fn private_dir(name: &str) -> Result<PathBuf, String> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = std::env::temp_dir().join(name);
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(dir)
}

/// Commit `content` as the new `skills/<dir>/SKILL.md` of `repo` on a new branch and open
/// a draft pull request with `gh`. Returns the pull request URL.
#[tauri::command]
pub async fn propose_skill_pr(
    repo: String,
    dir: String,
    content: String,
    title: String,
    body: String,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        propose_skill_pr_sync(&repo, &dir, &content, &title, &body)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn propose_skill_pr_sync(
    repo: &str,
    dir: &str,
    content: &str,
    title: &str,
    body: &str,
) -> Result<String, String> {
    if !repos().iter().any(|r| r == repo) {
        return Err(format!("{repo} is not a configured skills repository"));
    }
    if dir.contains('/') || dir.contains("..") || title.trim().is_empty() {
        return Err("invalid skill or title".into());
    }
    let clone = repositories_root().join(repo);
    remote_git(&clone, &["fetch", "origin"])?;
    let base = read_git(&clone, &["rev-parse", "--abbrev-ref", "origin/HEAD"])
        .unwrap_or_else(|_| "origin/main".into());
    let base_branch = base.trim_start_matches("origin/").to_string();
    let branch = format!("odesk/{dir}-{}", Local::now().format("%Y%m%d-%H%M%S"));
    let worktree = private_dir(&branch.replace('/', "-"))?;
    let wt = worktree.display().to_string();
    let subject = format!("[IMP] {dir}: {title}");

    let result =
        remote_git(&clone, &["worktree", "add", "-b", &branch, &wt, &base]).and_then(|_| {
            let file = worktree.join("skills").join(dir).join("SKILL.md");
            fs::create_dir_all(file.parent().unwrap_or(&worktree)).map_err(|e| e.to_string())?;
            fs::write(&file, content).map_err(|e| e.to_string())?;
            change_git(&worktree, &["add", "-A"])?;
            change_git(&worktree, &["commit", "-m", &subject])?;
            remote_git(&worktree, &["push", "-u", "origin", &branch])?;
            gh_cli(
                &worktree,
                &[
                    "pr",
                    "create",
                    "--draft",
                    "--repo",
                    repo,
                    "--base",
                    &base_branch,
                    "--head",
                    &branch,
                    "--title",
                    &subject,
                    "--body",
                    body,
                ],
            )
        });
    let _ = remote_git(&clone, &["worktree", "remove", "--force", &wt]);
    let _ = fs::remove_dir_all(&worktree);
    if result.is_err() {
        let _ = change_git(&clone, &["branch", "-D", &branch]);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::frontmatter;

    #[test]
    fn reads_front_matter_values() {
        let one = "---\nname: a\ndescription: \"One line.\"\n---\nbody";
        assert_eq!(frontmatter(one, "name").as_deref(), Some("a"));
        assert_eq!(
            frontmatter(one, "description").as_deref(),
            Some("One line.")
        );
        let folded = "---\nname: b\ndescription:\n    \"Two\n    lines.\"\nother: x\n---\n";
        assert_eq!(
            frontmatter(folded, "description").as_deref(),
            Some("Two lines.")
        );
        assert_eq!(frontmatter(folded, "other").as_deref(), Some("x"));
        let block = "---\ndescription: >\n  Folded\n  text\n---\n";
        assert_eq!(
            frontmatter(block, "description").as_deref(),
            Some("Folded text")
        );
        assert_eq!(frontmatter(block, "name"), None);
        assert_eq!(frontmatter("no front matter", "name"), None);
    }
}
