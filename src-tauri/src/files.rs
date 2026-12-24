//! Files handed to a conversation: mentioned (`@path`) where they are when the sandbox of
//! `odev ai` exposes their folder, as the agents do themselves; else copied into its working
//! folder, once the user agreed. A picture goes inside a chat's message.

use serde::Serialize;
use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};

/// The copies [`add_file`] made, each with the file it came from.
static ADDED: Mutex<Vec<(PathBuf, PathBuf)>> = Mutex::new(Vec::new());

/// A file name Claude Code's `@` mentions read whole: spaces and shell-special
/// characters become `_`.
fn mention_safe(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || "._-+".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let s = s.trim_start_matches('.').to_string();
    if s.is_empty() {
        "file".into()
    } else {
        s
    }
}

/// `dir/name`, or `dir/stem-2.ext`, `dir/stem-3.ext`… when taken by another file.
/// The same file copied twice is reused rather than duplicated.
fn free_path(dir: &Path, name: &str, src: Option<&Path>) -> PathBuf {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    let mut n = 1;
    loop {
        let candidate = if n == 1 {
            dir.join(name)
        } else {
            dir.join(format!("{stem}-{n}{ext}"))
        };
        match fs::metadata(&candidate) {
            Err(_) => return candidate,
            Ok(meta) if meta.is_file() && src.is_some_and(|s| same_content(&candidate, s)) => {
                return candidate
            }
            Ok(_) => n += 1,
        }
    }
}

fn same_content(a: &Path, b: &Path) -> bool {
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(x), Ok(y)) if x.len() == y.len() => fs::read(a).ok() == fs::read(b).ok(),
        _ => false,
    }
}

/// The real path of `src` when the agent can read it where it is: under one of `dirs`, the
/// folders open in its sandbox. None when it cannot, or when an `@"path"` mention cannot hold
/// the name (a quote, a line break: typed in a terminal, it would act as a key).
#[tauri::command]
pub fn file_in_place(src: String, dirs: Vec<String>) -> Result<Option<String>, String> {
    let real = Path::new(&src).canonicalize().map_err(|e| e.to_string())?;
    if !real.is_file() {
        return Err(format!("{src} is not a file"));
    }
    // Named under the folder as it was opened: that is its path in the sandbox, link or not.
    let seen = dirs.iter().map(Path::new).find_map(|d| {
        let below = real.strip_prefix(d.canonicalize().ok()?).ok()?;
        d.is_absolute().then(|| d.join(below))
    });
    Ok(seen
        .and_then(|p| p.to_str().map(str::to_string))
        .filter(|p| !p.contains(|c: char| c == '"' || c.is_control())))
}

/// A file or folder offered while a mention (`@…`) is typed.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    path: String,
    is_dir: bool,
}

const FOUND_MAX: usize = 20;
/// Past this, what was found so far (nearest first): Odoo and its enterprise repository, whole,
/// take about a second.
const FIND_TIME: Duration = Duration::from_millis(1500);

/// The files and folders of `dirs` (the conversation's) that `query` names, best first: part of
/// a name, or a folder then part of a name ("docs/spec"). An ending "/", or nothing, lists.
#[tauri::command]
pub async fn find_files(dirs: Vec<String>, query: String) -> Vec<Found> {
    tauri::async_runtime::spawn_blocking(move || find_in(&dirs, &query))
        .await
        .unwrap_or_default()
}

fn find_in(dirs: &[String], query: &str) -> Vec<Found> {
    let mut from = Vec::new();
    for root in dirs.iter().map(Path::new).filter(|d| d.is_absolute()) {
        // A folder besides the first is mentioned by its full path.
        let Ok(asked) = Path::new(query).strip_prefix(root).or_else(|e| {
            let relative = Path::new(query).is_relative();
            relative.then(|| Path::new(query)).ok_or(e)
        }) else {
            continue;
        };
        if asked
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        {
            continue;
        }
        let list = query.is_empty() || query.ends_with('/') || asked.as_os_str().is_empty();
        let (parent, leaf) = if list {
            (asked, String::new())
        } else {
            let leaf = asked.file_name().unwrap_or_default().to_string_lossy();
            (asked.parent().unwrap_or(asked), leaf.to_lowercase())
        };
        from.push((root.join(parent), leaf));
    }
    let mut found = find_under(from, Instant::now() + FIND_TIME);
    found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.path.cmp(&b.1.path)));
    let mut seen = HashSet::new();
    found
        .into_iter()
        .map(|(_, f)| f)
        .filter(|f| seen.insert(f.path.clone()))
        .take(FOUND_MAX)
        .collect()
}

/// How far a match is: what its name does with the query, its depth, then its length.
type Rank = (u8, usize, usize);

/// For each folder, the names holding its text below it; with no text, what it holds. All of
/// them side by side, nearest first: a huge one does not use up the time of the others.
/// Links are left out: the sandbox may have nothing at their end.
fn find_under(from: Vec<(PathBuf, String)>, until: Instant) -> Vec<(Rank, Found)> {
    let mut found = Vec::new();
    let mut queue: VecDeque<_> = from.into_iter().map(|(d, leaf)| (d, leaf, 0)).collect();
    while let Some((dir, leaf, depth)) = queue.pop_front() {
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            if Instant::now() > until {
                return found;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let hidden = name.starts_with('.') && !leaf.starts_with('.');
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if hidden || kind.is_symlink() || HIDDEN_DIRS.contains(&name.as_str()) {
                continue;
            }
            let low = name.to_lowercase();
            let how = match low.find(&leaf) {
                Some(0) if low == leaf => 0,
                Some(0) => 1,
                Some(_) => 2,
                None => u8::MAX,
            };
            let path = entry.path();
            // A name an `@"path"` mention cannot hold (see file_in_place).
            let text = path.to_str().filter(|p| !p.contains(['"', '\n', '\r']));
            if let (true, Some(text)) = (how != u8::MAX, text) {
                let is_dir = kind.is_dir();
                let path = text.to_string();
                found.push(((how, depth, low.len()), Found { path, is_dir }));
            }
            if kind.is_dir() && !leaf.is_empty() {
                queue.push_back((path, leaf.clone(), depth + 1));
            }
        }
    }
    found
}

/// What the agents read inline; Claude's API refuses an image over 5 MB.
const INLINE_IMAGE_MAX: u64 = 5 * 1024 * 1024;

/// The type of a picture the agents read inline, from its first bytes (a name can lie).
fn image_type(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

/// The picture `src`, as a `data:` URL to send inside a message. None for any other file, or a
/// picture too big for it: those are handed over as files.
#[tauri::command]
pub fn inline_image(src: String) -> Option<String> {
    let meta = fs::metadata(&src).ok()?;
    if !meta.is_file() || meta.len() > INLINE_IMAGE_MAX {
        return None;
    }
    let mut file = fs::File::open(&src).ok()?;
    let mut head = Vec::new();
    file.by_ref().take(12).read_to_end(&mut head).ok()?;
    let mime = image_type(&head)?;
    file.read_to_end(&mut head).ok()?;
    Some(format!("data:{mime};base64,{}", encode_base64(&head)))
}

/// Copy `src` into the folder `dir` and return the name it got there.
#[tauri::command]
pub fn add_file(src: String, dir: String) -> Result<String, String> {
    let src = PathBuf::from(src);
    let dir = PathBuf::from(dir);
    if !src.is_file() {
        return Err(format!("{} is not a file", src.display()));
    }
    refuse_desk_config(&dir)?;
    ensure_dir(&dir)?;
    let name = mention_safe(&src.file_name().unwrap_or_default().to_string_lossy());
    let dest = free_path(&dir, &name, Some(&src));
    if dest.canonicalize().ok() != src.canonicalize().ok() && !dest.exists() {
        fs::copy(&src, &dest).map_err(|e| format!("Could not copy the file: {e}"))?;
        if let Ok(mut added) = ADDED.lock() {
            added.push((dest.clone(), src));
        }
    }
    Ok(dest
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned())
}

/// Remove a copy made by [`add_file`] since Odesk started. Any other file, and a copy changed since,
/// is refused: it may be the only one.
#[tauri::command]
pub fn undo_add_file(path: String) -> Result<(), String> {
    let path = PathBuf::from(path);
    let mut added = ADDED.lock().map_err(|e| e.to_string())?;
    let Some(at) = added.iter().position(|(dest, _)| *dest == path) else {
        return Err(format!("{} was not copied by Odesk", path.display()));
    };
    if !same_content(&path, &added[at].1) {
        return Err(format!("{} was changed since: it is kept", path.display()));
    }
    fs::remove_file(&path).map_err(|e| format!("Could not remove {}: {e}", path.display()))?;
    added.remove(at);
    Ok(())
}

/// Odesk's own settings are never a conversation's folder: a file written there could change them.
fn refuse_desk_config(dir: &Path) -> Result<(), String> {
    if crate::workdir::is_desk_config_path(&dir.to_string_lossy()) {
        return Err(format!("{} holds Odesk's own settings", dir.display()));
    }
    Ok(())
}

/// The folder a new conversation will start in may not exist yet (odev's playground is
/// created on first use): create it, but only inside the home directory.
fn ensure_dir(dir: &Path) -> Result<(), String> {
    if dir.is_dir() {
        return Ok(());
    }
    let home = dirs::home_dir().unwrap_or_default();
    if home.as_os_str().is_empty() || !dir.starts_with(&home) {
        return Err(format!("The folder {} does not exist", dir.display()));
    }
    fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))
}

/// Write `data` (a pasted text or image) as `name` in the folder `dir`, never over an
/// existing file, and return the name it got there.
#[tauri::command]
pub fn write_file(dir: String, name: String, data: Vec<u8>) -> Result<String, String> {
    let dir = PathBuf::from(dir);
    refuse_desk_config(&dir)?;
    ensure_dir(&dir)?;
    let dest = free_path(&dir, &mention_safe(&name), None);
    fs::write(&dest, data).map_err(|e| format!("Could not write the file: {e}"))?;
    Ok(dest
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned())
}

/// The most of a failed commit's or push's output kept for the agent: its end, where the
/// error is.
const GIT_LOG_MAX: usize = 256 * 1024;

/// The git folder of the repository `repo`: `.git` itself, or the folder a linked worktree's
/// `.git` file names. Read by hand: running git here could run the repository's settings.
fn git_dir(repo: &Path) -> Option<PathBuf> {
    let dot = repo.join(".git");
    let meta = fs::symlink_metadata(&dot).ok()?;
    if meta.is_dir() {
        return Some(dot);
    }
    if !meta.is_file() {
        return None;
    }
    let text = fs::read_to_string(&dot).ok()?;
    let dir = text.strip_prefix("gitdir:")?.trim();
    // The `.git` file is the agent's to write: follow it only to a git folder, never to
    // Odesk's settings.
    let dir = repo.join(dir).canonicalize().ok()?;
    let real =
        dir.join("HEAD").is_file() && !crate::workdir::is_desk_config_path(&dir.to_string_lossy());
    real.then_some(dir)
}

fn is_symlink(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

/// The end of `text`, at most `max` bytes, cut on a character boundary.
fn tail(text: &str, max: usize) -> &str {
    let mut start = text.len().saturating_sub(max);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

fn write_git_log_in(repo: &Path, cmd: &str, output: &str) -> Result<PathBuf, String> {
    let name = match cmd {
        "git_commit" => "commit-error.log",
        "git_push" => "push-error.log",
        "git_pull" => "pull-error.log",
        _ => return Err(format!("Unknown command: {cmd}")),
    };
    let dir = git_dir(repo)
        .ok_or_else(|| format!("{} is not a git repository", repo.display()))?
        .join("odesk");
    let dest = dir.join(name);
    // Written where the user did not look: never through a link to somewhere else.
    if is_symlink(&dir) || is_symlink(&dest) {
        return Err(format!("{} is a link", dest.display()));
    }
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    fs::write(&dest, tail(output, GIT_LOG_MAX))
        .map_err(|e| format!("Could not write the file: {e}"))?;
    Ok(dest)
}

/// Save what a failed commit or push said under the repository's git folder, which git never
/// tracks (the log cannot end up in the fix's commit), and return the file's path for the
/// agent to read.
#[tauri::command]
pub fn write_git_log(repo: String, cmd: String, output: String) -> Result<String, String> {
    write_git_log_in(Path::new(&repo), &cmd, &output).map(|p| p.to_string_lossy().into_owned())
}

const PREVIEW_MAX_BYTES: u64 = 8 * 1024 * 1024;
const HIDDEN_DIRS: &[&str] = &[".git", ".claude", "node_modules", "__pycache__", ".venv"];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFile {
    pub name: String,
    pub rel_path: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub mtime: u64,
    pub mime: String,
    pub kind: String,
}

/// (extensions, mime, kind) of the files the panel tells apart; any other is "other".
const KINDS: &[(&[&str], &str, &str)] = &[
    (&["png"], "image/png", "image"),
    (&["jpg", "jpeg"], "image/jpeg", "image"),
    (&["gif"], "image/gif", "image"),
    (&["webp"], "image/webp", "image"),
    (&["svg"], "image/svg+xml", "image"),
    (&["bmp"], "image/bmp", "image"),
    (&["pdf"], "application/pdf", "pdf"),
    (&["csv"], "text/csv", "sheet"),
    (&["xls", "xlsx", "ods"], "application/vnd.ms-excel", "sheet"),
    (&["doc", "docx", "odt", "rtf"], "application/msword", "doc"),
    (
        &["ppt", "pptx", "odp"],
        "application/vnd.ms-powerpoint",
        "slides",
    ),
    (&["md", "txt", "log", "srt", "vtt"], "text/plain", "text"),
    (
        &[
            "json", "xml", "yaml", "yml", "toml", "html", "css", "js", "ts", "py", "rs", "sh",
            "sql",
        ],
        "text/code",
        "code",
    ),
    (
        &["zip", "tar", "gz", "tgz", "7z", "rar"],
        "application/zip",
        "archive",
    ),
    (&["mp4", "m4v"], "video/mp4", "video"),
    (&["webm"], "video/webm", "video"),
    (&["mov"], "video/quicktime", "video"),
    (&["wav"], "audio/wav", "audio"),
    (&["mp3"], "audio/mpeg", "audio"),
    (&["m4a", "aac"], "audio/aac", "audio"),
];

fn mime_and_kind(name: &str, is_dir: bool) -> (&'static str, &'static str) {
    if is_dir {
        return ("inode/directory", "folder");
    }
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    KINDS
        .iter()
        .find(|(exts, ..)| exts.contains(&ext.as_str()))
        .map_or(("application/octet-stream", "other"), |&(_, mime, kind)| {
            (mime, kind)
        })
}

fn confined_path(dir: &str, rel: Option<&str>) -> Result<(PathBuf, PathBuf), String> {
    let root = fs::canonicalize(dir).map_err(|e| format!("Folder unavailable: {e}"))?;
    let target = match rel.map(str::trim).filter(|s| !s.is_empty()) {
        Some(sub) => root.join(sub),
        None => root.clone(),
    };
    let resolved = fs::canonicalize(&target).map_err(|e| format!("Path unavailable: {e}"))?;
    if !resolved.starts_with(&root) {
        return Err("Path escapes workspace folder".into());
    }
    Ok((root, resolved))
}

#[tauri::command]
pub fn list_workspace_files(
    dir: String,
    subpath: Option<String>,
    show_hidden: bool,
) -> Result<Vec<WorkspaceFile>, String> {
    let (root, target) = confined_path(&dir, subpath.as_deref())?;
    let entries = fs::read_dir(&target).map_err(|e| format!("Cannot read folder: {e}"))?;
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !show_hidden && (name.starts_with('.') || HIDDEN_DIRS.contains(&name.as_str())) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let is_dir = meta.is_dir();
        let full = entry.path();
        let rel_path = full
            .strip_prefix(&root)
            .unwrap_or(&full)
            .to_string_lossy()
            .into_owned();
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let (mime, kind) = mime_and_kind(&name, is_dir);
        out.push(WorkspaceFile {
            name,
            rel_path,
            path: full.display().to_string(),
            is_dir,
            size: if is_dir { 0 } else { meta.len() },
            mtime,
            mime: mime.into(),
            kind: kind.into(),
        });
    }
    out.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(out)
}

pub(crate) fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[tauri::command]
pub fn read_file_preview(dir: String, rel_path: String) -> Result<String, String> {
    let (_root, target) = confined_path(&dir, Some(&rel_path))?;
    let meta = fs::metadata(&target).map_err(|e| format!("Cannot read file: {e}"))?;
    if !meta.is_file() {
        return Err("Not a file".into());
    }
    if meta.len() > PREVIEW_MAX_BYTES {
        return Err("Image too large to preview".into());
    }
    let name = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let (mime, kind) = mime_and_kind(name, false);
    if kind != "image" {
        return Err("Not an image".into());
    }
    let bytes = fs::read(&target).map_err(|e| format!("Cannot read file: {e}"))?;
    Ok(format!("data:{mime};base64,{}", encode_base64(&bytes)))
}

/// Files opened in their usual app besides the documents of [`KINDS`]: plain text and media, which
/// that app shows. Left out, though text: what a double click may run (a script) or show with its
/// own code in the browser (html, svg, xml).
const OPENED: &[&str] = &[
    "avif", "cfg", "conf", "css", "diff", "epub", "flac", "heic", "ini", "json", "mkv", "odg",
    "ogg", "opus", "patch", "po", "pot", "rst", "scss", "sql", "tif", "tiff", "toml", "tsv",
    "yaml", "yml",
];

/// Whether `path` is a document its usual app only shows. The agent wrote it: any other (a script,
/// a launcher, an unknown type, a folder, which a macOS app is) is shown in its folder instead.
fn opens_as_document(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let document = !matches!(mime_and_kind(name, false).1, "other" | "code") && ext != "svg";
    fs::metadata(path).is_ok_and(|m| m.is_file()) && (document || OPENED.contains(&ext.as_str()))
}

/// Open a file of the conversation's folder in its usual app; one that is no known document is
/// shown in the file manager instead, and `true` says so.
#[tauri::command]
pub fn open_workspace_file(dir: String, rel_path: String) -> Result<bool, String> {
    let (_root, target) = confined_path(&dir, Some(&rel_path))?;
    if !opens_as_document(&target) {
        return crate::system::reveal_path(target.to_string_lossy().into_owned()).map(|()| true);
    }
    let prog = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Command::new(prog)
        .arg(&target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| false)
        .map_err(|e| format!("{prog}: {e}"))
}

#[tauri::command]
pub fn delete_workspace_file(dir: String, rel_path: String) -> Result<(), String> {
    let (root, target) = confined_path(&dir, Some(&rel_path))?;
    if target == root {
        return Err("Cannot delete workspace root".into());
    }
    let meta = fs::symlink_metadata(&target).map_err(|e| format!("Cannot stat: {e}"))?;
    if meta.is_dir() {
        fs::remove_dir(&target).map_err(|e| format!("Cannot remove folder: {e}"))
    } else {
        fs::remove_file(&target).map_err(|e| format!("Cannot delete file: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_video_files_have_their_kind() {
        assert_eq!(mime_and_kind("demo.mp4", false), ("video/mp4", "video"));
        assert_eq!(mime_and_kind("voice.WAV", false), ("audio/wav", "audio"));
        assert_eq!(mime_and_kind("demo.srt", false).1, "text");
        assert_eq!(mime_and_kind("a.JPEG", false), ("image/jpeg", "image"));
        assert_eq!(mime_and_kind("Makefile", false).1, "other");
        assert_eq!(mime_and_kind("x", true).1, "folder");
    }

    #[test]
    fn only_an_untouched_copy_of_odesk_is_taken_back() {
        let root = std::env::temp_dir().join(format!("odesk-undo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("dest")).unwrap();
        let dir = root.join("dest");
        let copy = |name: &str| {
            fs::write(root.join(name), name).unwrap();
            let src = root.join(name).to_string_lossy().into_owned();
            dir.join(add_file(src, dir.to_string_lossy().into_owned()).unwrap())
        };
        let undo = |p: &Path| undo_add_file(p.to_string_lossy().into_owned());
        let a = copy("a.txt");
        assert!(undo(&a).is_ok() && !a.exists() && root.join("a.txt").exists());
        // Already there with the same content: not a copy of ours.
        fs::write(dir.join("b.txt"), "b.txt").unwrap();
        assert!(undo(&copy("b.txt")).is_err() && dir.join("b.txt").exists());
        let c = copy("c.txt");
        fs::write(&c, "worked on").unwrap();
        assert!(undo(&c).is_err() && c.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_is_read_in_place_only_in_an_open_folder() {
        let root = std::env::temp_dir().join(format!("odesk-inplace-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("open")).unwrap();
        fs::create_dir_all(root.join("open-not")).unwrap();
        let root = root.canonicalize().unwrap();
        let text = |p: PathBuf| p.to_string_lossy().into_owned();
        let of = |file: &str| {
            file_in_place(
                text(root.join(file)),
                vec![text(root.join("open")), String::new()],
            )
        };
        for f in ["open/my note.txt", "open/a\"b.txt", "open-not/x.txt"] {
            fs::write(root.join(f), "x").unwrap();
        }
        let seen = text(root.join("open/my note.txt"));
        assert_eq!(of("open/my note.txt").unwrap(), Some(seen));
        assert_eq!(of("open/a\"b.txt").unwrap(), None);
        assert_eq!(of("open-not/x.txt").unwrap(), None);
        assert!(of("open/none.txt").is_err());
        // A link leading out of the open folder: the sandbox has nothing at its end.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("open-not/x.txt"), root.join("open/l")).unwrap();
            assert_eq!(of("open/l").unwrap(), None);
            // A folder opened through a link keeps the path it was opened by.
            std::os::unix::fs::symlink(root.join("open"), root.join("via")).unwrap();
            let via = file_in_place(
                text(root.join("open/my note.txt")),
                vec![text(root.join("via"))],
            );
            assert_eq!(via.unwrap(), Some(text(root.join("via/my note.txt"))));
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_mention_finds_the_files_of_the_open_folders() {
        let root = std::env::temp_dir().join(format!("odesk-find-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for f in [
            "w/docs/Spec v2.pdf",
            "w/spec.md",
            "w/a/my_spec.txt",
            "w/node_modules/spec.js",
            "w/.env",
            "other/spec.csv",
            "away/spec.md",
        ] {
            fs::create_dir_all(root.join(f).parent().unwrap()).unwrap();
            fs::write(root.join(f), "x").unwrap();
        }
        let dir = |d: &str| root.join(d).to_string_lossy().into_owned();
        let of = |q: &str| -> Vec<String> {
            find_in(&[dir("w"), dir("other")], q)
                .into_iter()
                .map(|f| f.path[root.to_string_lossy().len() + 1..].to_string())
                .collect()
        };
        assert_eq!(
            of("spec"),
            [
                "w/spec.md",
                "other/spec.csv",
                "w/docs/Spec v2.pdf",
                "w/a/my_spec.txt"
            ]
        );
        assert_eq!(of("docs/sp"), ["w/docs/Spec v2.pdf"]);
        assert_eq!(of("docs/"), ["w/docs/Spec v2.pdf"]);
        assert_eq!(of(&format!("{}/sp", dir("other"))), ["other/spec.csv"]);
        assert_eq!(of(""), ["w/a", "w/docs", "w/spec.md", "other/spec.csv"]);
        assert_eq!(of(".en"), ["w/.env"]);
        assert!(of("../away/").is_empty());
        assert!(of(&format!("{}/", dir("away"))).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn only_a_real_picture_goes_inline() {
        let dir = std::env::temp_dir().join(format!("odesk-inline-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let of = |name: &str, bytes: &[u8]| {
            let p = dir.join(name);
            fs::write(&p, bytes).unwrap();
            inline_image(p.to_string_lossy().into_owned())
        };
        assert_eq!(
            of("a.txt", b"\x89PNG\r\n\x1a\nrest of it").unwrap(),
            format!(
                "data:image/png;base64,{}",
                encode_base64(b"\x89PNG\r\n\x1a\nrest of it")
            )
        );
        assert_eq!(of("secret.png", b"not a picture at all"), None);
        assert_eq!(of("short.png", b""), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn git_log_goes_to_the_git_folder() {
        let root = std::env::temp_dir().join(format!("odev-desk-gitlog-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        // The worktree's git folder comes back resolved: macOS's temp folder is behind a link.
        let root = root.canonicalize().unwrap();
        let (repo, wt, other) = (root.join("repo"), root.join("wt"), root.join("other"));
        fs::create_dir_all(repo.join(".git/worktrees/wt")).unwrap();
        fs::write(repo.join(".git/worktrees/wt/HEAD"), "ref: refs/heads/wt\n").unwrap();
        fs::create_dir_all(&wt).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(
            wt.join(".git"),
            format!("gitdir: {}\n", repo.join(".git/worktrees/wt").display()),
        )
        .unwrap();

        let p = write_git_log_in(&repo, "git_push", "\u{1b}boom").unwrap();
        assert_eq!(p, repo.join(".git/odesk/push-error.log"));
        assert_eq!(fs::read_to_string(&p).unwrap(), "\u{1b}boom");
        let p = write_git_log_in(&wt, "git_commit", "hook failed").unwrap();
        assert_eq!(p, repo.join(".git/worktrees/wt/odesk/commit-error.log"));

        assert!(write_git_log_in(&other, "git_push", "x").is_err());
        // A `.git` file naming a folder that is no git folder is not followed.
        fs::write(other.join(".git"), format!("gitdir: {}\n", root.display())).unwrap();
        assert!(write_git_log_in(&other, "git_push", "x").is_err());
        assert!(!root.join("odesk").exists());
        assert!(write_git_log_in(&repo, "git_fetch", "x").is_err());
        #[cfg(unix)]
        {
            let dest = repo.join(".git/odesk/commit-error.log");
            std::os::unix::fs::symlink(other.join("stolen"), &dest).unwrap();
            assert!(write_git_log_in(&repo, "git_commit", "x").is_err());
            assert!(!other.join("stolen").exists());
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_that_could_run_is_not_opened() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("odev-desk-launch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let files = [
            ("devis.pdf", 0o755),
            ("run.desktop", 0o644),
            ("tool", 0o755),
            ("notes.txt", 0o644),
        ];
        for (name, mode) in files {
            fs::write(root.join(name), "x").unwrap();
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(mode)).unwrap();
        }
        assert!(opens_as_document(&root.join("devis.pdf")));
        assert!(!opens_as_document(&root.join("run.desktop")));
        assert!(!opens_as_document(&root.join("tool")));
        assert!(opens_as_document(&root.join("notes.txt")));
        // Unknown, or shown by the browser with its own code: not opened either.
        for name in ["page.html", "logo.svg", "view.xml", "setup.xyz", "a.py"] {
            fs::write(root.join(name), "x").unwrap();
            assert!(!opens_as_document(&root.join(name)), "{name}");
        }
        assert!(!opens_as_document(&root));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tail_keeps_the_end_on_a_char_boundary() {
        assert_eq!(tail("abcdef", 3), "def");
        assert_eq!(tail("ab", 10), "ab");
        assert_eq!(tail("aé", 1), "");
        assert_eq!(tail("aéb", 2), "b");
    }

    #[test]
    fn names_are_mention_safe() {
        assert_eq!(
            mention_safe("Cahier des charges v2.pdf"),
            "Cahier_des_charges_v2.pdf"
        );
        assert_eq!(mention_safe(".env"), "env");
        assert_eq!(mention_safe("devis(1)&co.xlsx"), "devis_1__co.xlsx");
    }

    #[test]
    fn copies_without_overwriting() {
        let root = std::env::temp_dir().join(format!("odev-desk-files-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (a, b, dir) = (root.join("a"), root.join("b"), root.join("conv"));
        for d in [&a, &b, &dir] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(a.join("spec file.txt"), "one").unwrap();
        fs::write(b.join("spec file.txt"), "two").unwrap();
        let d = dir.display().to_string();
        let first = add_file(a.join("spec file.txt").display().to_string(), d.clone()).unwrap();
        let again = add_file(a.join("spec file.txt").display().to_string(), d.clone()).unwrap();
        let other = add_file(b.join("spec file.txt").display().to_string(), d.clone()).unwrap();
        assert_eq!(
            (first.as_str(), again.as_str(), other.as_str()),
            ("spec_file.txt", "spec_file.txt", "spec_file-2.txt")
        );
        assert_eq!(
            fs::read_to_string(dir.join("spec_file-2.txt")).unwrap(),
            "two"
        );
        let w1 = write_file(d.clone(), "texte collé.md".into(), b"a".to_vec()).unwrap();
        let w2 = write_file(d, "texte collé.md".into(), b"a".to_vec()).unwrap();
        assert_eq!(
            (w1.as_str(), w2.as_str()),
            ("texte_collé.md", "texte_collé-2.md")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn lists_workspace_files_and_confines_paths() {
        let root = std::env::temp_dir().join(format!("odev-desk-wsfiles-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join("photo.png"), b"\x89PNG").unwrap();
        fs::write(root.join("notes.md"), "hello").unwrap();
        fs::write(root.join(".secret"), "x").unwrap();

        let dir = root.display().to_string();
        let visible = list_workspace_files(dir.clone(), None, false).unwrap();
        let names: Vec<&str> = visible.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["sub", "notes.md", "photo.png"]);
        assert_eq!(visible[2].kind, "image");

        let all = list_workspace_files(dir.clone(), None, true).unwrap();
        assert!(all.iter().any(|f| f.name == ".secret"));
        assert!(list_workspace_files(dir.clone(), Some("..".into()), false).is_err());

        let preview = read_file_preview(dir.clone(), "photo.png".into()).unwrap();
        assert!(preview.starts_with("data:image/png;base64,"));
        assert!(read_file_preview(dir, "notes.md".into()).is_err());

        let _ = fs::remove_dir_all(&root);
    }
}
