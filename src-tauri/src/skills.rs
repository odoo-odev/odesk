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

/// The skills repository odev always installs from (odev-plugin-ai's `SKILLS_REPO`).
const BUILTIN_REPO: &str = "odoo-ps/ps-ai-skills";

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
    /// The branch odev installs it from (`[skills] branch` or `branches`), empty for the default.
    branch: String,
    /// The branch its clone is on.
    current: String,
    /// Every branch of its remote, as last fetched.
    branches: Vec<String>,
    /// Whether its branch can be chosen: always the PS one, an extra one only with an odev
    /// plugin that reads `[skills] branches` (it would go back to its default branch otherwise).
    branch_choice: bool,
}

/// A skill the user put in an agent's own skills folder, not one odev installed there.
#[derive(Serialize, Debug, PartialEq)]
pub struct LocalSkill {
    name: String,
    description: String,
    dir: String,
    /// The agents whose skills folder holds it.
    agents: Vec<String>,
}

#[derive(Serialize)]
pub struct SkillList {
    repos: Vec<Repo>,
    skills: Vec<Skill>,
    local: Vec<LocalSkill>,
}

/// Each agent's own skills folder, under the home folder, as odev-plugin-ai's `SKILL_TARGETS`.
const AGENT_SKILL_DIRS: &[(&str, &str)] = &[
    (".claude/skills", "Claude"),
    (".copilot/skills", "Copilot"),
    (".config/opencode/skills", "OpenCode"),
    (".gemini/antigravity-cli/skills", "Antigravity"),
    (".gemini/antigravity/skills", "Antigravity"),
];

/// What odev puts in a skill it copied (Antigravity does not follow links), to know it as its own.
const MANAGED_MARKER: &str = ".odev-skill-source";

/// The skills of the agents' own folders under `home`, but those odev installed: a link into
/// one of `managed` (odev's clones and worktrees) or a copy carrying its marker.
fn local_skills_in(home: &Path, managed: &[PathBuf]) -> Vec<LocalSkill> {
    let mut out: Vec<LocalSkill> = Vec::new();
    for (rel, agent) in AGENT_SKILL_DIRS {
        let Ok(entries) = fs::read_dir(home.join(rel)) else {
            continue;
        };
        for e in entries.flatten() {
            let path = e.path();
            let Ok(real) = path.canonicalize() else {
                continue;
            };
            if managed.iter().any(|m| real.starts_with(m)) || path.join(MANAGED_MARKER).exists() {
                continue;
            }
            let Ok(text) = fs::read_to_string(path.join("SKILL.md")) else {
                continue;
            };
            let dir = e.file_name().to_string_lossy().to_string();
            let name = frontmatter(&text, "name").unwrap_or_else(|| dir.clone());
            if let Some(known) = out.iter_mut().find(|s| s.name == name) {
                if !known.agents.iter().any(|a| a == agent) {
                    known.agents.push(agent.to_string());
                }
                continue;
            }
            out.push(LocalSkill {
                description: frontmatter(&text, "description").unwrap_or_default(),
                dir: path.display().to_string(),
                agents: vec![agent.to_string()],
                name,
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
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

/// The repositories odev installs skills from: its built-in one, always, then the extra ones of
/// `[skills] repositories` (as odev-plugin-ai's `extra_skill_repositories`). An empty list
/// means no extra one: bs-ai-skills is not installed unless listed there.
fn repos() -> Vec<String> {
    repos_from(&cfg_get("skills", "repositories").unwrap_or_default())
}

fn repos_from(raw: &str) -> Vec<String> {
    let mut out = vec![BUILTIN_REPO.to_string()];
    for repo in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if !out.iter().any(|r| r == repo) {
            out.push(repo.to_string());
        }
    }
    out
}

/// `[skills] branches`: `organization/name:branch` pairs, for the extra repositories.
fn branches_cfg() -> Vec<(String, String)> {
    parse_branches(&cfg_get("skills", "branches").unwrap_or_default())
}

fn parse_branches(raw: &str) -> Vec<(String, String)> {
    raw.split(',')
        .filter_map(|item| item.split_once(':'))
        .map(|(r, b)| (r.trim().to_string(), b.trim().to_string()))
        .filter(|(r, b)| !r.is_empty() && !b.is_empty())
        .collect()
}

/// The branch odev installs `repo` from, empty for its default one.
fn branch_of(repo: &str) -> String {
    if repo == BUILTIN_REPO {
        return cfg_get("skills", "branch").unwrap_or_default();
    }
    branches_cfg()
        .into_iter()
        .find(|(r, _)| r == repo)
        .map(|(_, b)| b)
        .unwrap_or_default()
}

/// Whether the installed odev plugin reads `[skills] branches`.
fn plugin_reads_branches() -> bool {
    fs::read_to_string(crate::config::home().join(".config/odev/plugins/odev_plugin_ai/config.py"))
        .is_ok_and(|src| src.contains("def branches("))
}

/// The branch `clone` is on and the branches of its remote, from what git already knows.
fn clone_branches(clone: &Path) -> (String, Vec<String>) {
    let current = read_git(clone, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
    let mut branches: Vec<String> = read_git(
        clone,
        &[
            "for-each-ref",
            "--format=%(refname:lstrip=3)",
            "refs/remotes/origin",
        ],
    )
    .unwrap_or_default()
    .lines()
    .map(str::trim)
    .filter(|b| !b.is_empty() && *b != "HEAD")
    .map(str::to_string)
    .collect();
    branches.sort();
    (current.trim().to_string(), branches)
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
        local: vec![],
    };
    let extra_branches = plugin_reads_branches();
    let root = repositories_root();
    let home = dirs::home_dir().unwrap_or_default();
    let managed: Vec<PathBuf> = [root.clone(), crate::workdir::odev_home(&home)]
        .iter()
        .filter_map(|p| p.canonicalize().ok())
        .collect();
    out.local = local_skills_in(&home, &managed);
    for repo in repos() {
        let path = root.join(&repo);
        let (current, branches) = if path.is_dir() {
            clone_branches(&path)
        } else {
            Default::default()
        };
        out.repos.push(Repo {
            branch: branch_of(&repo),
            branch_choice: repo == BUILTIN_REPO || extra_branches,
            repo: repo.clone(),
            cloned: path.is_dir(),
            path: path.display().to_string(),
            current,
            branches,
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

/// Switch the clone of `repo` in place, so existing odev symlinks keep pointing to the same
/// directory, then set the branch odev installs its skills from (`[skills] branch` for the PS
/// one, `branches` for the others). Nothing is saved when the switch fails.
#[tauri::command]
pub async fn set_skills_branch(repo: String, branch: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || set_skills_branch_sync(repo, branch))
        .await
        .map_err(|e| e.to_string())?
}

/// `[skills] branches` with `repo` set to `branch`, or dropped for an empty one.
fn with_branch(raw: &str, repo: &str, branch: &str) -> String {
    let mut pairs: Vec<(String, String)> = parse_branches(raw)
        .into_iter()
        .filter(|(r, _)| r != repo)
        .collect();
    if !branch.is_empty() {
        pairs.push((repo.to_string(), branch.to_string()));
    }
    pairs
        .iter()
        .map(|(r, b)| format!("{r}:{b}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// What the interface recognizes to explain that a switch would lose commits (see `unsent_commits`).
const UNSENT: &str = "skills-unsent-commits";

/// Put `clone` on `branch` as its remote has it, on the default branch for an empty one.
fn switch_clone(clone: &Path, branch: &str) -> Result<(), String> {
    remote_git(clone, &["fetch", "origin"])?;
    let target = if branch.is_empty() {
        read_git(
            clone,
            &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
        )
        .ok()
        .and_then(|s| s.trim().strip_prefix("origin/").map(str::to_string))
        .unwrap_or_else(|| "main".into())
    } else {
        branch.to_string()
    };
    if unsent_commits(clone, &target)? {
        return Err(UNSENT.into());
    }
    let remote_ref = format!("origin/{target}");
    change_git(clone, &["checkout", "-B", &target, &remote_ref, "--"])?;
    Ok(())
}

/// Whether the local `branch` holds commits its remote never had: `checkout -B` would drop them.
/// The fork point leaves out the ones the remote had before its branch was rewritten.
fn unsent_commits(clone: &Path, branch: &str) -> Result<bool, String> {
    let local = format!("refs/heads/{branch}");
    if read_git(clone, &["rev-parse", "--verify", "--quiet", &local]).is_err() {
        return Ok(false);
    }
    let remote = format!("refs/remotes/origin/{branch}");
    let fork =
        read_git(clone, &["merge-base", "--fork-point", &remote, &local]).unwrap_or_default();
    let mut args = vec!["rev-list", "--count", &local, "--not", "--remotes=origin"];
    if !fork.trim().is_empty() {
        args.push(fork.trim());
    }
    Ok(read_git(clone, &args)?.trim() != "0")
}

fn set_skills_branch_sync(repo: String, branch: String) -> Result<String, String> {
    let clean = branch.trim().to_string();
    if !valid_branch(&clean) {
        return Err(format!("Invalid branch name: {clean}"));
    }
    if !repos().contains(&repo) {
        return Err(format!("Unknown skills repository: {repo}"));
    }
    let clone = repositories_root().join(&repo);
    if clone.is_dir() {
        switch_clone(&clone, &clean)?;
    }
    if repo == BUILTIN_REPO {
        set_odev_cfg("skills".into(), "branch".into(), clean.clone())?;
    } else {
        let raw = cfg_get("skills", "branches").unwrap_or_default();
        set_odev_cfg(
            "skills".into(),
            "branches".into(),
            with_branch(&raw, &repo, &clean),
        )?;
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
    use super::{repos_from, BUILTIN_REPO};

    #[test]
    fn builtin_repository_first_then_the_extra_ones() {
        assert_eq!(repos_from(""), vec![BUILTIN_REPO]);
        assert_eq!(
            repos_from(" odoo-ps/bs-ai-skills , odoo-ps/ps-ai-skills,odoo-ps/bs-ai-skills"),
            vec![BUILTIN_REPO, "odoo-ps/bs-ai-skills"]
        );
    }

    #[test]
    fn a_switch_never_drops_unsent_commits() {
        use super::{switch_clone, unsent_commits, UNSENT};
        use std::{fs, path::Path, process::Command};
        let tmp = std::env::temp_dir().join(format!("odesk-skills-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let (origin, clone) = (tmp.join("origin"), tmp.join("clone"));
        fs::create_dir_all(&origin).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let id = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
            let mut cmd = Command::new("git");
            let out = cmd.current_dir(dir).args(id).args(args).output().unwrap();
            assert!(out.status.success(), "git {args:?}");
        };
        let commit =
            |dir: &Path, msg: &str| git(dir, &["commit", "-q", "--allow-empty", "-m", msg]);
        git(&origin, &["init", "-q", "-b", "main"]);
        commit(&origin, "one");
        git(&origin, &["branch", "imp/x"]);
        git(&tmp, &["clone", "-q", "origin", "clone"]);
        assert!(!unsent_commits(&clone, "imp/x").unwrap());
        git(&clone, &["checkout", "-q", "imp/x"]);
        assert!(!unsent_commits(&clone, "imp/x").unwrap());

        // Rewritten on the remote: what the clone had came from there, nothing to lose.
        git(&origin, &["checkout", "-q", "imp/x"]);
        commit(&origin, "two");
        git(&clone, &["pull", "-q"]);
        git(&origin, &["reset", "-q", "--hard", "main"]);
        commit(&origin, "two, rewritten");
        git(&clone, &["fetch", "-q"]);
        assert!(!unsent_commits(&clone, "imp/x").unwrap());

        commit(&clone, "mine");
        assert!(unsent_commits(&clone, "imp/x").unwrap());
        assert_eq!(switch_clone(&clone, "imp/x"), Err(UNSENT.to_string()));
        let _ = fs::remove_dir_all(&tmp);
    }

    use super::frontmatter;
    use super::{parse_branches, with_branch};

    #[test]
    fn branches_of_the_extra_repositories() {
        assert_eq!(
            parse_branches(" a/b:beta, bad ,c/d: ,e/f:wip"),
            vec![("a/b".into(), "beta".into()), ("e/f".into(), "wip".into())]
        );
        assert_eq!(
            with_branch("a/b:beta,e/f:wip", "a/b", "main2"),
            "e/f:wip,a/b:main2"
        );
        assert_eq!(with_branch("a/b:beta,e/f:wip", "a/b", ""), "e/f:wip");
        assert_eq!(with_branch("", "a/b", "x"), "a/b:x");
    }
    use super::{local_skills_in, LocalSkill, MANAGED_MARKER};
    use std::fs;

    #[test]
    fn local_skills_are_the_users_own() {
        let root = std::env::temp_dir().join(format!("odesk-local-skills-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (home, repos) = (root.join("home"), root.join("repos"));
        let skill = |dir: &std::path::Path, text: &str| {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("SKILL.md"), text).unwrap();
        };
        skill(
            &repos.join("ps-ai-skills/skills/odev"),
            "---\nname: odev\n---\n",
        );
        let claude = home.join(".claude/skills");
        fs::create_dir_all(&claude).unwrap();
        std::os::unix::fs::symlink(repos.join("ps-ai-skills/skills/odev"), claude.join("odev"))
            .unwrap();
        skill(
            &claude.join("mine"),
            "---\nname: mine\ndescription: My own\n---\n",
        );
        fs::create_dir_all(claude.join("notes")).unwrap();
        skill(&home.join(".copilot/skills/mine"), "---\nname: mine\n---\n");
        let copied = home.join(".gemini/antigravity-cli/skills/odev");
        skill(&copied, "---\nname: odev\n---\n");
        fs::write(copied.join(MANAGED_MARKER), "1").unwrap();

        let found = local_skills_in(&home, &[repos.canonicalize().unwrap()]);
        assert_eq!(
            found,
            vec![LocalSkill {
                name: "mine".into(),
                description: "My own".into(),
                dir: claude.join("mine").display().to_string(),
                agents: vec!["Claude".into(), "Copilot".into()],
            }]
        );
        let _ = fs::remove_dir_all(&root);
    }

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
