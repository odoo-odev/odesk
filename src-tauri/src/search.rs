//! Full-text search in what was said in the sessions, and their Markdown export.
//!
//! The text of each session file (user and assistant messages only) is extracted once
//! and kept in memory with the size it had: when a session grows, only the appended
//! lines are read. Lines that cannot hold message text are skipped before parsing.

use crate::sessions::{scan, session_path, session_title, SessionFile};
use crate::transcript::{may_hold_text, parse_record, to_markdown, Block};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread;

const MIN_QUERY: usize = 2;
const SNIPPET: usize = 120;
const SNIPPET_BEFORE: usize = 40;
/// Text kept in memory (both cases), beyond which files are searched without caching.
const CACHE_MAX_BYTES: usize = 256 * 1024 * 1024;

#[derive(Serialize, Debug)]
pub struct Hit {
    id: String,
    hits: usize,
    snippet: String,
}

/// Searchable text of a file up to `offset` (end of the last complete line read).
/// `lower` has the same byte layout as `text`, see [`fold`].
#[derive(Clone, Default)]
struct Extract {
    mtime: u64,
    size: u64,
    offset: u64,
    text: String,
    lower: String,
}

impl Extract {
    fn bytes(&self) -> usize {
        self.text.len() + self.lower.len()
    }

    fn push(&mut self, text: &str) {
        if !self.text.is_empty() {
            self.text.push('\n');
            self.lower.push('\n');
        }
        self.text.push_str(text);
        self.lower.push_str(&fold(text));
    }
}

static CACHE: Mutex<Option<HashMap<PathBuf, Extract>>> = Mutex::new(None);

/// Lower case keeping every character's UTF-8 length, so that a byte offset in the
/// folded text is valid in the original one.
fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let mut low = c.to_lowercase();
        match (low.next(), low.next()) {
            (Some(l), None) if l.len_utf8() == c.len_utf8() => out.push(l),
            _ => out.push(c),
        }
    }
    out
}

/// Read the complete lines after `ex.offset`. A last line still being written is
/// left for the next pass.
fn extract_from(path: &Path, ex: &mut Extract) {
    let Ok(mut f) = File::open(path) else { return };
    if f.seek(SeekFrom::Start(ex.offset)).is_err() {
        return;
    }
    let mut reader = BufReader::with_capacity(256 * 1024, f);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) if buf.last() != Some(&b'\n') => break,
            Ok(n) => ex.offset += n as u64,
        }
        let Ok(line) = std::str::from_utf8(&buf) else {
            continue;
        };
        if !may_hold_text(line) {
            continue;
        }
        for block in parse_record(line).into_iter().flat_map(|m| m.blocks) {
            if let Block::Text(t) = block {
                ex.push(&t);
            }
        }
    }
}

/// Up to date text of `file`, starting from what the cache had.
fn refresh(file: &SessionFile, cached: Option<&Extract>) -> Extract {
    let mut ex = match cached {
        Some(c) if c.mtime == file.mtime && c.size == file.size => return c.clone(),
        Some(c) if c.size < file.size => c.clone(),
        _ => Extract::default(),
    };
    extract_from(&file.path, &mut ex);
    ex.mtime = file.mtime;
    ex.size = file.size;
    ex
}

fn is_fresh(file: &SessionFile, cache: &HashMap<PathBuf, Extract>) -> bool {
    cache
        .get(&file.path)
        .is_some_and(|c| c.mtime == file.mtime && c.size == file.size)
}

/// Bring the stale files up to date, spread over a few threads.
fn refresh_all(stale: Vec<(&SessionFile, Option<Extract>)>) -> Vec<(PathBuf, Extract)> {
    let workers = thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let chunk = stale.len().div_ceil(workers).max(1);
    thread::scope(|s| {
        let handles: Vec<_> = stale
            .chunks(chunk)
            .map(|part| {
                s.spawn(move || {
                    part.iter()
                        .map(|(f, c)| (f.path.clone(), refresh(f, c.as_ref())))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    })
}

fn id_of(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string()
}

/// About [`SNIPPET`] characters of `text` around byte `at`, on one line.
fn snippet(text: &str, at: usize) -> String {
    let start = text[..at]
        .char_indices()
        .rev()
        .nth(SNIPPET_BEFORE - 1)
        .map_or(0, |(i, _)| i);
    let end = text[start..]
        .char_indices()
        .nth(SNIPPET)
        .map_or(text.len(), |(i, _)| start + i);
    let body = text[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let lead = if start > 0 { "…" } else { "" };
    let tail = if end < text.len() { "…" } else { "" };
    format!("{lead}{body}{tail}")
}

fn hit_in(path: &Path, ex: &Extract, query: &str) -> Option<Hit> {
    let first = ex.lower.find(query)?;
    Some(Hit {
        id: id_of(path),
        hits: ex.lower.matches(query).count(),
        snippet: snippet(&ex.text, first),
    })
}

/// Refresh the cache and return the hits, in the order of `files` (newest first).
fn search_files(files: &[SessionFile], query: &str) -> Vec<Hit> {
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let cache = guard.get_or_insert_with(HashMap::new);
    let live: HashSet<&PathBuf> = files.iter().map(|f| &f.path).collect();
    cache.retain(|p, _| live.contains(p));

    let stale = files
        .iter()
        .filter(|f| !is_fresh(f, cache))
        .map(|f| (f, cache.get(&f.path).cloned()))
        .collect();
    let mut used: usize = cache.values().map(Extract::bytes).sum();
    let mut hits = Vec::new();
    let mut refreshed = HashSet::new();
    for (path, ex) in refresh_all(stale) {
        hits.extend(hit_in(&path, &ex, query));
        refreshed.insert(path.clone());
        used = used.saturating_sub(cache.get(&path).map_or(0, Extract::bytes));
        if used + ex.bytes() <= CACHE_MAX_BYTES {
            used += ex.bytes();
            cache.insert(path, ex);
        } else {
            cache.remove(&path);
        }
    }
    for f in files.iter().filter(|f| !refreshed.contains(&f.path)) {
        if let Some(ex) = cache.get(&f.path) {
            hits.extend(hit_in(&f.path, ex, query));
        }
    }
    hits
}

/// Sessions whose messages contain `query` (case-insensitive), most hits first, then
/// most recently used. Queries shorter than two characters find nothing.
#[tauri::command]
pub async fn search_sessions(query: String, limit: usize) -> Vec<Hit> {
    let query = fold(query.trim());
    if query.chars().count() < MIN_QUERY {
        return vec![];
    }
    tauri::async_runtime::spawn_blocking(move || {
        let files = scan();
        let order: HashMap<String, usize> = files
            .iter()
            .enumerate()
            .map(|(i, f)| (id_of(&f.path), i))
            .collect();
        let mut hits = search_files(&files, &query);
        hits.sort_by_key(|h| (std::cmp::Reverse(h.hits), order.get(&h.id).copied()));
        hits.truncate(limit);
        hits
    })
    .await
    .unwrap_or_default()
}

/// The conversation as Markdown.
#[tauri::command]
pub async fn export_session(id: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path = session_path(&id)?;
        let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        Ok(to_markdown(&session_title(&path), text.lines()))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Ask where to save `content` (a Markdown file named `name` by default) and write it
/// there: the dialog is opened here, so only a path the user picked is ever written.
/// `None` when the dialog was cancelled, else the path written.
#[tauri::command]
pub async fn save_markdown(
    app: tauri::AppHandle,
    name: String,
    content: String,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    tauri::async_runtime::spawn_blocking(move || {
        let picked = app
            .dialog()
            .file()
            .set_file_name(name)
            .add_filter("Markdown", &["md"])
            .blocking_save_file();
        let Some(picked) = picked else {
            return Ok(None);
        };
        let path = picked.into_path().map_err(|e| e.to_string())?;
        fs::write(&path, content).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
        Ok(Some(path.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_keeping_offsets() {
        let s = "Élan İstanbul ÀB";
        let f = fold(s);
        assert_eq!(f.len(), s.len());
        assert!(f.starts_with("élan"));
        assert!(f.ends_with("àb"));
    }

    #[test]
    fn snippet_around_hit() {
        let text = format!("{}needle\n  in   the {}", "a".repeat(100), "b".repeat(200));
        let at = text.find("needle").unwrap();
        let s = snippet(&text, at);
        assert!(s.starts_with('…') && s.ends_with('…'));
        assert!(s.contains(&format!("{}needle in the b", "a".repeat(40))));
        assert!(!s.contains('\n'));
        assert_eq!(snippet("short needle", 6), "short needle");
    }

    #[test]
    fn extracts_and_counts() {
        let mut ex = Extract::default();
        ex.push("Odoo and ODOO");
        ex.push("odoo");
        let hit = hit_in(Path::new("/x/abc.jsonl"), &ex, "odoo").unwrap();
        assert_eq!((hit.id.as_str(), hit.hits), ("abc", 3));
        assert!(hit_in(Path::new("/x/abc.jsonl"), &ex, "zz").is_none());
    }
}
