//! Index of the Claude Code sessions stored in `~/.claude/projects/*/*.jsonl`.
//!
//! Each file is read once and its summary cached with the size it had: when a session
//! grows, only the appended lines are read. Every line is scanned for the title records
//! (`custom-title`, `ai-title`, `last-prompt`) but only the head is fully parsed, where
//! the working directory and the first prompt are. The working directory of the last
//! record (`last_cwd`) is taken from every line without parsing it, see [`record_cwd`], and so
//! is the git branch Claude Code worked on (`git_branch`).

use crate::agents;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

const HEAD_BYTES: u64 = 96 * 1024;
const TITLE_MAX: usize = 200;

#[derive(Serialize, Clone)]
pub struct Session {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) ai_title: Option<String>,
    pub(crate) custom_title: Option<String>,
    pub(crate) cwd: Option<String>,
    /// `cwd` of the last record having one: where the conversation is now (after a
    /// `cd`, or in one of Claude Code's worktrees).
    pub(crate) last_cwd: Option<String>,
    /// Git branch of the last record naming one: the branch the conversation worked on, which
    /// its folder may have left since. `None` outside a repository or on a detached HEAD.
    pub(crate) git_branch: Option<String>,
    pub(crate) project: String,
    pub(crate) mtime: u64,
    pub(crate) size: u64,
    /// CLI the conversation belongs to: `claude`, `copilot` or `agy`.
    pub(crate) agent: String,
    /// When the conversation opens with `/clear`: the time of that command. Claude Code
    /// then went on in a new session file, and the terminal of the cleared one is this one's.
    pub(crate) cleared_at: Option<String>,
    /// Resolved profile id from `~/.config/odev-desk/profiles.json`, if any root matches.
    pub(crate) profile: Option<String>,
}

#[derive(Serialize)]
pub struct Page {
    items: Vec<Session>,
    total: usize,
}

pub(crate) struct SessionFile {
    pub(crate) path: PathBuf,
    pub(crate) mtime: u64,
    pub(crate) size: u64,
}

pub(crate) fn projects_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_default()
        .join(".claude")
        .join("projects")
}

pub(crate) fn scan() -> Vec<SessionFile> {
    let mut files = Vec::new();
    let Ok(projects) = fs::read_dir(projects_dir()) else {
        return files;
    };
    for project in projects.flatten() {
        let Ok(entries) = fs::read_dir(project.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            files.extend(session_file(path));
        }
    }
    files.sort_by_key(|f| std::cmp::Reverse(f.mtime));
    files
}

fn session_file(path: PathBuf) -> Option<SessionFile> {
    let meta = fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() == 0 {
        return None;
    }
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Some(SessionFile {
        path,
        mtime,
        size: meta.len(),
    })
}

/// File of the session `id`, in whichever project it lives.
pub(crate) fn session_path(id: &str) -> Result<PathBuf, String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("invalid conversation id".into());
    }
    fs::read_dir(projects_dir())
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|p| p.path().join(format!("{id}.jsonl")))
        .find(|p| p.is_file())
        .ok_or_else(|| "conversation not found".into())
}

/// Title of the session stored at `path`, as shown in the list.
pub(crate) fn session_title(path: &Path) -> String {
    let Some(file) = session_file(path.to_path_buf()) else {
        return "(untitled)".into();
    };
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    summarize(&file, guard.get_or_insert_with(HashMap::new)).title
}

/// First and last working directories of the session stored at `path`.
pub(crate) fn session_dirs(path: &Path) -> (Option<String>, Option<String>) {
    let Some(file) = session_file(path.to_path_buf()) else {
        return (None, None);
    };
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let session = summarize(&file, guard.get_or_insert_with(HashMap::new));
    (session.cwd, session.last_cwd)
}

/// Top-level `cwd` of a jsonl record, without parsing the whole line. Claude Code writes
/// it after `message` and `toolUseResult` (which may hold other `"cwd"` keys) and only
/// flat fields follow it, so its last occurrence is the top-level one. Inside a JSON
/// string a quote is always escaped, so text that merely mentions `"cwd":"` never matches.
pub(crate) fn record_cwd(line: &str) -> Option<String> {
    record_str(line, "\"cwd\":")
}

/// Top-level `gitBranch` of a jsonl record, read as [`record_cwd`] (it is one of the flat
/// fields after `cwd`). Claude Code writes `HEAD` on a detached HEAD: no branch then.
fn record_branch(line: &str) -> Option<String> {
    record_str(line, "\"gitBranch\":").filter(|b| b != "HEAD")
}

/// The string value of the last `key` (`"name":`) of `line`, unescaped; `None` when empty.
fn record_str(line: &str, key: &str) -> Option<String> {
    let start = line.rfind(key)? + key.len();
    let rest = &line[start..];
    if !rest.starts_with('"') {
        return None;
    }
    let mut escaped = false;
    let end = rest[1..]
        .char_indices()
        .find_map(|(i, c)| match (escaped, c) {
            (false, '"') => Some(i + 2),
            (false, '\\') => {
                escaped = true;
                None
            }
            _ => {
                escaped = false;
                None
            }
        })?;
    serde_json::from_str::<String>(&rest[..end])
        .ok()
        .filter(|s| !s.is_empty())
}

/// Text of a user message, skipping meta records and injected tags.
fn user_text(v: &Value) -> Option<String> {
    if v.get("isMeta").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let content = v.get("message")?.get("content")?;
    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|p| p.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(" "),
        _ => return None,
    };
    let text = text.trim();
    if text.is_empty() || text.starts_with('<') {
        return None;
    }
    Some(text.chars().take(120).collect())
}

/// Time of a user record that is the `/clear` command (as Claude Code writes it in the
/// session it starts in its place).
fn opens_with_clear(v: &Value) -> Option<String> {
    let content = v.get("message")?.get("content")?.as_str()?;
    if !content.contains("<command-name>/clear</command-name>") {
        return None;
    }
    non_empty(v, "timestamp")
}

/// What has been gathered from a session file up to `offset` (end of the last
/// complete line read).
#[derive(Clone, Default)]
struct Scan {
    offset: u64,
    cwd: Option<String>,
    last_cwd: Option<String>,
    git_branch: Option<String>,
    first_prompt: Option<String>,
    custom: Option<String>,
    ai_title: Option<String>,
    last_prompt: Option<String>,
    /// The first message typed has been seen (it decides `cleared_at`).
    opened: bool,
    cleared_at: Option<String>,
}

/// Summaries already computed, keyed by file, with the mtime and size they match.
type Cache = HashMap<PathBuf, (u64, u64, Scan)>;
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

fn non_empty(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Read the complete lines after `scan.offset`. A last line still being written
/// (no trailing newline) is left for the next pass.
fn scan_from(path: &Path, scan: &mut Scan) {
    let Ok(mut f) = File::open(path) else { return };
    if f.seek(SeekFrom::Start(scan.offset)).is_err() {
        return;
    }
    let mut reader = BufReader::with_capacity(256 * 1024, f);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) if buf.last() != Some(&b'\n') => break,
            Ok(n) => {
                let in_head = scan.offset < HEAD_BYTES;
                scan.offset += n as u64;
                if let Ok(line) = std::str::from_utf8(&buf) {
                    scan_line(scan, line, in_head);
                }
            }
        }
    }
}

/// Lines worth parsing: the head of the file, and the records naming the conversation.
fn wanted_line(line: &str, in_head: bool) -> bool {
    in_head
        || line.contains("\"custom-title\"")
        || line.contains("\"ai-title\"")
        || line.contains("\"last-prompt\"")
}

fn scan_line(scan: &mut Scan, line: &str, in_head: bool) {
    if let Some(cwd) = record_cwd(line) {
        scan.last_cwd = Some(cwd);
    }
    if line.contains("\"gitBranch\":") {
        scan.git_branch = record_branch(line);
    }
    if !wanted_line(line, in_head) {
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return;
    };
    if in_head && scan.cwd.is_none() {
        scan.cwd = v.get("cwd").and_then(Value::as_str).map(str::to_string);
    }
    scan_record(scan, &v, in_head);
}

fn scan_record(scan: &mut Scan, v: &Value, in_head: bool) {
    // Last record of each kind wins; an empty custom title resets it.
    match v.get("type").and_then(Value::as_str) {
        Some("custom-title") => scan.custom = non_empty(v, "customTitle"),
        Some("ai-title") => {
            if let Some(t) = non_empty(v, "aiTitle") {
                scan.ai_title = Some(t);
            }
        }
        Some("last-prompt") => {
            if let Some(t) = non_empty(v, "lastPrompt") {
                scan.last_prompt = Some(t);
            }
        }
        Some("user") if in_head => scan_opening(scan, v),
        _ => {}
    }
}

fn scan_opening(scan: &mut Scan, v: &Value) {
    if !scan.opened && v.get("isMeta").and_then(Value::as_bool) != Some(true) {
        scan.opened = true;
        scan.cleared_at = opens_with_clear(v);
    }
    if scan.first_prompt.is_none() {
        scan.first_prompt = user_text(v);
    }
}

fn summarize(file: &SessionFile, cache: &mut Cache) -> Session {
    let scan = match cache.get(&file.path) {
        Some((mtime, size, scan)) if *mtime == file.mtime && *size == file.size => scan.clone(),
        cached => {
            // Appended to since last time: only read the new lines.
            let mut scan = match cached {
                Some((_, size, scan)) if *size < file.size => scan.clone(),
                _ => Scan::default(),
            };
            scan_from(&file.path, &mut scan);
            cache.insert(file.path.clone(), (file.mtime, file.size, scan.clone()));
            scan
        }
    };

    let id = file
        .path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    let project = file
        .path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    let title = scan
        .custom
        .clone()
        .or(scan.ai_title.clone())
        .or(scan.first_prompt)
        .or(scan.last_prompt.map(|p| p.chars().take(120).collect()))
        .unwrap_or_else(|| "(untitled)".into());

    Session {
        id,
        title,
        ai_title: scan.ai_title,
        custom_title: scan.custom,
        cwd: scan.cwd,
        last_cwd: scan.last_cwd,
        git_branch: scan.git_branch,
        project,
        mtime: file.mtime,
        size: file.size,
        agent: "claude".into(),
        cleared_at: scan.cleared_at,
        profile: None,
    }
}

fn matches(s: &Session, q: &str) -> bool {
    s.title.to_lowercase().contains(q) || s.cwd.as_deref().unwrap_or("").to_lowercase().contains(q)
}

/// A conversation of the merged list: Claude's are summarized only when shown.
enum Entry<'a> {
    Claude(&'a SessionFile),
    Other(Box<Session>),
}

impl Entry<'_> {
    fn mtime(&self) -> u64 {
        match self {
            Entry::Claude(f) => f.mtime,
            Entry::Other(s) => s.mtime,
        }
    }

    fn id(&self) -> &str {
        match self {
            Entry::Claude(f) => f
                .path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default(),
            Entry::Other(s) => &s.id,
        }
    }

    fn session(self, cache: &mut Cache) -> Session {
        match self {
            Entry::Claude(f) => summarize(f, cache),
            Entry::Other(s) => *s,
        }
    }
}

fn attach_profile(mut s: Session, profiles: &[crate::profiles::Profile]) -> Session {
    s.profile = s
        .cwd
        .as_deref()
        .or(s.last_cwd.as_deref())
        .and_then(|cwd| crate::profiles::resolve_profile_in(profiles, cwd))
        .map(|p| p.id);
    s
}

/// One page of the sessions of every agent CLI (Claude Code, Copilot CLI, Antigravity
/// CLI), most recently used first. With a query, titles and working directories are
/// matched case-insensitively; with `under`, only the sessions working in that folder or
/// below it are listed (a project window).
#[tauri::command]
pub async fn list_sessions(
    offset: usize,
    limit: usize,
    query: Option<String>,
    under: Option<String>,
) -> Page {
    tauri::async_runtime::spawn_blocking(move || list_sessions_sync(offset, limit, query, under))
        .await
        .unwrap_or(Page {
            items: vec![],
            total: 0,
        })
}

/// The conversations `ids`, to reopen them at startup: only their own files are read, where a
/// full list would read every conversation. Unknown and deleted ones are left out.
#[tauri::command]
pub async fn sessions_by_id(ids: Vec<String>) -> Vec<Session> {
    tauri::async_runtime::spawn_blocking(move || sessions_by_id_sync(&ids))
        .await
        .unwrap_or_default()
}

fn sessions_by_id_sync(ids: &[String]) -> Vec<Session> {
    let deleted = load_deleted(&deleted_file());
    let wanted: Vec<&String> = ids.iter().filter(|id| !deleted.contains(*id)).collect();
    let files: Vec<SessionFile> = wanted
        .iter()
        .filter_map(|id| session_path(id).ok().and_then(session_file))
        .collect();
    let mut found: Vec<Session> = {
        let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let cache = guard.get_or_insert_with(HashMap::new);
        files.iter().map(|f| summarize(f, cache)).collect()
    };
    if found.len() < wanted.len() {
        let others = agents::sessions().into_iter();
        found.extend(others.filter(|s| wanted.contains(&&s.id)));
    }
    let profiles = crate::profiles::load_profiles();
    found
        .into_iter()
        .map(|s| attach_profile(s, &profiles))
        .collect()
}

/// Where a conversation is now: the folder of its last record (after a `cd`, or in one of
/// Claude Code's worktrees), read from its file rather than from a page of the list that may
/// be older. Git acts there: the panel and the Push button must not follow a stale folder.
#[tauri::command]
pub async fn session_cwd(id: String) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || match session_path(&id) {
        Ok(file) => session_dirs(&file).1,
        Err(_) => {
            crate::agents::find(&id).and_then(|s| crate::git::agent_worktree_cwd(&s).or(s.last_cwd))
        }
    })
    .await
    .ok()
    .flatten()
}

/// Whether `cwd` is the folder `dir` or inside it.
fn is_under(cwd: Option<&str>, dir: &str) -> bool {
    cwd.is_some_and(|c| c == dir || c.strip_prefix(dir).is_some_and(|r| r.starts_with('/')))
}

/// The folders of every conversation, last used first; one may come several times.
pub(crate) fn folders() -> Vec<String> {
    let all = list_sessions_sync(0, usize::MAX, None, None).items;
    all.into_iter().filter_map(|s| s.cwd).collect()
}

fn list_sessions_sync(
    offset: usize,
    limit: usize,
    query: Option<String>,
    under: Option<String>,
) -> Page {
    let files = scan();
    let others = agents::sessions();
    let profiles = crate::profiles::load_profiles();
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let cache = guard.get_or_insert_with(HashMap::new);
    if cache.len() > files.len() {
        let live: std::collections::HashSet<&PathBuf> = files.iter().map(|f| &f.path).collect();
        cache.retain(|p, _| live.contains(p));
    }
    let query = query
        .map(|q| q.trim().to_lowercase())
        .filter(|q| !q.is_empty());
    let under = under
        .map(|u| u.trim_end_matches('/').to_string())
        .filter(|u| !u.is_empty());
    let mut entries: Vec<Entry> = files.iter().map(Entry::Claude).collect();
    entries.extend(
        others
            .into_iter()
            .filter(|s| query.as_deref().is_none_or(|q| matches(s, q)))
            .map(|s| Entry::Other(Box::new(s))),
    );
    let deleted = load_deleted(&deleted_file());
    entries.retain(|e| !deleted.contains(e.id()));
    // Stable: Claude's files keep their order among equal mtimes.
    entries.sort_by_key(|e| std::cmp::Reverse(e.mtime()));
    match (query, under) {
        (None, None) => Page {
            total: entries.len(),
            items: entries
                .into_iter()
                .skip(offset)
                .take(limit)
                .map(|e| attach_profile(e.session(cache), &profiles))
                .collect(),
        },
        (q, dir) => {
            // Claude's sessions are summarized to be matched: their title and folder are inside.
            let hits: Vec<Session> = entries
                .into_iter()
                .map(|e| e.session(cache))
                .filter(|s| s.agent != "claude" || q.as_deref().is_none_or(|q| matches(s, q)))
                .filter(|s| dir.as_deref().is_none_or(|d| is_under(s.cwd.as_deref(), d)))
                .collect();
            let total = hits.len();
            Page {
                items: hits
                    .into_iter()
                    .skip(offset)
                    .take(limit)
                    .map(|s| attach_profile(s, &profiles))
                    .collect(),
                total,
            }
        }
    }
}

/// Record written by Claude Code's `/rename` (`saveCustomTitle`).
#[derive(Serialize)]
struct CustomTitle<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(rename = "customTitle")]
    custom_title: &'a str,
    #[serde(rename = "sessionId")]
    session_id: &'a str,
}

/// Rename a session the way `/rename` does, by appending a `custom-title` record.
/// An empty title brings back the one generated by Claude.
#[tauri::command]
pub async fn rename_session(id: String, title: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let path = match session_path(&id) {
            Ok(path) => path,
            Err(_) if agents::find(&id).is_some() => {
                return Err("Only Claude conversations can be renamed here.".into())
            }
            Err(e) => return Err(e),
        };

        let title: String = title.trim().chars().take(TITLE_MAX).collect();
        let record = CustomTitle {
            kind: "custom-title",
            custom_title: title.trim_end(),
            session_id: &id,
        };
        let mut line = serde_json::to_string(&record).map_err(|e| e.to_string())?;
        line.push('\n');

        let mut f = OpenOptions::new()
            .read(true)
            .append(true)
            .open(&path)
            .map_err(|e| e.to_string())?;
        // Never glue the record to a last line left without its newline.
        let len = f.metadata().map_err(|e| e.to_string())?.len();
        if len > 0 {
            let mut last = [0u8; 1];
            f.seek(SeekFrom::Start(len - 1))
                .map_err(|e| e.to_string())?;
            f.read_exact(&mut last).map_err(|e| e.to_string())?;
            if last[0] != b'\n' {
                line.insert(0, '\n');
            }
        }
        f.write_all(line.as_bytes()).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Conversations deleted from Odesk's list. Their files stay with the agent that wrote them
/// (Antigravity and OpenCode keep theirs in a database of their own): Odesk stops listing them,
/// and a deletion can be undone.
fn deleted_file() -> PathBuf {
    crate::config::desk_dir().join("deleted.json")
}

fn load_deleted(path: &Path) -> BTreeSet<String> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn mark_deleted(path: &Path, id: &str, deleted: bool) -> Result<(), String> {
    let mut ids = load_deleted(path);
    if deleted {
        ids.insert(id.to_string());
    } else {
        ids.remove(id);
    }
    let text = serde_json::to_string_pretty(&ids).map_err(|e| e.to_string())?;
    crate::config::write_atomic(path, &text, None)
}

/// Delete a conversation from the list, whatever its agent: see [`deleted_file`].
#[tauri::command]
pub fn delete_session(id: String) -> Result<(), String> {
    mark_deleted(&deleted_file(), &id, true)
}

/// Undo [`delete_session`].
#[tauri::command]
pub fn restore_session(id: String) -> Result<(), String> {
    mark_deleted(&deleted_file(), &id, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleting_and_restoring_a_conversation() {
        let path = std::env::temp_dir().join(format!("odesk-deleted-{}.json", std::process::id()));
        let _ = fs::remove_file(&path);
        assert!(load_deleted(&path).is_empty());
        mark_deleted(&path, "abc", true).unwrap();
        mark_deleted(&path, "def", true).unwrap();
        mark_deleted(&path, "abc", false).unwrap();
        assert_eq!(load_deleted(&path), BTreeSet::from(["def".to_string()]));
        fs::write(&path, "not json").unwrap();
        assert!(load_deleted(&path).is_empty());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn under_a_folder_means_it_or_below() {
        assert!(is_under(Some("/w/p"), "/w/p"));
        assert!(is_under(Some("/w/p/sub"), "/w/p"));
        assert!(!is_under(Some("/w/p2"), "/w/p"));
        assert!(!is_under(None, "/w/p"));
    }

    #[test]
    fn reads_the_top_level_cwd() {
        let line = r#"{"type":"user","message":{"content":"say \"cwd\":\"/fake\""},"toolUseResult":{"cwd":"/nested"},"cwd":"/home/u/r\\x \"q\"","sessionId":"s"}"#;
        assert_eq!(record_cwd(line).as_deref(), Some(r#"/home/u/r\x "q""#));
        assert_eq!(record_cwd(r#"{"cwd":"/a/b"}"#).as_deref(), Some("/a/b"));
        assert_eq!(record_cwd(r#"{"type":"mode"}"#), None);
        assert_eq!(record_cwd(r#"{"cwd":null}"#), None);
        assert_eq!(record_cwd(r#"{"cwd":""}"#), None);
        assert_eq!(record_cwd(r#"{"cwd":"/unterminated"#), None);
        assert_eq!(
            record_branch(
                r#"{"message":{"content":"\"gitBranch\":\"x\""},"cwd":"/r","gitBranch":"19.0-fix"}"#
            )
            .as_deref(),
            Some("19.0-fix")
        );
        assert_eq!(record_branch(r#"{"gitBranch":"HEAD"}"#), None);
        assert_eq!(record_branch(r#"{"gitBranch":""}"#), None);
    }

    #[test]
    fn follows_the_last_cwd_incrementally() {
        let path = std::env::temp_dir().join(format!("odev-desk-cwd-{}.jsonl", std::process::id()));
        let first = "{\"type\":\"user\",\"message\":{\"content\":\"hello\"},\"cwd\":\"/r\"}\n";
        fs::write(&path, first).unwrap();
        let mut scan = Scan::default();
        scan_from(&path, &mut scan);
        assert_eq!(scan.cwd.as_deref(), Some("/r"));
        assert_eq!(scan.last_cwd.as_deref(), Some("/r"));
        assert_eq!(scan.first_prompt.as_deref(), Some("hello"));

        let more = "{\"type\":\"assistant\",\"cwd\":\"/r/.claude/worktrees/agent-a\"}\n\
                    {\"type\":\"mode\"}\n{\"type\":\"user\",\"cwd\":\"/r/wt\"";
        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(more.as_bytes())
            .unwrap();
        scan_from(&path, &mut scan);
        // The unterminated last line is left for later.
        assert_eq!(
            scan.last_cwd.as_deref(),
            Some("/r/.claude/worktrees/agent-a")
        );
        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"}\n")
            .unwrap();
        scan_from(&path, &mut scan);
        assert_eq!(scan.cwd.as_deref(), Some("/r"));
        assert_eq!(scan.last_cwd.as_deref(), Some("/r/wt"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn sees_a_session_opened_by_clear() {
        let path = std::env::temp_dir().join(format!("odev-desk-clr-{}.jsonl", std::process::id()));
        let caveat = r#"{"type":"user","isMeta":true,"message":{"content":"<local-command-caveat>x</local-command-caveat>"},"timestamp":"2026-12-01T11:24:07.676Z"}"#;
        // One JSONL line: the newline inside the content is escaped, as Claude Code writes it.
        let clear = r#"{"type":"user","message":{"content":"<command-name>/clear</command-name>\n<command-args></command-args>"},"timestamp":"2026-12-01T11:24:07.662Z"}"#;
        let ask = r#"{"type":"user","message":{"content":"hello"},"timestamp":"2026-12-01T11:25:00.000Z"}"#;
        fs::write(&path, format!("{caveat}\n{clear}\n{ask}\n")).unwrap();
        let mut scan = Scan::default();
        scan_from(&path, &mut scan);
        assert_eq!(scan.cleared_at.as_deref(), Some("2026-12-01T11:24:07.662Z"));
        assert_eq!(scan.first_prompt.as_deref(), Some("hello"));

        // A /clear typed later in a conversation does not make it a cleared one.
        fs::write(&path, format!("{ask}\n{clear}\n")).unwrap();
        let mut scan = Scan::default();
        scan_from(&path, &mut scan);
        assert_eq!(scan.cleared_at, None);
        let _ = fs::remove_file(&path);
    }
}
