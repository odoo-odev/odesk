//! Which worktrees a conversation touched, found by a plain text search of its session
//! file (the raw jsonl: records' `cwd`, tool inputs and outputs). A worktree counts as
//! used when one of these appears, followed by a character that cannot continue a file
//! name (so `/r/wt` does not match `/r/wt2`):
//! - its absolute path, which also covers every record whose `cwd` is inside it;
//! - its path relative to the main working tree when it lies inside it and has a `/`
//!   (`.claude/worktrees/agent-…`), not preceded by a file-name character;
//! - `/<its folder name>` after `worktree add` in the same shell command, as written
//!   by `git worktree add ../name` or `git worktree add -b x ../name`.
//!
//! Paths are searched as they are written in JSON, so a path holding a quote, a
//! backslash or a control character is only found through the last two rules.
//!
//! Results are cached per file with the mtime and size they match; when the file grows
//! with the same worktrees to look for, only the appended lines are read.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::UNIX_EPOCH;

const ADD: &str = "worktree add";
/// Bytes after `worktree add` searched for the new worktree's path.
const ADD_WINDOW: usize = 512;
const CACHE_MAX: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Needle {
    /// The main working tree: always used, never searched.
    always: bool,
    abs: String,
    rel: Option<String>,
    /// `/<folder name>`.
    added: Option<String>,
}

impl Needle {
    pub(super) fn new(path: &str, root: &str) -> Self {
        let rel = path
            .strip_prefix(root)
            .and_then(|r| r.strip_prefix('/'))
            .filter(|r| r.contains('/'))
            .map(str::to_string);
        let added = Path::new(path)
            .file_name()
            .map(|n| format!("/{}", n.to_string_lossy()));
        Needle {
            always: path == root,
            abs: path.to_string(),
            rel,
            added,
        }
    }

    fn found_in(&self, line: &str) -> bool {
        self.always
            || find(line, &self.abs, false)
            || self.rel.as_deref().is_some_and(|r| find(line, r, true))
            || self.added.as_deref().is_some_and(|a| after_add(line, a))
    }
}

fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') || b >= 0x80
}

/// Nothing after `end` continues the file name; a single dot (end of a sentence) does
/// not count.
fn ends_name(text: &[u8], end: usize) -> bool {
    match text.get(end) {
        Some(b'.') => !text.get(end + 1).is_some_and(|&b| is_name_byte(b)),
        Some(&b) => !is_name_byte(b),
        None => true,
    }
}

/// `needle` in `text` as a whole path: ending a file name, and when `own_start`
/// also starting one.
fn find(text: &str, needle: &str, own_start: bool) -> bool {
    let bytes = text.as_bytes();
    text.match_indices(needle).any(|(i, _)| {
        let starts = !own_start || i == 0 || !is_name_byte(bytes[i - 1]);
        starts && ends_name(bytes, i + needle.len())
    })
}

/// The shell command following `worktree add`: up to a newline (`\n` in JSON), the end
/// of the JSON string, a command separator, or [`ADD_WINDOW`] bytes.
fn command_after(text: &str) -> &str {
    let mut end = text.len().min(ADD_WINDOW);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let text = &text[..end];
    let bytes = text.as_bytes();
    let quote = (0..bytes.len()).find(|&i| bytes[i] == b'"' && (i == 0 || bytes[i - 1] != b'\\'));
    let stop = ["\\n", "&&", "||", ";", "|"]
        .iter()
        .filter_map(|s| text.find(s))
        .chain(quote)
        .min()
        .unwrap_or(text.len());
    &text[..stop]
}

fn after_add(line: &str, added: &str) -> bool {
    line.match_indices(ADD)
        .any(|(i, _)| find(command_after(&line[i + ADD.len()..]), added, false))
}

#[derive(Clone)]
struct Usage {
    needles: Vec<Needle>,
    mtime: u64,
    size: u64,
    /// End of the last complete line read.
    offset: u64,
    hits: Vec<bool>,
}

static CACHE: LazyLock<Mutex<HashMap<PathBuf, Usage>>> = LazyLock::new(Default::default);

fn cache() -> std::sync::MutexGuard<'static, HashMap<PathBuf, Usage>> {
    CACHE.lock().unwrap_or_else(|e| e.into_inner())
}

fn stamp(path: &Path) -> (u64, u64) {
    let Ok(meta) = fs::metadata(path) else {
        return (0, 0);
    };
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    (mtime, meta.len())
}

/// Search the complete lines after `usage.offset`, stopping once everything is found.
fn scan_from(path: &Path, usage: &mut Usage) {
    let Ok(mut f) = File::open(path) else { return };
    if f.seek(SeekFrom::Start(usage.offset)).is_err() {
        return;
    }
    let mut reader = BufReader::with_capacity(256 * 1024, f);
    let mut buf = Vec::new();
    while usage.hits.iter().any(|h| !h) {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) if buf.last() != Some(&b'\n') => break,
            Ok(n) => {
                usage.offset += n as u64;
                let line = String::from_utf8_lossy(&buf);
                for (hit, needle) in usage.hits.iter_mut().zip(&usage.needles) {
                    *hit = *hit || needle.found_in(&line);
                }
            }
        }
    }
}

/// For each needle, whether the session file at `path` mentions it.
pub(super) fn scan(path: &Path, needles: &[Needle]) -> Vec<bool> {
    let (mtime, size) = stamp(path);
    let cached = cache().get(path).cloned();
    let mut usage = match cached {
        Some(u) if u.needles == needles && u.mtime == mtime && u.size == size => return u.hits,
        Some(u) if u.needles == needles && u.size <= size => u,
        _ => Usage {
            needles: needles.to_vec(),
            mtime,
            size,
            offset: 0,
            hits: needles.iter().map(|n| n.always).collect(),
        },
    };
    scan_from(path, &mut usage);
    (usage.mtime, usage.size) = (mtime, size);
    let hits = usage.hits.clone();
    let mut cache = cache();
    if cache.len() >= CACHE_MAX {
        cache.clear();
    }
    cache.insert(path.to_path_buf(), usage);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const ROOT: &str = "/home/u/repo";

    fn used(path: &str, line: &str) -> bool {
        Needle::new(path, ROOT).found_in(line)
    }

    #[test]
    fn builds_needles() {
        let n = Needle::new("/home/u/repo/.claude/worktrees/agent-a1", ROOT);
        assert_eq!(n.rel.as_deref(), Some(".claude/worktrees/agent-a1"));
        assert_eq!(n.added.as_deref(), Some("/agent-a1"));
        assert!(!n.always);
        assert_eq!(Needle::new("/home/u/repo/wt", ROOT).rel, None);
        assert_eq!(Needle::new("/home/u/repo-wt/x/y", ROOT).rel, None);
        assert!(Needle::new(ROOT, ROOT).always);
    }

    #[test]
    fn matches_absolute_paths_as_whole_names() {
        let wt = "/home/u/repo-wt";
        assert!(used(wt, r#"{"cwd":"/home/u/repo-wt"}"#));
        assert!(used(wt, r#"{"cwd":"/home/u/repo-wt/backend"}"#));
        assert!(used(wt, r#"cd /home/u/repo-wt && ls"#));
        assert!(used(wt, "Done in /home/u/repo-wt."));
        assert!(!used(wt, r#"{"cwd":"/home/u/repo-wt2"}"#));
        assert!(!used(wt, r#"{"cwd":"/home/u/repo-wt.old"}"#));
        assert!(!used(wt, r#"{"cwd":"/home/u/repo"}"#));
    }

    #[test]
    fn matches_paths_relative_to_the_main_tree() {
        let wt = "/home/u/repo/.claude/worktrees/agent-a1";
        assert!(used(wt, r#""worktreePath":".claude/worktrees/agent-a1""#));
        assert!(used(wt, "cd ./.claude/worktrees/agent-a1/src"));
        assert!(!used(wt, ".claude/worktrees/agent-a12"));
        assert!(!used(wt, "x.claude/worktrees/agent-a1"));
    }

    #[test]
    fn matches_worktree_add() {
        let wt = "/home/u/repo-feat";
        let cmd = |c: &str| format!(r#"{{"input":{{"command":"{c}"}}}}"#);
        assert!(used(wt, &cmd("git worktree add ../repo-feat -b feat")));
        assert!(used(
            wt,
            &cmd("git worktree add -b feat ../repo-feat origin/main")
        ));
        assert!(used(
            wt,
            &cmd("cd x && git -C r worktree add ../repo-feat && cd ..")
        ));
        assert!(!used(wt, &cmd("git worktree add ../repo-feat2")));
        assert!(!used(
            wt,
            &cmd("git worktree add ../other && ls ../repo-feat")
        ));
        assert!(!used(
            wt,
            &cmd("git worktree add ../other\\nls ../repo-feat")
        ));
        assert!(!used(
            wt,
            r#"{"a":"git worktree add ../other","b":"/repo-feat"}"#
        ));
        assert!(!used(wt, "ls ../repo-feat"));
    }

    #[test]
    fn command_window_handles_utf8_and_escapes() {
        let long = format!("{}é/x", "a".repeat(ADD_WINDOW - 1));
        assert_eq!(command_after(&long).len(), ADD_WINDOW - 1);
        assert_eq!(command_after(r#" \"../a b\" x"y"#), r#" \"../a b\" x"#);
    }

    #[test]
    fn scans_and_caches_a_file() {
        let path =
            std::env::temp_dir().join(format!("odev-desk-usage-{}.jsonl", std::process::id()));
        let needles = vec![
            Needle::new(ROOT, ROOT),
            Needle::new("/home/u/repo/.claude/worktrees/agent-a1", ROOT),
            Needle::new("/home/u/repo-feat", ROOT),
        ];
        fs::write(
            &path,
            "{\"cwd\":\"/home/u/repo/.claude/worktrees/agent-a1\"}\n",
        )
        .unwrap();
        assert_eq!(scan(&path, &needles), [true, true, false]);
        assert_eq!(scan(&path, &needles), [true, true, false]);
        let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(b"{\"command\":\"git worktree add ../repo-feat\"}\n")
            .unwrap();
        drop(f);
        assert_eq!(scan(&path, &needles), [true, true, true]);
        assert_eq!(scan(&path, &needles[2..]), [true]);
        let _ = fs::remove_file(&path);
    }
}
