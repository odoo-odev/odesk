//! Conversations of the other agent CLIs, listed with Claude Code's:
//!
//! - GitHub Copilot CLI: one folder per session in `~/.copilot/session-state`, described
//!   by its `workspace.yaml`;
//! - Antigravity CLI (`agy`): the `conversation_summaries` table of
//!   `~/.gemini/antigravity-cli/conversation_summaries.db`, opened read-only;
//! - OpenCode (`opencode`): the `session` table of `~/.local/share/opencode/opencode.db`
//!   (or the older JSON files under `~/.local/share/opencode/storage/session/`).
//!
//! Both are cached: each `workspace.yaml` by its mtime and size, the database by the
//! mtime of its file and of its WAL.

use crate::sessions::Session;
use chrono::{DateTime, NaiveDateTime};
use rusqlite::{Connection, OpenFlags};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const UNTITLED: &str = "(untitled)";

/// Every conversation of the other agents, in no particular order. A missing store
/// simply yields none.
pub(crate) fn sessions() -> Vec<Session> {
    let home = dirs::home_dir().unwrap_or_default();
    let mut all = copilot_sessions(&home.join(".copilot").join("session-state"));
    all.extend(agy_sessions(
        &home
            .join(".gemini")
            .join("antigravity-cli")
            .join("conversation_summaries.db"),
    ));
    all.extend(opencode_sessions(
        &home.join(".local").join("share").join("opencode"),
    ));
    all
}

/// The conversation `id` of another agent.
pub(crate) fn find(id: &str) -> Option<Session> {
    sessions().into_iter().find(|s| s.id == id)
}

/// Transcript or event log of another agent's conversation, when it writes one as jsonl.
pub(crate) fn session_log(agent: &str, id: &str) -> Option<PathBuf> {
    session_log_in(&dirs::home_dir()?, agent, id)
}

fn session_log_in(home: &Path, agent: &str, id: &str) -> Option<PathBuf> {
    if id.is_empty() || id == "." || id == ".." || id.contains(['/', '\\']) {
        return None;
    }
    match agent {
        "agy" => agy_log(&home.join(".gemini").join("antigravity-cli"), id),
        "copilot" => {
            let path = home
                .join(".copilot")
                .join("session-state")
                .join(id)
                .join("events.jsonl");
            path.is_file().then_some(path)
        }
        _ => None,
    }
}

/// The folder an agent keeps the documents of one conversation in, outside the conversation's own.
#[derive(serde::Serialize, Debug, PartialEq)]
pub struct AgentDocuments {
    dir: String,
    /// Names of the documents, the latest written first.
    files: Vec<String>,
}

/// The documents Antigravity wrote for the conversation `id` (its "artifacts"): its reports and
/// plans go there unless it is asked otherwise. None for an agent that has no such folder.
#[tauri::command(async)]
pub fn agent_documents(agent: String, id: String) -> Option<AgentDocuments> {
    agent_documents_in(&dirs::home_dir()?, &agent, &id)
}

fn agent_documents_in(home: &Path, agent: &str, id: &str) -> Option<AgentDocuments> {
    if agent != "agy" || !crate::agy_subagents::valid_id(id) {
        return None;
    }
    let dir = home
        .join(".gemini")
        .join("antigravity-cli")
        .join("brain")
        .join(id);
    let mut files: Vec<(SystemTime, String)> = fs::read_dir(&dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            // Beside each document, Antigravity's own notes and past versions of it.
            let own = name.starts_with('.')
                || name.ends_with(".metadata.json")
                || name.contains(".resolved");
            let meta = e.metadata().ok().filter(|m| m.is_file() && !own)?;
            Some((meta.modified().unwrap_or(UNIX_EPOCH), name))
        })
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    Some(AgentDocuments {
        dir: dir.to_string_lossy().into_owned(),
        files: files.into_iter().map(|(_, name)| name).collect(),
    })
}

/// The log of Antigravity's conversation `id`, `root` being its data folder.
fn agy_log(root: &Path, id: &str) -> Option<PathBuf> {
    let logs = root
        .join("brain")
        .join(id)
        .join(".system_generated")
        .join("logs");
    ["transcript.jsonl", "transcript_full.jsonl"]
        .into_iter()
        .map(|name| logs.join(name))
        .find(|p| p.is_file())
}

/// Name of the folder Claude Code keeps the sessions of `cwd` in, so that the other
/// agents' conversations group with Claude's.
fn project_of(cwd: Option<&str>) -> String {
    cwd.unwrap_or_default()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn session(agent: &str, id: String, title: Option<String>, cwd: Option<String>) -> Session {
    Session {
        id,
        title: title.clone().unwrap_or_else(|| UNTITLED.into()),
        ai_title: title,
        custom_title: None,
        project: project_of(cwd.as_deref()),
        last_cwd: cwd.clone(),
        git_branch: None,
        cwd,
        mtime: 0,
        size: 0,
        agent: agent.into(),
        cleared_at: None,
        profile: None,
    }
}

// ---------------------------------------------------------------- Copilot CLI

/// Value of a flat YAML scalar: quotes removed (with their escapes), trimmed otherwise.
fn yaml_scalar(raw: &str) -> String {
    let raw = raw.trim();
    if raw.len() >= 2 && raw.starts_with('\'') && raw.ends_with('\'') {
        return raw[1..raw.len() - 1].replace("''", "'");
    }
    if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
        let mut out = String::new();
        let mut chars = raw[1..raw.len() - 1].chars();
        while let Some(c) = chars.next() {
            match (c, c == '\\') {
                (_, true) => match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some(other) => out.push(other),
                    None => {}
                },
                (c, false) => out.push(c),
            }
        }
        return out;
    }
    raw.to_string()
}

/// Top-level `key: value` pairs of a simple YAML document.
fn parse_yaml(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter(|l| !l.starts_with([' ', '\t', '#', '-']))
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), yaml_scalar(v)))
        .collect()
}

fn iso_secs(s: &str) -> Option<u64> {
    let t = DateTime::parse_from_rfc3339(s.trim()).ok()?.timestamp();
    u64::try_from(t).ok()
}

/// Session described by a Copilot `workspace.yaml`, without its size.
fn copilot_session(text: &str, dir_name: &str) -> Session {
    let y = parse_yaml(text);
    let get = |k: &str| y.get(k).filter(|v| !v.is_empty()).cloned();
    let id = get("id").unwrap_or_else(|| dir_name.to_string());
    let mut s = session("copilot", id, get("name"), get("cwd"));
    s.mtime = get("updated_at").and_then(|v| iso_secs(&v)).unwrap_or(0);
    s.git_branch = get("branch").filter(|b| b != "HEAD");
    s
}

/// Parsed `workspace.yaml` files, with the mtime and size they match.
type YamlCache = HashMap<PathBuf, (SystemTime, u64, Session)>;
static COPILOT: Mutex<Option<YamlCache>> = Mutex::new(None);

fn copilot_sessions(root: &Path) -> Vec<Session> {
    let Ok(dirs) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut guard = COPILOT.lock().unwrap_or_else(|e| e.into_inner());
    let cache = guard.get_or_insert_with(HashMap::new);
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for dir in dirs.flatten() {
        let yaml = dir.path().join("workspace.yaml");
        let Ok(meta) = fs::metadata(&yaml) else {
            continue;
        };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let cached = cache
            .get(&yaml)
            .filter(|(m, len, _)| *m == modified && *len == meta.len())
            .map(|(_, _, s)| s.clone());
        let mut s = match cached {
            Some(s) => s,
            None => {
                let Ok(text) = fs::read_to_string(&yaml) else {
                    continue;
                };
                let name = dir.file_name().to_string_lossy().to_string();
                let mut s = copilot_session(&text, &name);
                if s.mtime == 0 {
                    s.mtime = secs(modified);
                }
                cache.insert(yaml.clone(), (modified, meta.len(), s.clone()));
                s
            }
        };
        s.size = fs::metadata(dir.path().join("events.jsonl")).map_or(0, |m| m.len());
        seen.push(yaml);
        out.push(s);
    }
    cache.retain(|p, _| seen.contains(p));
    out
}

// ---------------------------------------------------------------- Antigravity CLI

/// `2026-11-30 17:21:57.28699602+00:00` (Go's time format) or RFC 3339.
fn agy_secs(s: &str) -> Option<u64> {
    let s = s.trim();
    let t = DateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f%:z")
        .or_else(|_| DateTime::parse_from_rfc3339(s))
        .map(|d| d.timestamp())
        .or_else(|_| {
            NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f")
                .map(|d| d.and_utc().timestamp())
        })
        .ok()?;
    u64::try_from(t).ok()
}

pub(crate) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(b)) => {
                out.push(b);
                i += 3;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Folder of the first `file://` URI of a `workspace_uris` JSON array.
fn first_file_uri(json: &str) -> Option<String> {
    serde_json::from_str::<Vec<String>>(json)
        .ok()?
        .iter()
        .find_map(|u| u.strip_prefix("file://"))
        .map(percent_decode)
        .filter(|p| !p.is_empty())
}

fn query_agy(db: &Path) -> rusqlite::Result<Vec<Session>> {
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_millis(500))?;
    let mut stmt = conn.prepare(
        "SELECT conversation_id, title, CAST(last_modified_time AS TEXT), workspace_uris \
         FROM conversation_summaries \
         WHERE nesting_depth = 0 AND COALESCE(killed, 0) IN (0, '0', 'false')",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, Option<String>>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, Option<String>>(3)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (Some(id), title, modified, uris) = row? else {
            continue;
        };
        let title = title
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        let cwd = uris.as_deref().and_then(first_file_uri);
        let mut s = session("agy", id, title, cwd);
        s.mtime = modified.as_deref().and_then(agy_secs).unwrap_or(0);
        out.push(s);
    }
    Ok(out)
}

/// What the cached rows match: mtimes of the database and of its WAL, size of the WAL.
type DbStamp = (Option<SystemTime>, Option<SystemTime>, u64);
static AGY: Mutex<Option<(DbStamp, Vec<Session>)>> = Mutex::new(None);

fn agy_sessions(db: &Path) -> Vec<Session> {
    let root = db.parent().unwrap_or(db);
    agy_rows(db)
        .into_iter()
        .filter_map(|s| dated_agy(root, s))
        .collect()
}

/// Antigravity saves a conversation as soon as it is opened, dated year 1 until its first
/// message. One without a date takes its log's; with no log nor title either, nothing was ever
/// said in it: left out, as Claude's are until their first message.
fn dated_agy(root: &Path, mut s: Session) -> Option<Session> {
    if s.mtime == 0 {
        let log = agy_log(root, &s.id).and_then(|p| fs::metadata(p).ok());
        match log.filter(|m| m.len() > 0).and_then(|m| m.modified().ok()) {
            Some(modified) => s.mtime = secs(modified),
            None if s.ai_title.is_none() => return None,
            None => {}
        }
    }
    Some(s)
}

fn agy_rows(db: &Path) -> Vec<Session> {
    let Ok(meta) = fs::metadata(db) else {
        return Vec::new();
    };
    let mut wal = db.as_os_str().to_owned();
    wal.push("-wal");
    let wal = fs::metadata(PathBuf::from(wal)).ok();
    let stamp: DbStamp = (
        meta.modified().ok(),
        wal.as_ref().and_then(|m| m.modified().ok()),
        wal.as_ref().map_or(0, |m| m.len()),
    );
    let mut guard = AGY.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((cached, rows)) = guard.as_ref() {
        if *cached == stamp {
            return rows.clone();
        }
    }
    match query_agy(db) {
        Ok(rows) => {
            *guard = Some((stamp, rows.clone()));
            rows
        }
        // Locked or mid-migration: keep what was read last, retried next time.
        Err(_) => guard.as_ref().map(|(_, r)| r.clone()).unwrap_or_default(),
    }
}

// ------------------------------------------------------------------ OpenCode

/// OpenCode stores timestamps in milliseconds; convert to seconds for `Session.mtime`.
fn opencode_secs(raw: i64) -> u64 {
    if raw <= 0 {
        0
    } else if raw > 1_000_000_000_000 {
        (raw / 1000) as u64
    } else {
        raw as u64
    }
}

fn query_opencode(db: &Path) -> rusqlite::Result<Vec<Session>> {
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_millis(500))?;
    let mut stmt = conn.prepare(
        "SELECT id, title, directory, time_updated, time_created \
         FROM session \
         WHERE parent_id IS NULL",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, Option<String>>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, Option<i64>>(3)?,
            r.get::<_, Option<i64>>(4)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (Some(id), title, dir, updated, created) = row? else {
            continue;
        };
        let title = title
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        let cwd = dir.filter(|d| !d.is_empty());
        let mut s = session("opencode", id, title, cwd);
        s.mtime = updated.or(created).map(opencode_secs).unwrap_or(0);
        out.push(s);
    }
    Ok(out)
}

fn opencode_json_session(text: &str) -> Option<Session> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    if v.get("parentID")
        .and_then(|p| p.as_str())
        .is_some_and(|p| !p.is_empty())
    {
        return None;
    }
    let id = v.get("id")?.as_str()?.to_string();
    let title = v
        .get("title")
        .and_then(|t| t.as_str())
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(String::from);
    let cwd = v
        .get("directory")
        .and_then(|d| d.as_str())
        .filter(|d| !d.is_empty())
        .map(String::from);
    let time = v.get("time");
    let ts = time
        .and_then(|t| t.get("updated").and_then(|x| x.as_i64()))
        .or_else(|| time.and_then(|t| t.get("created").and_then(|x| x.as_i64())))
        .unwrap_or(0);
    let mut s = session("opencode", id, title, cwd);
    s.mtime = opencode_secs(ts);
    Some(s)
}

fn opencode_json_sessions(storage_dir: &Path) -> Vec<Session> {
    let Ok(projects) = fs::read_dir(storage_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for proj in projects.flatten() {
        let Ok(files) = fs::read_dir(proj.path()) else {
            continue;
        };
        for file in files.flatten() {
            let p = file.path();
            if p.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(text) = fs::read_to_string(&p) {
                if let Some(s) = opencode_json_session(&text) {
                    out.push(s);
                }
            }
        }
    }
    out
}

static OPENCODE: Mutex<Option<(DbStamp, Vec<Session>)>> = Mutex::new(None);

fn opencode_sessions(root: &Path) -> Vec<Session> {
    let db = root.join("opencode.db");
    let Ok(meta) = fs::metadata(&db) else {
        return opencode_json_sessions(&root.join("storage").join("session"));
    };
    let mut wal = db.as_os_str().to_owned();
    wal.push("-wal");
    let wal = fs::metadata(PathBuf::from(wal)).ok();
    let stamp: DbStamp = (
        meta.modified().ok(),
        wal.as_ref().and_then(|m| m.modified().ok()),
        wal.as_ref().map_or(0, |m| m.len()),
    );
    let mut guard = OPENCODE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((cached, rows)) = guard.as_ref() {
        if *cached == stamp {
            return rows.clone();
        }
    }
    match query_opencode(&db) {
        Ok(rows) => {
            *guard = Some((stamp, rows.clone()));
            rows
        }
        Err(_) => guard.as_ref().map(|(_, r)| r.clone()).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_copilot_workspace() {
        let text = "id: 06ce5244-1ef3\ncwd: /home/u/my proj\ngit_root: /home/u/my proj\n\
                    branch: main\nclient_name: github/cli\nname: \"Fix: \\\"quoted\\\" title\"\n\
                    user_named: false\ncreated_at: 2026-11-29T14:03:21.764Z\n\
                    updated_at: 2026-11-29T14:07:02.001Z\n";
        let s = copilot_session(text, "dir");
        assert_eq!(s.id, "06ce5244-1ef3");
        assert_eq!(s.title, "Fix: \"quoted\" title");
        assert_eq!(s.ai_title.as_deref(), Some("Fix: \"quoted\" title"));
        assert_eq!(s.cwd.as_deref(), Some("/home/u/my proj"));
        assert_eq!(s.git_branch.as_deref(), Some("main"));
        assert_eq!(s.last_cwd, s.cwd);
        assert_eq!(s.agent, "copilot");
        assert_eq!(s.mtime, 1_795_961_222);
        assert_eq!(s.project, "-home-u-my-proj");

        let s = copilot_session("cwd: '/a/it''s'\n", "the-dir");
        assert_eq!(s.id, "the-dir");
        assert_eq!(s.title, UNTITLED);
        assert_eq!(s.ai_title, None);
        assert_eq!(s.cwd.as_deref(), Some("/a/it's"));
        assert_eq!(s.mtime, 0);
    }

    #[test]
    fn parses_agy_values() {
        assert_eq!(
            agy_secs("2026-11-30 17:21:57.28699602+00:00"),
            Some(1_796_059_317)
        );
        assert_eq!(agy_secs("2026-11-30T17:21:57Z"), Some(1_796_059_317));
        assert_eq!(agy_secs("2026-11-30 17:21:57"), Some(1_796_059_317));
        assert_eq!(agy_secs("garbage"), None);
        assert_eq!(
            first_file_uri(r#"["https://x", "file:///home/u/my%20proj%C3%A9"]"#).as_deref(),
            Some("/home/u/my projé")
        );
        assert_eq!(first_file_uri("[]"), None);
        assert_eq!(first_file_uri("not json"), None);
        assert_eq!(percent_decode("100%"), "100%");
    }

    #[test]
    fn reads_an_agy_database() {
        let path = std::env::temp_dir().join(format!("odev-desk-agy-{}.db", std::process::id()));
        let _ = fs::remove_file(&path);
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE conversation_summaries (conversation_id text, title text NOT NULL DEFAULT '', \
                 last_modified_time datetime NOT NULL, workspace_uris text NOT NULL, \
                 parent_conversation_id text NOT NULL DEFAULT '', nesting_depth integer NOT NULL DEFAULT 0, \
                 killed numeric NOT NULL DEFAULT false);
                 INSERT INTO conversation_summaries VALUES
                   ('a', 'Top', '2026-11-30 17:21:57.28699602+00:00', '[\"file:///r\"]', '', 0, false),
                   ('b', '', '2026-11-30 17:21:57+00:00', '[]', '', 0, 0),
                   ('c', 'Child', '2026-11-30 17:21:57+00:00', '[]', 'a', 1, false),
                   ('d', 'Killed', '2026-11-30 17:21:57+00:00', '[]', '', 0, true);",
            )
            .unwrap();
        }
        let mut rows = agy_sessions(&path);
        rows.sort_by(|x, y| x.id.cmp(&y.id));
        let ids: Vec<&str> = rows.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["a", "b"]);
        assert_eq!(rows[0].cwd.as_deref(), Some("/r"));
        assert_eq!(rows[0].mtime, 1_796_059_317);
        assert_eq!(rows[1].title, UNTITLED);
        assert_eq!(rows[1].cwd, None);
        assert!(agy_sessions(Path::new("/nonexistent/agy.db")).is_empty());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn leaves_out_agy_conversations_nothing_was_said_in() {
        let root = std::env::temp_dir().join(format!("odev-desk-agy-blank-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (id, log) in [("said", "{}\n"), ("empty-log", "")] {
            let logs = root
                .join("brain")
                .join(id)
                .join(".system_generated")
                .join("logs");
            fs::create_dir_all(&logs).unwrap();
            fs::write(logs.join("transcript.jsonl"), log).unwrap();
        }
        let row = |id: &str, title: Option<&str>, date: &str| {
            let mut s = session("agy", id.into(), title.map(Into::into), Some("/r".into()));
            s.mtime = agy_secs(date).unwrap_or(0);
            dated_agy(&root, s).map(|s| s.mtime)
        };
        let unset = "0001-01-01 00:00:00+00:00";
        assert_eq!(row("blank", None, unset), None);
        assert_eq!(row("empty-log", None, unset), None);
        assert!(row("said", None, unset).is_some_and(|t| t > 0));
        assert_eq!(row("titled", Some("Kept"), unset), Some(0));
        assert_eq!(
            row("dated", None, "2026-11-30 17:21:57+00:00"),
            Some(1_796_059_317)
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reads_an_opencode_database() {
        let dir = std::env::temp_dir().join(format!("odev-desk-oc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let db = dir.join("opencode.db");
        {
            let c = Connection::open(&db).unwrap();
            c.execute_batch(
                "CREATE TABLE session (id text PRIMARY KEY, project_id text, parent_id text, \
                 directory text, title text, time_created integer, time_updated integer);
                 INSERT INTO session VALUES
                   ('s1', 'p1', NULL, '/home/u/app', 'Fix bug', 1796059000000, 1796059317000),
                   ('s2', 'p1', NULL, '', '', 1796059000000, NULL),
                   ('s3', 'p1', 's1', '/home/u/app', 'Subtask', 1796059000000, 1796059400000);",
            )
            .unwrap();
        }
        let mut rows = opencode_sessions(&dir);
        rows.sort_by(|x, y| x.id.cmp(&y.id));
        let ids: Vec<&str> = rows.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["s1", "s2"]);
        assert_eq!(rows[0].agent, "opencode");
        assert_eq!(rows[0].title, "Fix bug");
        assert_eq!(rows[0].cwd.as_deref(), Some("/home/u/app"));
        assert_eq!(rows[0].mtime, 1_796_059_317);
        assert_eq!(rows[1].title, UNTITLED);
        assert_eq!(rows[1].mtime, 1_796_059_000);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_opencode_json() {
        let s = opencode_json_session(
            r#"{"id":"ses_1","directory":"/r","title":"Hello","time":{"created":1796059000000,"updated":1796059317000}}"#,
        )
        .unwrap();
        assert_eq!(s.id, "ses_1");
        assert_eq!(s.agent, "opencode");
        assert_eq!(s.title, "Hello");
        assert_eq!(s.cwd.as_deref(), Some("/r"));
        assert_eq!(s.mtime, 1_796_059_317);
        assert!(opencode_json_session(r#"{"id":"sub","parentID":"ses_1"}"#).is_none());
    }

    #[test]
    fn lists_the_documents_of_one_antigravity_conversation() {
        let home = std::env::temp_dir().join(format!("odev-desk-docs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let dir = home.join(".gemini/antigravity-cli/brain/conv-1");
        fs::create_dir_all(dir.join(".system_generated")).unwrap();
        for (name, at) in [
            ("old.md", 1),
            ("new.md", 2),
            ("new.md.metadata.json", 3),
            ("new.md.resolved.0", 3),
        ] {
            let file = fs::File::create(dir.join(name)).unwrap();
            file.set_modified(UNIX_EPOCH + Duration::from_secs(at))
                .unwrap();
        }
        let docs = agent_documents_in(&home, "agy", "conv-1").unwrap();
        assert_eq!(docs.files, ["new.md", "old.md"]);
        assert_eq!(docs.dir, dir.to_string_lossy());
        assert_eq!(agent_documents_in(&home, "agy", "conv-2"), None);
        assert_eq!(agent_documents_in(&home, "agy", ".."), None);
        assert_eq!(agent_documents_in(&home, "claude", "conv-1"), None);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn locates_agent_session_logs() {
        let home = std::env::temp_dir().join(format!("odev-desk-logs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let agy_logs = home
            .join(".gemini")
            .join("antigravity-cli")
            .join("brain")
            .join("conv-1")
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&agy_logs).unwrap();
        let agy_full = agy_logs.join("transcript_full.jsonl");
        fs::write(&agy_full, "{}\n").unwrap();
        assert_eq!(
            session_log_in(&home, "agy", "conv-1").as_deref(),
            Some(agy_full.as_path())
        );
        let agy_compact = agy_logs.join("transcript.jsonl");
        fs::write(&agy_compact, "{}\n").unwrap();
        assert_eq!(
            session_log_in(&home, "agy", "conv-1").as_deref(),
            Some(agy_compact.as_path())
        );

        let copilot = home
            .join(".copilot")
            .join("session-state")
            .join("cop-1")
            .join("events.jsonl");
        fs::create_dir_all(copilot.parent().unwrap()).unwrap();
        fs::write(&copilot, "{}\n").unwrap();
        assert_eq!(
            session_log_in(&home, "copilot", "cop-1").as_deref(),
            Some(copilot.as_path())
        );

        assert_eq!(session_log_in(&home, "opencode", "conv-1"), None);
        assert_eq!(session_log_in(&home, "agy", "../conv-1"), None);
        assert_eq!(session_log_in(&home, "agy", "a/b"), None);
        assert_eq!(session_log_in(&home, "agy", ""), None);
        let _ = fs::remove_dir_all(&home);
    }
}

/// The agent CLIs on the login shell's PATH (a GUI app does not get the terminal's one).
#[tauri::command]
pub async fn installed_agents() -> Vec<String> {
    const NAMES: [&str; 4] = ["claude", "copilot", "agy", "opencode"];
    tauri::async_runtime::spawn_blocking(|| {
        let out = crate::system::run_with(
            "for a in claude copilot agy opencode; do command -v \"$a\" >/dev/null 2>&1 && echo \"$a\"; done; \
             [ -x \"$HOME/.opencode/bin/opencode\" ] && ! command -v opencode >/dev/null 2>&1 && echo opencode",
            Duration::from_secs(10),
        );
        out.text
            .lines()
            .map(str::trim)
            .filter(|l| NAMES.contains(l))
            .map(String::from)
            .collect()
    })
    .await
    .unwrap_or_default()
}
