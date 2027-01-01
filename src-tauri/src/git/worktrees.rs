//! Worktrees of a repository (`git worktree list`), with the brief state of each and,
//! for a conversation, which of them it worked in.

use super::cleanup::{self, Cleanup};
use super::exec::{git, Opts};
use super::{checked_dir, info, usage};
use crate::agents;
use crate::sessions::{session_dirs, session_path};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Worktree {
    pub(super) path: String,
    /// `None` when detached.
    pub(super) branch: Option<String>,
    /// Short sha, `""` on an unborn branch.
    head: String,
    /// The main working tree (first one listed).
    main: bool,
    locked: bool,
    /// Its folder is gone: `git worktree prune` would remove it.
    prunable: bool,
    changes: u32,
    ahead: u32,
    behind: u32,
    /// The conversation worked in it (always true for the main one).
    used: bool,
    /// The conversation (or the given path) is in it now.
    current: bool,
    /// What the cleanup would do with it, `None` when it never offers it.
    pub(super) cleanup: Option<Cleanup>,
}

#[derive(Serialize, Debug)]
pub struct ConvWorktrees {
    /// Main working tree of the conversation's repository, `None` outside git.
    root: Option<String>,
    worktrees: Vec<Worktree>,
}

/// One record of `git worktree list --porcelain -z`.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Listed {
    pub(super) path: String,
    /// Full sha, `None` on an unborn branch or a bare repository.
    pub(super) head: Option<String>,
    pub(super) branch: Option<String>,
    pub(super) bare: bool,
    pub(super) locked: bool,
    pub(super) prunable: bool,
}

impl Listed {
    fn attribute(&mut self, field: &str) {
        let (key, value) = field.split_once(' ').unwrap_or((field, ""));
        match key {
            "worktree" => self.path = value.to_string(),
            // All zeros on an unborn branch.
            "HEAD" => self.head = value.bytes().any(|b| b != b'0').then(|| value.to_string()),
            "branch" => {
                self.branch = Some(value.strip_prefix("refs/heads/").unwrap_or(value).into())
            }
            "bare" => self.bare = true,
            "locked" => self.locked = true,
            "prunable" => self.prunable = true,
            // "detached": no branch, already `None`.
            _ => {}
        }
    }
}

/// Parse `git worktree list --porcelain -z`: NUL-terminated attributes, each record
/// ended by an empty one. Bare entries are kept (to know the main one) but marked.
pub(super) fn parse_list(raw: &[u8]) -> Vec<Listed> {
    let text = String::from_utf8_lossy(raw);
    let mut records = Vec::new();
    let mut current: Option<Listed> = None;
    for field in text.split('\0') {
        if field.is_empty() {
            records.extend(current.take());
            continue;
        }
        current.get_or_insert_with(Listed::default).attribute(field);
    }
    records.extend(current);
    records.retain(|r| !r.path.is_empty());
    records
}

/// `git worktree list --porcelain` without `-z`, read as with it.
fn nul_separated(mut raw: Vec<u8>) -> Vec<u8> {
    for b in &mut raw {
        if *b == b'\n' {
            *b = 0;
        }
    }
    raw
}

pub(super) fn list(dir: &Path) -> Result<Vec<Listed>, String> {
    let mut out = git(
        dir,
        &["worktree", "list", "--porcelain", "-z"],
        &Opts::read(),
    );
    // `-z` came with git 2.36, and Ubuntu 22.04 has 2.34: without it, the same fields end in a
    // newline instead of a NUL, a blank line between worktrees.
    if !out.ok() && out.error().contains("unknown switch") {
        out = git(dir, &["worktree", "list", "--porcelain"], &Opts::read());
        out.stdout = nul_separated(out.stdout);
    }
    if !out.ok() {
        return Err(out.error());
    }
    let mut listed = parse_list(&out.stdout);
    // git runs in the jail, which shows only this repository: a worktree in a folder beside
    // it looks gone there. Odesk sees the real folders.
    for l in &mut listed {
        l.prunable = l.prunable && !Path::new(&l.path).exists();
    }
    match listed.is_empty() {
        true => Err(format!("Not in a git repository: {}", dir.display())),
        false => Ok(listed),
    }
}

/// Index of the deepest worktree containing `dir` (worktrees may be nested in the main
/// one, like Claude Code's `.claude/worktrees/agent-…`).
fn containing(listed: &[Listed], dir: Option<&str>) -> Option<usize> {
    let dir = Path::new(dir?);
    listed
        .iter()
        .enumerate()
        .filter(|(_, l)| dir.starts_with(&l.path))
        .max_by_key(|(_, l)| l.path.len())
        .map(|(i, _)| i)
}

/// The folder of git's own data that the `.git` file of a linked worktree names.
fn git_dir_of(worktree: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(worktree.join(".git")).ok()?;
    let dir = worktree.join(text.strip_prefix("gitdir:")?.trim());
    dir.canonicalize().ok()
}

/// The linked worktree holding `path`, of a repository one of `dirs` is in. An agent can write in
/// git's own data, so its list is not enough: the folder of `dirs` must be in that list too, and
/// the worktree must name the repository back. Any folder could pass for a worktree otherwise.
pub(super) fn holding(path: &str, dirs: &[String]) -> Option<String> {
    dirs.iter().find_map(|dir| {
        let listed = list(checked_dir(dir).ok()?).ok()?;
        let real = Path::new(dir).canonicalize().ok()?;
        containing(&listed, Some(dir)).or_else(|| containing(&listed, real.to_str()))?;
        let found = &listed[containing(&listed, Some(path)).filter(|&i| i > 0)?];
        let main = Path::new(&listed[0].path);
        let common = if listed[0].bare {
            main.to_path_buf()
        } else {
            main.join(".git")
        };
        let own = common.canonicalize().ok()?.join("worktrees");
        let named = git_dir_of(Path::new(&found.path))?;
        (named.parent() == Some(own.as_path())).then(|| found.path.clone())
    })
}

/// The non-bare worktrees with their state, `used[i]` telling whether the i-th listed
/// one was used (main always is), `current` the index of the current one, sorted: current, then used, then the rest; main first among equals.
fn build(listed: &[Listed], used: &[bool], current: Option<usize>) -> Vec<Worktree> {
    let paths: Vec<String> = listed
        .iter()
        .filter(|l| !l.bare)
        .map(|l| l.path.clone())
        .collect();
    let briefs = info::collect(paths);
    let root = Path::new(&listed[0].path);
    let mut items: Vec<Worktree> = listed
        .iter()
        .enumerate()
        .filter(|(_, l)| !l.bare)
        .map(|(i, l)| {
            let brief = briefs.get(&l.path).cloned().flatten();
            let changes = brief.as_ref().map(|b| b.changes);
            Worktree {
                path: l.path.clone(),
                branch: l.branch.clone(),
                head: l
                    .head
                    .as_deref()
                    .map(|h| h.chars().take(7).collect())
                    .unwrap_or_default(),
                main: i == 0,
                locked: l.locked,
                prunable: l.prunable,
                changes: changes.unwrap_or(0),
                ahead: brief.as_ref().map_or(0, |b| b.ahead),
                behind: brief.as_ref().map_or(0, |b| b.behind),
                used: i == 0 || used.get(i).copied().unwrap_or(false),
                current: current == Some(i),
                cleanup: cleanup::verdict(root, l, i == 0, current == Some(i), changes),
            }
        })
        .collect();
    sort(&mut items);
    items
}

fn sort(items: &mut [Worktree]) {
    items.sort_by_key(|w| (!w.current, !w.used, !w.main));
}

/// Worktrees of the repository containing `path`.
pub(super) fn of_path(path: &str) -> Result<Vec<Worktree>, String> {
    let listed = list(checked_dir(path)?)?;
    let current = containing(&listed, Some(path));
    Ok(build(&listed, &[], current))
}

/// Worktrees of the repository of a conversation: the one of its first working
/// directory, or of its last one when the first is not (or no longer) in a repository.
/// For another agent's conversation, its jsonl transcript (Antigravity, Copilot) is
/// scanned the same way as Claude Code's, and the last non-prunable worktree mentioned
/// becomes the current one.
pub(super) fn of_conversation(id: &str) -> Result<ConvWorktrees, String> {
    let (file, cwd, last_cwd, from_claude) = match session_path(id) {
        Ok(file) => {
            let (cwd, last_cwd) = session_dirs(&file);
            (Some(file), cwd, last_cwd, true)
        }
        Err(e) => match agents::find(id) {
            Some(s) => (
                agents::session_log(&s.agent, &s.id),
                s.cwd,
                s.last_cwd,
                false,
            ),
            None => return Err(e),
        },
    };
    let listed = [&cwd, &last_cwd]
        .into_iter()
        .flatten()
        .filter(|d| Path::new(d).is_dir())
        .find_map(|d| list(Path::new(d)).ok());
    let Some(listed) = listed else {
        return Ok(ConvWorktrees {
            root: None,
            worktrees: Vec::new(),
        });
    };
    let root = listed[0].path.clone();
    let mut current = containing(&listed, last_cwd.as_deref());
    let used = match &file {
        Some(file) => {
            let needles: Vec<usage::Needle> = listed
                .iter()
                .map(|l| usage::Needle::new(&l.path, &root))
                .collect();
            if from_claude {
                usage::scan(file, &needles)
            } else {
                let (hits, last) = usage::scan_last(file, &needles);
                if let Some(i) = last.filter(|&i| !listed[i].prunable) {
                    current = Some(i);
                }
                hits
            }
        }
        None => (0..listed.len()).map(|i| Some(i) == current).collect(),
    };
    Ok(ConvWorktrees {
        root: Some(root),
        worktrees: build(&listed, &used, current),
    })
}

/// Active worktree path of another agent's conversation, read from its transcript when
/// its repository has extra worktrees.
pub(super) fn agent_cwd(s: &crate::sessions::Session) -> Option<String> {
    let file = agents::session_log(&s.agent, &s.id)?;
    let listed = [&s.cwd, &s.last_cwd]
        .into_iter()
        .flatten()
        .filter(|d| Path::new(d).is_dir())
        .find_map(|d| list(Path::new(d)).ok())?;
    if listed.len() <= 1 {
        return s.last_cwd.clone();
    }
    let root = &listed[0].path;
    let needles: Vec<usage::Needle> = listed
        .iter()
        .map(|l| usage::Needle::new(&l.path, root))
        .collect();
    let (_, last) = usage::scan_last(&file, &needles);
    last.filter(|&i| !listed[i].prunable)
        .map(|i| listed[i].path.clone())
        .or_else(|| s.last_cwd.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(path: &str) -> Listed {
        Listed {
            path: path.into(),
            ..Listed::default()
        }
    }

    #[test]
    fn parses_worktree_list_of_an_old_git() {
        let raw = "worktree /r/odoo\nHEAD 0123456789abcdef0123456789abcdef01234567\n\
                   branch refs/heads/master\n\n\
                   worktree /w/new\nHEAD 89abcdef0123456789abcdef0123456789abcdef\n\
                   branch refs/heads/new\nlocked\n\n";
        let parsed = parse_list(&nul_separated(raw.as_bytes().to_vec()));
        let paths: Vec<&str> = parsed.iter().map(|l| l.path.as_str()).collect();
        assert_eq!(paths, ["/r/odoo", "/w/new"]);
        assert_eq!(parsed[1], parse_list(b"worktree /w/new\0HEAD 89abcdef0123456789abcdef0123456789abcdef\0branch refs/heads/new\0locked\0\0")[0]);
    }

    #[test]
    fn parses_worktree_list() {
        let raw = "worktree /r/odoo\0HEAD 0123456789abcdef0123456789abcdef01234567\0\
                   branch refs/heads/master\0\0\
                   worktree /w/odoo 17.0\0HEAD 89abcdef0123456789abcdef0123456789abcdef\0\
                   detached\0locked odev: in use\0\0\
                   worktree /w/gone\0HEAD fedcba9876543210fedcba9876543210fedcba98\0\
                   branch refs/heads/feat/x\0prunable gitdir file points to non-existent location\0\0\
                   worktree /w/locked\0HEAD 0000000000000000000000000000000000000000\0\
                   branch refs/heads/new\0locked\0\0";
        let parsed = parse_list(raw.as_bytes());
        assert_eq!(
            parsed,
            vec![
                Listed {
                    head: Some("0123456789abcdef0123456789abcdef01234567".into()),
                    branch: Some("master".into()),
                    ..listed("/r/odoo")
                },
                Listed {
                    head: Some("89abcdef0123456789abcdef0123456789abcdef".into()),
                    locked: true,
                    ..listed("/w/odoo 17.0")
                },
                Listed {
                    head: Some("fedcba9876543210fedcba9876543210fedcba98".into()),
                    branch: Some("feat/x".into()),
                    prunable: true,
                    ..listed("/w/gone")
                },
                Listed {
                    branch: Some("new".into()),
                    locked: true,
                    ..listed("/w/locked")
                },
            ]
        );
    }

    #[test]
    fn parses_bare_and_unterminated() {
        let parsed = parse_list(b"worktree /r/bare.git\0bare\0\0worktree /w/a\0HEAD abc\0detached");
        assert_eq!(
            parsed,
            vec![
                Listed {
                    bare: true,
                    ..listed("/r/bare.git")
                },
                Listed {
                    head: Some("abc".into()),
                    ..listed("/w/a")
                },
            ]
        );
        assert!(parse_list(b"").is_empty());
        assert!(parse_list(b"\0\0garbage\0\0").is_empty());
    }

    #[test]
    fn finds_the_deepest_containing_worktree() {
        let all = [
            listed("/r"),
            listed("/r/.claude/worktrees/agent-a"),
            listed("/r-wt"),
        ];
        let at = |d| containing(&all, Some(d));
        assert_eq!(at("/r"), Some(0));
        assert_eq!(at("/r/src"), Some(0));
        assert_eq!(at("/r/.claude/worktrees/agent-a/backend"), Some(1));
        assert_eq!(at("/r/.claude/worktrees/agent-ab"), Some(0));
        assert_eq!(at("/r-wt"), Some(2));
        assert_eq!(at("/elsewhere"), None);
        assert_eq!(containing(&all, None), None);
    }

    #[test]
    fn sorts_current_used_main() {
        let wt = |path: &str, main, used, current| Worktree {
            path: path.into(),
            branch: None,
            head: String::new(),
            main,
            locked: false,
            prunable: false,
            changes: 0,
            ahead: 0,
            behind: 0,
            used,
            current,
            cleanup: None,
        };
        let mut items = vec![
            wt("/main", true, true, false),
            wt("/a", false, false, false),
            wt("/b", false, true, false),
            wt("/c", false, true, true),
            wt("/d", false, false, false),
        ];
        sort(&mut items);
        let order: Vec<&str> = items.iter().map(|w| w.path.as_str()).collect();
        assert_eq!(order, ["/c", "/main", "/b", "/a", "/d"]);
    }

    #[test]
    fn only_a_real_worktree_of_the_repository_holds_a_file() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        let tmp = std::env::temp_dir().join(format!("odesk-holding-{}", now.as_nanos()));
        std::fs::create_dir_all(tmp.join("repo")).unwrap();
        let tmp = tmp.canonicalize().unwrap();
        let run = |args: &[&str]| {
            std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(["-c", "core.hooksPath=/dev/null"])
                .args(args)
                .current_dir(tmp.join("repo"))
                .output()
                .is_ok_and(|o| o.status.success())
        };
        assert!(run(&["init", "-q"]));
        assert!(run(&["commit", "-q", "--allow-empty", "-m", "x"]));
        assert!(run(&["worktree", "add", "-q", "../wt"]));
        assert!(run(&["worktree", "add", "-q", "../forged"]));
        let at = |p: &str| tmp.join(p).to_string_lossy().into_owned();
        let dirs = [at("repo")];
        assert_eq!(holding(&at("wt/a.py"), &dirs), Some(at("wt")));
        assert_eq!(holding(&at("other/a.py"), &dirs), None);
        // Listed by git, but the folder says nothing of it.
        std::fs::create_dir_all(tmp.join("private")).unwrap();
        let entry = tmp.join("repo/.git/worktrees/forged/gitdir");
        std::fs::write(entry, at("private/.git")).unwrap();
        assert_eq!(holding(&at("private/a.pdf"), &dirs), None);
        // A folder that claims to be of a repository which does not know it.
        std::fs::create_dir_all(tmp.join("claims")).unwrap();
        let claim = format!("gitdir: {}", at("repo/.git"));
        std::fs::write(tmp.join("claims/.git"), claim).unwrap();
        assert_eq!(holding(&at("wt/a.py"), &[at("claims")]), None);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn worktrees_of_this_repo() {
        let here = env!("CARGO_MANIFEST_DIR");
        let Ok(items) = of_path(here) else { return };
        assert!(items.iter().any(|w| w.main && w.used));
        assert_eq!(items.iter().filter(|w| w.current).count(), 1);
        assert!(items[0].current);
        assert!(of_path("/nonexistent/odev-desk").is_err());
    }
}
