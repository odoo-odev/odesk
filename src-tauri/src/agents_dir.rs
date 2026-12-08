//! Git-backed `~/.agents/` workspace: file tree, external references from `AGENTS.md`,
//! editing, and per-file git commit history.

use crate::config::{home, sync_agents_md_default};
use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

const AGENTS_DIR_NAME: &str = ".agents";
const MAX_FILE_BYTES: u64 = 512 * 1024;
const MAX_WALK_DEPTH: usize = 6;
const MAX_REF_DIR_FILES: usize = 50;
/// How far references are followed from `AGENTS.md`.
const MAX_REF_DEPTH: usize = 3;

const SKIPPED_ENTRIES: &[&str] = &[
    ".git",
    ".gitignore",
    "skills",
    ".skill-lock.json",
    ".DS_Store",
];

const DEFAULT_GITIGNORE: &str = "# Managed by skills CLI\nskills/\n.skill-lock.json\n.DS_Store\n";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AgentsEntry {
    /// Relative path inside `~/.agents/` (e.g. `"AGENTS.md"`, `"rules/odoo.md"`)
    /// or `~/...` for an external file/folder referenced from `AGENTS.md`.
    pub path: String,
    pub name: String,
    /// `"file"` or `"dir"`.
    pub kind: String,
    pub depth: usize,
    /// `true` when inside `~/.agents/` (tracked by git).
    pub in_repo: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentsTree {
    pub repo_ready: bool,
    pub entries: Vec<AgentsEntry>,
    pub referenced: Vec<AgentsEntry>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AgentsCommit {
    pub hash: String,
    pub short: String,
    pub date: String,
    pub message: String,
}

fn run_git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("git failed: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let msg = if err.is_empty() {
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        } else {
            err
        };
        Err(if msg.is_empty() {
            format!("git exited with {}", out.status)
        } else {
            msg
        })
    }
}

fn has_git_identity(dir: &Path) -> bool {
    let name = run_git(dir, &["config", "user.name"])
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    let email = run_git(dir, &["config", "user.email"])
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    name && email
}

fn git_commit_staged(dir: &Path, message: &str) -> Result<(), String> {
    let staged = run_git(dir, &["diff", "--cached", "--name-only"])?;
    if staged.trim().is_empty() {
        return Ok(());
    }
    let mut args: Vec<&str> = Vec::new();
    if !has_git_identity(dir) {
        args.extend(["-c", "user.name=Odesk", "-c", "user.email=odesk@local"]);
    }
    args.extend(["commit", "-q", "-m", message]);
    run_git(dir, &args).map(|_| ())
}

/// Ensure `~/.agents/` exists and is initialized as a local git repository.
pub(crate) fn ensure_repo_in(agents_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(agents_dir).map_err(|e| e.to_string())?;
    if !agents_dir.join(".git").exists() {
        run_git(agents_dir, &["init", "-q"])?;
        let ignore = agents_dir.join(".gitignore");
        if !ignore.exists() {
            let _ = fs::write(&ignore, DEFAULT_GITIGNORE);
        }
        run_git(agents_dir, &["add", "-A"])?;
        git_commit_staged(agents_dir, "Initial commit")?;
    }
    Ok(())
}

fn validate_rel_path(rel: &str) -> Result<PathBuf, String> {
    let trimmed = rel.trim();
    if trimmed.is_empty() || trimmed.starts_with('/') || trimmed.contains('\\') {
        return Err("invalid path".into());
    }
    let path = Path::new(trimmed);
    let mut parts: Vec<&str> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Normal(os) => {
                let s = os
                    .to_str()
                    .ok_or_else(|| "invalid UTF-8 path".to_string())?;
                parts.push(s);
            }
            _ => return Err("invalid path".into()),
        }
    }
    if parts.is_empty() {
        return Err("invalid path".into());
    }
    if SKIPPED_ENTRIES.contains(&parts[0]) {
        return Err("path is managed externally".into());
    }
    Ok(parts.iter().collect())
}

fn is_skipped_name(name: &str) -> bool {
    SKIPPED_ENTRIES.contains(&name)
}

fn is_readable_text_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return false;
    }
    fs::read(path)
        .map(|bytes| !bytes.contains(&0) && std::str::from_utf8(&bytes).is_ok())
        .unwrap_or(false)
}

fn walk_dir_entries(
    root: &Path,
    dir: &Path,
    depth: usize,
    out: &mut Vec<AgentsEntry>,
) -> std::io::Result<()> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    let mut items: Vec<(bool, String, PathBuf)> = Vec::new();
    for entry in fs::read_dir(dir)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_skipped_name(&name) {
            continue;
        }
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let is_dir = ft.is_dir();
        if !is_dir && !ft.is_file() && !ft.is_symlink() {
            continue;
        }
        items.push((is_dir, name, path));
    }
    items.sort_by(|a, b| {
        let a_main = depth == 0 && !a.0 && a.1 == "AGENTS.md";
        let b_main = depth == 0 && !b.0 && b.1 == "AGENTS.md";
        b_main
            .cmp(&a_main)
            .then_with(|| b.0.cmp(&a.0))
            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
    });
    for (is_dir, name, path) in items {
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if is_dir {
            out.push(AgentsEntry {
                path: rel_str,
                name,
                kind: "dir".into(),
                depth,
                in_repo: true,
            });
            let _ = walk_dir_entries(root, &path, depth + 1, out);
        } else {
            out.push(AgentsEntry {
                path: rel_str,
                name,
                kind: "file".into(),
                depth,
                in_repo: true,
            });
        }
    }
    Ok(())
}

/// Extract the explicit `~/...` paths named in an instruction file.
pub(crate) fn extract_tilde_tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for raw in text.split_whitespace() {
        let cleaned = raw.trim_matches(|c: char| {
            matches!(
                c,
                '`' | '"' | '\'' | '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | ':' | '.'
            )
        });
        if !cleaned.starts_with("~/") || cleaned.len() <= 2 || cleaned.contains("..") {
            continue;
        }
        let trimmed = cleaned.trim_end_matches('/');
        if trimmed.len() <= 2 {
            continue;
        }
        if seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn collect_referenced_entries(
    base_home: &Path,
    agents_dir: &Path,
    agents_md_text: &str,
) -> Vec<AgentsEntry> {
    let Ok(home_canon) = fs::canonicalize(base_home) else {
        return Vec::new();
    };
    let mut scan = RefScan {
        base_home,
        home_canon,
        agents_canon: fs::canonicalize(agents_dir).ok(),
        seen: HashSet::new(),
        out: Vec::new(),
    };
    scan.walk(agents_md_text, 0);
    scan.out
}

/// The files `AGENTS.md` names, then the files those name, and so on: a rule file often
/// points to more specific ones (`ODOO.md` to its tests and PR template).
struct RefScan<'a> {
    base_home: &'a Path,
    home_canon: PathBuf,
    agents_canon: Option<PathBuf>,
    seen: HashSet<PathBuf>,
    out: Vec<AgentsEntry>,
}

impl RefScan<'_> {
    /// The canonical path of `token`, once, when it is in the home and outside `~/.agents/`.
    fn resolve(&mut self, token: &str) -> Option<PathBuf> {
        let canon = fs::canonicalize(self.base_home.join(&token[2..])).ok()?;
        let outside_agents = !self
            .agents_canon
            .as_ref()
            .is_some_and(|a| canon.starts_with(a));
        (canon.starts_with(&self.home_canon) && outside_agents && self.seen.insert(canon.clone()))
            .then_some(canon)
    }

    fn walk(&mut self, text: &str, depth: usize) {
        for token in extract_tilde_tokens(text) {
            let Some(canon) = self.resolve(&token) else {
                continue;
            };
            let name = canon
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| token.clone());
            let is_file = canon.is_file() && is_readable_text_file(&canon);
            if !is_file && !canon.is_dir() {
                continue;
            }
            self.out.push(AgentsEntry {
                path: token,
                name,
                kind: if is_file { "file" } else { "dir" }.into(),
                depth,
                in_repo: false,
            });
            if !is_file {
                collect_referenced_dir_files(&self.home_canon, &canon, depth + 1, &mut self.out);
            } else if depth < MAX_REF_DEPTH {
                self.walk(&fs::read_to_string(&canon).unwrap_or_default(), depth + 1);
            }
        }
    }
}

fn collect_referenced_dir_files(
    home_canon: &Path,
    dir: &Path,
    depth: usize,
    out: &mut Vec<AgentsEntry>,
) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            let p = e.path();
            let canon = fs::canonicalize(&p).ok()?;
            if !canon.starts_with(home_canon) || !is_readable_text_file(&canon) {
                return None;
            }
            Some((name, canon))
        })
        .collect();
    files.sort_by_key(|a| a.0.to_lowercase());
    for (name, canon) in files.into_iter().take(MAX_REF_DIR_FILES) {
        let Ok(rel) = canon.strip_prefix(home_canon) else {
            continue;
        };
        out.push(AgentsEntry {
            path: format!("~/{}", rel.to_string_lossy().replace('\\', "/")),
            name,
            kind: "file".into(),
            depth,
            in_repo: false,
        });
    }
}

fn allowed_external_files(base_home: &Path, agents_dir: &Path) -> HashSet<PathBuf> {
    let md = fs::read_to_string(agents_dir.join("AGENTS.md")).unwrap_or_default();
    let entries = collect_referenced_entries(base_home, agents_dir, &md);
    entries
        .into_iter()
        .filter(|e| e.kind == "file")
        .filter_map(|e| {
            let rel = e.path.strip_prefix("~/")?;
            fs::canonicalize(base_home.join(rel)).ok()
        })
        .collect()
}

fn resolve_path_in(base_home: &Path, raw_path: &str) -> Result<(PathBuf, bool), String> {
    let agents_dir = base_home.join(AGENTS_DIR_NAME);
    if let Some(rel) = raw_path.strip_prefix("~/") {
        if rel.is_empty() || rel.contains("..") {
            return Err("invalid external path".into());
        }
        let target = fs::canonicalize(base_home.join(rel))
            .map_err(|_| "referenced file not found".to_string())?;
        let allowed = allowed_external_files(base_home, &agents_dir);
        if !allowed.contains(&target) {
            return Err("file is not referenced by AGENTS.md".into());
        }
        Ok((target, false))
    } else {
        let rel = validate_rel_path(raw_path)?;
        Ok((agents_dir.join(rel), true))
    }
}

fn list_agents_files_in(base_home: &Path) -> Result<AgentsTree, String> {
    let agents_dir = base_home.join(AGENTS_DIR_NAME);
    let repo_ready = ensure_repo_in(&agents_dir).is_ok();
    let mut entries = Vec::new();
    let _ = walk_dir_entries(&agents_dir, &agents_dir, 0, &mut entries);
    let md_text = fs::read_to_string(agents_dir.join("AGENTS.md")).unwrap_or_default();
    let referenced = collect_referenced_entries(base_home, &agents_dir, &md_text);
    Ok(AgentsTree {
        repo_ready,
        entries,
        referenced,
    })
}

fn read_agents_file_in(base_home: &Path, raw_path: &str) -> Result<String, String> {
    let (target, in_repo) = resolve_path_in(base_home, raw_path)?;
    if !target.exists() {
        if in_repo && raw_path == "AGENTS.md" {
            return Ok(fs::read_to_string(base_home.join(".claude/CLAUDE.md")).unwrap_or_default());
        }
        return Err("file not found".into());
    }
    let meta = fs::metadata(&target).map_err(|e| e.to_string())?;
    if meta.len() > MAX_FILE_BYTES {
        return Err("file too large to edit".into());
    }
    fs::read_to_string(&target).map_err(|e| e.to_string())
}

pub(crate) fn save_agents_file_in(
    base_home: &Path,
    raw_path: &str,
    content: &str,
) -> Result<(), String> {
    let agents_dir = base_home.join(AGENTS_DIR_NAME);
    let (target, in_repo) = resolve_path_in(base_home, raw_path)?;
    if in_repo {
        ensure_repo_in(&agents_dir)?;
        let existed = target.exists();
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(&target, content).map_err(|e| e.to_string())?;
        let rel = validate_rel_path(raw_path)?;
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        run_git(&agents_dir, &["add", "--", &rel_str])?;
        let verb = if existed { "Update" } else { "Add" };
        git_commit_staged(&agents_dir, &format!("{verb} {rel_str}"))?;
    } else {
        fs::write(&target, content).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn create_agents_file_in(base_home: &Path, raw_path: &str, content: &str) -> Result<(), String> {
    if raw_path.starts_with("~/") {
        return Err("new files can only be created inside ~/.agents/".into());
    }
    let agents_dir = base_home.join(AGENTS_DIR_NAME);
    let rel = validate_rel_path(raw_path)?;
    let target = agents_dir.join(&rel);
    if target.exists() {
        return Err("file already exists".into());
    }
    ensure_repo_in(&agents_dir)?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(&target, content).map_err(|e| e.to_string())?;
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    run_git(&agents_dir, &["add", "--", &rel_str])?;
    git_commit_staged(&agents_dir, &format!("Add {rel_str}"))?;
    Ok(())
}

fn prune_empty_parents(stop_at: &Path, start: Option<&Path>) {
    let mut cur = start;
    while let Some(dir) = cur {
        if dir == stop_at || !dir.starts_with(stop_at) {
            break;
        }
        let is_empty = fs::read_dir(dir)
            .map(|mut d| d.next().is_none())
            .unwrap_or(false);
        if !is_empty {
            break;
        }
        if fs::remove_dir(dir).is_err() {
            break;
        }
        cur = dir.parent();
    }
}

fn delete_agents_file_in(base_home: &Path, raw_path: &str) -> Result<(), String> {
    if raw_path.starts_with("~/") {
        return Err("external files cannot be deleted here".into());
    }
    let rel = validate_rel_path(raw_path)?;
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    if rel_str == "AGENTS.md" {
        return Err("AGENTS.md cannot be deleted".into());
    }
    let agents_dir = base_home.join(AGENTS_DIR_NAME);
    let target = agents_dir.join(&rel);
    if !target.is_file() {
        return Err("file not found".into());
    }
    ensure_repo_in(&agents_dir)?;
    fs::remove_file(&target).map_err(|e| e.to_string())?;
    prune_empty_parents(&agents_dir, target.parent());
    run_git(&agents_dir, &["add", "-A", "--", &rel_str])?;
    git_commit_staged(&agents_dir, &format!("Remove {rel_str}"))?;
    Ok(())
}

fn file_history_in(base_home: &Path, raw_path: &str) -> Result<Vec<AgentsCommit>, String> {
    if raw_path.starts_with("~/") {
        return Ok(Vec::new());
    }
    let rel = validate_rel_path(raw_path)?;
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    let agents_dir = base_home.join(AGENTS_DIR_NAME);
    if !agents_dir.join(".git").exists() {
        return Ok(Vec::new());
    }
    let out = match run_git(
        &agents_dir,
        &[
            "log",
            "-n",
            "50",
            "--format=%H%x1f%h%x1f%ad%x1f%s",
            "--date=format:%d/%m/%Y %H:%M",
            "--",
            &rel_str,
        ],
    ) {
        Ok(s) => s,
        Err(_) => return Ok(Vec::new()),
    };
    let commits = out
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(4, '\x1f');
            Some(AgentsCommit {
                hash: parts.next()?.to_string(),
                short: parts.next()?.to_string(),
                date: parts.next()?.to_string(),
                message: parts.next()?.to_string(),
            })
        })
        .collect();
    Ok(commits)
}

fn read_file_version_in(base_home: &Path, raw_path: &str, hash: &str) -> Result<String, String> {
    if raw_path.starts_with("~/") {
        return Err("external files have no git history here".into());
    }
    if hash.len() < 7 || hash.len() > 40 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("invalid commit hash".into());
    }
    let rel = validate_rel_path(raw_path)?;
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    let agents_dir = base_home.join(AGENTS_DIR_NAME);
    run_git(&agents_dir, &["show", &format!("{hash}:{rel_str}")])
}

#[tauri::command]
pub async fn list_agents_files() -> Result<AgentsTree, String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<AgentsTree, String> {
        sync_agents_md_default();
        list_agents_files_in(&home())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn read_agents_file(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<String, String> {
        sync_agents_md_default();
        read_agents_file_in(&home(), &path)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn save_agents_file(path: String, content: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let base_home = home();
        save_agents_file_in(&base_home, &path, &content)?;
        if path == "AGENTS.md" {
            sync_agents_md_default();
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn create_agents_file(path: String, content: Option<String>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        create_agents_file_in(&home(), &path, content.as_deref().unwrap_or(""))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn delete_agents_file(path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        delete_agents_file_in(&home(), &path)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn agents_file_history(path: String) -> Result<Vec<AgentsCommit>, String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<Vec<AgentsCommit>, String> {
        file_history_in(&home(), &path)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn read_agents_file_version(path: String, hash: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<String, String> {
        read_file_version_in(&home(), &path, &hash)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn temp_home(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("odev-desk-agents-dir-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn initializes_git_repo_and_tracks_file_history() {
        let home = temp_home("git-history");
        save_agents_file_in(&home, "AGENTS.md", "# v1\n").unwrap();
        save_agents_file_in(&home, "AGENTS.md", "# v2\n").unwrap();

        assert!(home.join(".agents/.git").is_dir());
        let hist = file_history_in(&home, "AGENTS.md").unwrap();
        assert_eq!(hist.len(), 2);
        assert_eq!(hist[0].message, "Update AGENTS.md");
        assert_eq!(hist[1].message, "Add AGENTS.md");

        let old = read_file_version_in(&home, "AGENTS.md", &hist[1].hash).unwrap();
        assert_eq!(old, "# v1\n");

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn lists_nested_files_and_skips_skills_and_git() {
        let home = temp_home("tree");
        let agents = home.join(".agents");
        fs::create_dir_all(agents.join("rules")).unwrap();
        fs::create_dir_all(agents.join("skills/demo")).unwrap();
        fs::write(agents.join("AGENTS.md"), "# Main\n").unwrap();
        fs::write(agents.join("rules/odoo.md"), "# Odoo\n").unwrap();
        fs::write(agents.join("skills/demo/SKILL.md"), "# Skill\n").unwrap();

        let tree = list_agents_files_in(&home).unwrap();
        assert!(tree.repo_ready);
        let paths: Vec<&str> = tree.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, vec!["AGENTS.md", "rules", "rules/odoo.md"]);

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn creates_and_deletes_files_and_protects_agents_md() {
        let home = temp_home("crud");
        save_agents_file_in(&home, "AGENTS.md", "# Root\n").unwrap();
        create_agents_file_in(&home, "notes/todo.md", "- item\n").unwrap();
        assert_eq!(
            read_agents_file_in(&home, "notes/todo.md").unwrap(),
            "- item\n"
        );
        assert!(delete_agents_file_in(&home, "AGENTS.md").is_err());

        delete_agents_file_in(&home, "notes/todo.md").unwrap();
        assert!(!home.join(".agents/notes/todo.md").exists());
        assert!(!home.join(".agents/notes").exists());

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn discovers_and_edits_external_referenced_files_only() {
        let home = temp_home("refs");
        fs::create_dir_all(home.join(".claude")).unwrap();
        fs::write(
            home.join(".claude/ODOO.md"),
            "# Odoo rules\nRead `~/.claude/ODOO-TESTS.md` for tests.\n",
        )
        .unwrap();
        fs::write(home.join(".claude/ODOO-TESTS.md"), "# Tests\n").unwrap();
        fs::write(home.join(".claude/SECRET.md"), "nope\n").unwrap();
        save_agents_file_in(
            &home,
            "AGENTS.md",
            "Read `~/.claude/ODOO.md` when working on Odoo.\n",
        )
        .unwrap();

        let tree = list_agents_files_in(&home).unwrap();
        assert_eq!(tree.referenced.len(), 2);
        assert_eq!(tree.referenced[0].path, "~/.claude/ODOO.md");
        assert!(!tree.referenced[0].in_repo);
        assert_eq!(tree.referenced[1].path, "~/.claude/ODOO-TESTS.md");
        assert_eq!(tree.referenced[1].depth, 1);

        assert_eq!(
            read_agents_file_in(&home, "~/.claude/ODOO-TESTS.md").unwrap(),
            "# Tests\n"
        );
        save_agents_file_in(&home, "~/.claude/ODOO.md", "# Updated\n").unwrap();
        assert_eq!(
            fs::read_to_string(home.join(".claude/ODOO.md")).unwrap(),
            "# Updated\n"
        );
        assert!(read_agents_file_in(&home, "~/.claude/SECRET.md").is_err());
        assert!(read_agents_file_in(&home, "../.claude/SECRET.md").is_err());

        let _ = fs::remove_dir_all(&home);
    }
}
