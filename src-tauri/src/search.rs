//! Full-text search in what was said in the sessions, and their Markdown export.
//!
//! The text of each session file (user and assistant messages, and Claude's recaps) is extracted once
//! and kept in memory with the size it had: when a session grows, only the appended
//! lines are read. Lines that cannot hold message text are skipped before parsing.
//! Claude's, Copilot's and Antigravity's conversations; OpenCode's are only found by title.

use crate::sessions::{scan, session_path, session_title};
use crate::transcript::{may_hold_text, parse_record, to_markdown, Block};
use crate::{agents, agy_subagents, copilot_subagents};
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
/// Occurrences looked at to find the passage where the words are closest together.
const PASSAGES_MAX: usize = 500;
/// Text kept in memory (as written and folded), beyond which files are searched without caching.
const CACHE_MAX_BYTES: usize = 256 * 1024 * 1024;

#[derive(Serialize, Debug)]
pub struct Hit {
    id: String,
    hits: usize,
    /// The words are there as typed, one after the other.
    phrase: bool,
    /// How many times the words start a word, for the least found of them: "hbo" in "HBO Max",
    /// not in "dashboard".
    starts: usize,
    snippet: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Claude,
    Copilot,
    Agy,
}

/// A conversation to search. `path` is its file, or for Antigravity, which may keep several, a
/// name for them. It is read again when `mtime` or `size` change.
struct Source {
    id: String,
    path: PathBuf,
    mtime: u64,
    size: u64,
    format: Format,
    /// When it was last used, in seconds.
    used: u64,
}

fn other_source(s: crate::sessions::Session) -> Option<Source> {
    let (path, mtime, size, format) = match s.agent.as_str() {
        "copilot" => {
            let path = agents::session_log("copilot", &s.id)?;
            (path, s.mtime, s.size, Format::Copilot)
        }
        "agy" => {
            let (mtime, size) = agy_subagents::log_stamp(&s.id)?;
            (Path::new("agy").join(&s.id), mtime, size, Format::Agy)
        }
        _ => return None,
    };
    Some(Source {
        id: s.id,
        path,
        mtime,
        size,
        format,
        used: s.mtime,
    })
}

/// Every conversation whose text can be read, newest first.
fn sources() -> Vec<Source> {
    let mut all: Vec<Source> = scan()
        .into_iter()
        .map(|f| Source {
            id: id_of(&f.path),
            path: f.path,
            mtime: f.mtime,
            size: f.size,
            format: Format::Claude,
            used: f.mtime,
        })
        .collect();
    all.extend(agents::sessions().into_iter().filter_map(other_source));
    all.sort_by_key(|s| std::cmp::Reverse(s.used));
    all
}

/// Searchable text of a file up to `offset` (end of the last complete line read).
/// `folded` is what is searched, see [`fold`].
#[derive(Clone, Default)]
struct Extract {
    mtime: u64,
    size: u64,
    offset: u64,
    text: String,
    folded: String,
}

impl Extract {
    fn bytes(&self) -> usize {
        self.text.len() + self.folded.len()
    }

    fn push(&mut self, text: &str) {
        if !self.text.is_empty() {
            self.text.push('\n');
            self.folded.push('\n');
        }
        self.text.push_str(text);
        self.folded.push_str(&fold(text));
    }
}

static CACHE: Mutex<Option<HashMap<PathBuf, Extract>>> = Mutex::new(None);

/// `c` as it is searched: lower case, no accent, "œ" as "oe", straight apostrophes. An
/// accent written as a character of its own is dropped.
fn fold_char(c: char) -> impl Iterator<Item = char> {
    let (first, second) = match c.to_lowercase().next().unwrap_or(c) {
        '\u{300}'..='\u{36f}' => (None, None),
        'à'..='å' | 'ā' | 'ă' | 'ą' => (Some('a'), None),
        'æ' => (Some('a'), Some('e')),
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => (Some('c'), None),
        'ď' => (Some('d'), None),
        'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => (Some('e'), None),
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => (Some('g'), None),
        'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' => (Some('i'), None),
        'ñ' | 'ń' | 'ņ' | 'ň' => (Some('n'), None),
        'ò'..='ö' | 'ō' | 'ŏ' | 'ő' => (Some('o'), None),
        'œ' => (Some('o'), Some('e')),
        'ŕ' | 'ŗ' | 'ř' => (Some('r'), None),
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => (Some('s'), None),
        'ţ' | 'ť' | 'ț' => (Some('t'), None),
        'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => (Some('u'), None),
        'ý' | 'ÿ' => (Some('y'), None),
        'ź' | 'ż' | 'ž' => (Some('z'), None),
        '‘' | '’' => (Some('\''), None),
        low => (Some(low), None),
    };
    first.into_iter().chain(second)
}

fn fold(s: &str) -> String {
    s.chars().flat_map(fold_char).collect()
}

/// Byte offset in `text` of what is at byte `at` of its folded form.
fn unfolded_offset(text: &str, at: usize) -> usize {
    let mut folded = 0;
    for (i, c) in text.char_indices() {
        folded += fold_char(c).map(char::len_utf8).sum::<usize>();
        if folded > at {
            return i;
        }
    }
    text.len()
}

/// Whether what is at byte `at` starts a word.
fn starts_word(folded: &str, at: usize) -> bool {
    !folded[..at].ends_with(char::is_alphanumeric)
}

/// What is searched: the words, all wanted, in any order.
struct Query {
    words: Vec<String>,
    phrase: String,
}

impl Query {
    /// `None` when there is too little to search for.
    fn new(text: &str) -> Option<Self> {
        let folded = fold(text);
        let words: Vec<String> = folded.split_whitespace().map(String::from).collect();
        let phrase = words.join(" ");
        (phrase.chars().count() >= MIN_QUERY).then_some(Self { words, phrase })
    }

    /// Of `word`'s places in `folded`, the one with the most of the other words close by.
    fn best_passage(&self, folded: &str, word: &str) -> usize {
        let mut best = ((0, false), 0);
        for (at, _) in folded.match_indices(word).take(PASSAGES_MAX) {
            let start = folded.floor_char_boundary(at.saturating_sub(SNIPPET_BEFORE));
            let end = folded.floor_char_boundary(at + SNIPPET - SNIPPET_BEFORE);
            let near = &folded[start..end];
            let found = self.words.iter().filter(|w| near.contains(*w)).count();
            let rank = (found, starts_word(folded, at));
            if rank > best.0 {
                best = (rank, at);
            }
        }
        best.1
    }
}

/// Read the complete lines after `ex.offset`. A last line still being written is
/// left for the next pass.
fn extract_from(path: &Path, format: Format, ex: &mut Extract) {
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
        if format == Format::Copilot {
            if let Some(said) = copilot_subagents::said(line) {
                ex.push(&said);
            }
            continue;
        }
        if let Some((recap, _)) = crate::recap::away_summary(line) {
            ex.push(&recap);
            continue;
        }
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
fn refresh(file: &Source, cached: Option<&Extract>) -> Extract {
    let mut ex = match cached {
        Some(c) if c.mtime == file.mtime && c.size == file.size => return c.clone(),
        Some(c) if c.size < file.size && file.format != Format::Agy => c.clone(),
        _ => Extract::default(),
    };
    if file.format == Format::Agy {
        for said in agy_subagents::said(&file.id) {
            ex.push(&said);
        }
    } else {
        extract_from(&file.path, file.format, &mut ex);
    }
    ex.mtime = file.mtime;
    ex.size = file.size;
    ex
}

fn is_fresh(file: &Source, cache: &HashMap<PathBuf, Extract>) -> bool {
    cache
        .get(&file.path)
        .is_some_and(|c| c.mtime == file.mtime && c.size == file.size)
}

/// Bring the stale files up to date, spread over a few threads.
fn refresh_all(stale: Vec<(&Source, Option<Extract>)>) -> Vec<(PathBuf, Extract)> {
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

/// The words typed one after the other count first, else the rarest word tells how much
/// the conversation is about them ("de" is everywhere).
fn hit_in(id: &str, ex: &Extract, query: &Query) -> Option<Hit> {
    let mut rarest: Option<(usize, &str)> = None;
    let mut starts = usize::MAX;
    for word in &query.words {
        let (mut n, mut at_start) = (0, 0);
        for (at, _) in ex.folded.match_indices(word) {
            n += 1;
            at_start += usize::from(starts_word(&ex.folded, at));
        }
        if n == 0 {
            return None;
        }
        starts = starts.min(at_start);
        if rarest.is_none_or(|(least, _)| n < least) {
            rarest = Some((n, word));
        }
    }
    let (hits, word) = rarest?;
    let places = || ex.folded.match_indices(&query.phrase).map(|(at, _)| at);
    let phrase = places()
        .find(|at| starts_word(&ex.folded, *at))
        .or_else(|| places().next());
    let at = phrase.unwrap_or_else(|| query.best_passage(&ex.folded, word));
    Some(Hit {
        id: id.to_string(),
        hits,
        phrase: phrase.is_some(),
        starts,
        snippet: snippet(&ex.text, unfolded_offset(&ex.text, at)),
    })
}

/// Refresh the cache and return the hits, in the order of `files` (newest first).
fn search_files(files: &[Source], query: &Query) -> Vec<Hit> {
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
    let ids: HashMap<&PathBuf, &str> = files.iter().map(|f| (&f.path, f.id.as_str())).collect();
    let mut hits = Vec::new();
    let mut refreshed = HashSet::new();
    for (path, ex) in refresh_all(stale) {
        hits.extend(ids.get(&path).and_then(|id| hit_in(id, &ex, query)));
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
            hits.extend(hit_in(&f.id, ex, query));
        }
    }
    hits
}

/// Sessions whose messages contain every word of `query` (whatever the case, the accents
/// and the order): the words as typed first, then those
/// at the start of a word, then most hits, then most recently used. Queries shorter than two characters find nothing.
#[tauri::command]
pub async fn search_sessions(query: String, limit: usize) -> Vec<Hit> {
    let Some(query) = Query::new(&query) else {
        return vec![];
    };
    tauri::async_runtime::spawn_blocking(move || {
        let files = sources();
        let order: HashMap<String, usize> = files
            .iter()
            .enumerate()
            .map(|(i, f)| (f.id.clone(), i))
            .collect();
        let mut hits = search_files(&files, &query);
        hits.sort_by_key(|h| {
            (
                std::cmp::Reverse((h.phrase, h.starts, h.hits)),
                order.get(&h.id).copied(),
            )
        });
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

    fn search(text: &str, query: &str) -> Option<Hit> {
        let mut ex = Extract::default();
        ex.push(text);
        hit_in("abc", &ex, &Query::new(query)?)
    }

    #[test]
    fn folds_case_and_accents() {
        assert_eq!(fold("Élan ÀB l’Œuvre"), "elan ab l'oeuvre");
        assert_eq!(fold("se\u{301}curite\u{301}"), "securite");
        assert_eq!(fold("日本 ß"), "日本 ß");
    }

    #[test]
    fn finds_the_place_in_the_original_text() {
        let text = "Œuvre é e\u{301} 日本 Sécurité";
        let at = fold(text).find("securite").unwrap();
        assert!(text[unfolded_offset(text, at)..].starts_with("Sécurité"));
        assert_eq!(unfolded_offset(text, 0), 0);
    }

    #[test]
    fn finds_words_without_accents_in_any_order() {
        assert!(search("La sécurité du réseau", "securite").is_some());
        assert!(search("La securite du reseau", "Sécurité").is_some());
        let hit = search("le menu, puis le bouton", "bouton  menu").unwrap();
        assert!(!hit.phrase);
        assert!(search("le bouton menu", "bouton menu").unwrap().phrase);
        assert!(search("le bouton", "bouton menu").is_none());
        assert!(search("abc", "a").is_none());
        assert!(search("abc", "  ").is_none());
    }

    #[test]
    fn shows_the_passage_with_the_words_together() {
        let text = format!("menu seul {} le menu du bouton", "é ".repeat(300));
        let hit = search(&format!("{text} bouton bouton"), "bouton menu").unwrap();
        assert!(hit.snippet.contains("le menu du bouton"), "{}", hit.snippet);
    }

    #[test]
    fn a_word_counts_more_than_letters_inside_another() {
        let text = format!("dashboard {} neighbour, HBO Max", "é ".repeat(200));
        let hit = search(&text, "hbo").unwrap();
        assert_eq!((hit.hits, hit.starts), (3, 1));
        assert!(hit.snippet.contains("HBO Max"), "{}", hit.snippet);
        assert_eq!(search("a dashboard", "hbo").unwrap().starts, 0);
        assert_eq!(
            search("HBO, l'HBO, dashboard", "board hbo").unwrap().starts,
            0
        );
        let apart = search(&format!("{text} on Amazon"), "amazon hbo").unwrap();
        assert!(!apart.phrase && apart.starts == 1);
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
        let hit = |q| hit_in("abc", &ex, &Query::new(q).unwrap());
        let found = hit("odoo").unwrap();
        assert_eq!((found.id.as_str(), found.hits), ("abc", 3));
        assert_eq!(hit("odoo and").unwrap().hits, 1);
        assert!(hit("zz").is_none());
    }
}
