//! Google Drive workspace sync via `rclone`.
//!
//! Workspaces stay real local folders under the user's Projects directory (so `bwrap`, `seatbelt`,
//! Claude memory and secret scanning work normally without FUSE/GVFS), while Odesk keeps a link
//! to a Google Drive folder in `~/.config/odev-desk/drive-links.json` and runs explicit Pull /
//! Push / Sync commands on the host.

pub(crate) mod check;

use crate::config::{desk_dir, write_private};
use crate::workdir;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SYNC_EXCLUDES: &[&str] = &[
    ".git/**",
    ".claude/**",
    "node_modules/**",
    "__pycache__/**",
    ".venv/**",
    ".DS_Store",
    ".env",
    ".env.*",
    "*.pem",
    "*.key",
    // The agents' own folders and settings: neither shared nor brought in from the Drive.
    ".agents/**",
    ".gemini/**",
    ".copilot/**",
    ".opencode/**",
    ".mcp.json",
    // Private keys and credentials saved under other names.
    "id_rsa*",
    "id_ecdsa*",
    "id_ed25519*",
    "*.p12",
    "*.pfx",
    "*credentials*.json",
];
/// Videos and sound recordings: heavy, and the AIs cannot read them. They stay on Drive until the
/// user asks for one.
const MEDIA: &[&str] = &[
    "mp4", "m4v", "mov", "avi", "mkv", "webm", "wmv", "flv", "mpg", "mpeg", "3gp", "m2ts", "ogv",
    "mp3", "wav", "m4a", "aac", "flac", "ogg", "oga", "opus", "wma", "aiff", "amr",
];
/// Past either, the user is asked first: nobody knows how much is a lot for their project.
const MANY_FILES: u64 = 200;
const MANY_BYTES: u64 = 250 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveLink {
    pub remote: String,
    pub folder_id: String,
    pub name: String,
    pub url: String,
    pub last_sync: u64,
    /// What each Drive file was (md5, or size and date for a Google Doc) the last time it was
    /// level with this workspace's copy: a file that differs from it changed on Drive since.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub remote_state: BTreeMap<String, String>,
    /// The md5 of each local file the last time it was level with Drive. `None` for a link made
    /// by an older version: a local file then counts as changed when dated after the last sync.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_state: Option<BTreeMap<String, String>>,
    /// Files edited both here and on Drive: the local copy is kept, Drive's version is saved
    /// beside it, and neither is sent until the user deletes that copy (theirs then wins).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub conflicts: BTreeMap<String, DriveConflict>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveConflict {
    /// Where Drive's version was saved, from the workspace's root.
    pub copy: String,
    /// Drive's version saved there (its stamp): a later change on Drive refreshes the copy.
    pub seen: String,
}

/// One file of an `rclone lsjson` listing.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    md5: Option<String>,
    stamp: String,
    mtime: i64,
    /// 0 for a Google Doc, which has none until it is exported.
    size: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveStatus {
    pub rclone_available: bool,
    /// The command that installs rclone, when it is missing and Odesk knows how.
    pub install: Option<String>,
    pub remotes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveFolder {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveLinkResult {
    pub path: String,
    pub link: DriveLink,
}

/// What a Drive folder holds: what comes here, and the videos and recordings that stay there.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveSize {
    files: u64,
    bytes: u64,
    media: u64,
}

impl DriveSize {
    fn of(files: &Files) -> Self {
        let mut size = DriveSize::default();
        for (path, e) in files {
            if is_media(path) {
                size.media += 1;
            } else {
                size.files += 1;
                size.bytes += e.size;
            }
        }
        size
    }

    fn is_a_lot(&self) -> bool {
        self.files > MANY_FILES || self.bytes > MANY_BYTES
    }
}

/// The answer to a link: made (`done`), or not yet because the folder is large and the user has
/// not agreed to it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveLinkAnswer {
    done: Option<DriveLinkResult>,
    size: DriveSize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveSyncResult {
    pub link: DriveLink,
    pub downloaded: usize,
    pub uploaded: usize,
    /// Deleted here or on Drive because the other side deleted it.
    pub removed: usize,
    /// Edited on both sides by this run: Drive's version was saved beside the local copy.
    pub new_conflicts: usize,
}

fn links_file() -> PathBuf {
    desk_dir().join("drive-links.json")
}

fn load_links() -> BTreeMap<String, DriveLink> {
    let Ok(text) = fs::read_to_string(links_file()) else {
        return BTreeMap::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn save_links(links: &BTreeMap<String, DriveLink>) -> Result<(), String> {
    let json = serde_json::to_string_pretty(links).map_err(|e| e.to_string())?;
    write_private(&links_file(), &json).map_err(|e| e.to_string())
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Extract a Google Drive folder ID from a Drive URL or a raw ID string.
pub(crate) fn extract_folder_id(input: &str) -> Option<String> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(idx) = s.find("/folders/") {
        let rest = &s[idx + "/folders/".len()..];
        let id: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        return (!id.is_empty()).then_some(id);
    }
    if let Some(idx) = s.find("id=") {
        let rest = &s[idx + 3..];
        let id: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        return (!id.is_empty()).then_some(id);
    }
    let valid_raw = s.len() >= 10
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    valid_raw.then(|| s.to_string())
}

/// The top of someone's Drive or of a shared drive ("root", or Google's `0A…` ids; folders have
/// others): syncing it would bring every client and project here.
fn is_drive_root(folder_id: &str) -> bool {
    folder_id == "root" || folder_id.starts_with("0A")
}

/// A remote name as rclone allows it: letters, digits, `_ - . + @` and spaces, not starting with
/// `-` or a space. Anything else (`:local:`, a path, a leading `-`) would make rclone read
/// another backend or an option.
fn checked_remote(remote: &str) -> Result<String, String> {
    let name = remote.trim().trim_end_matches(':');
    let valid = !name.is_empty()
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || "_-.+@ ".contains(c));
    if valid {
        Ok(name.to_string())
    } else {
        Err("Invalid remote name".into())
    }
}

/// The names and kinds of rclone's accounts, `None` without rclone.
fn all_remotes() -> Option<Result<Vec<(String, String)>, String>> {
    let out = Command::new("rclone")
        .args(["listremotes", "--long"])
        .output()
        .ok()?;
    if !out.status.success() {
        return Some(Err(
            "rclone's settings could not be read. Are they protected by a password?".into(),
        ));
    }
    Some(Ok(parse_remotes(&String::from_utf8_lossy(&out.stdout))))
}

/// The lines of `rclone listremotes --long`, "name: kind", then a description in later versions.
fn parse_remotes(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let (name, more) = line.split_once(':')?;
            let kind = more.split_whitespace().next()?;
            Some((name.trim().to_string(), kind.to_string()))
        })
        .collect()
}

/// A name no account has: creating one under a name already used would replace it.
fn free_remote_name(taken: &[(String, String)]) -> String {
    let free = |name: &String| !taken.iter().any(|(n, _)| n == name);
    std::iter::once("odesk-gdrive".to_string())
        .chain((2..).map(|n| format!("odesk-gdrive-{n}")))
        .find(free)
        .unwrap_or_default()
}

fn run_rclone(args: &[String]) -> Result<String, String> {
    run_rclone_with(args, None)
}

/// `rclone` with `input` on its standard input (the list of `--files-from-raw -`).
fn run_rclone_with(args: &[String], input: Option<&str>) -> Result<String, String> {
    let mut child = Command::new("rclone")
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("rclone failed to start: {e}"))?;
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| format!("rclone failed to start: {e}"))?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        let msg = stderr.trim();
        return Err(if msg.is_empty() {
            format!("rclone exited with {}", out.status)
        } else {
            msg.lines().last().unwrap_or(msg).to_string()
        });
    }
    Ok(if stdout.trim().is_empty() {
        stderr.trim().to_string()
    } else {
        stdout.trim().to_string()
    })
}

/// The files of `target` (a local folder, or `remote:` with its `extra` args), by path.
fn list_entries(target: &str, extra: &[String]) -> Result<BTreeMap<String, Entry>, String> {
    let mut args: Vec<String> = [
        "lsjson",
        "-R",
        "--files-only",
        "--hash",
        "--hash-type",
        "md5",
    ]
    .map(String::from)
    .to_vec();
    args.push(target.into());
    args.extend_from_slice(extra);
    args.extend(exclude_args());
    parse_entries(&run_rclone(&args)?)
}

fn parse_entries(raw: &str) -> Result<BTreeMap<String, Entry>, String> {
    let items: Vec<serde_json::Value> =
        serde_json::from_str(raw).map_err(|e| format!("Invalid rclone output: {e}"))?;
    let mut out = BTreeMap::new();
    for it in items {
        let Some(path) = it["Path"].as_str() else {
            continue;
        };
        let md5 = it["Hashes"]["md5"]
            .as_str()
            .filter(|h| !h.is_empty())
            .map(str::to_string);
        let modtime = it["ModTime"].as_str().unwrap_or_default();
        let stamp = md5
            .clone()
            .unwrap_or_else(|| format!("{}@{modtime}", it["Size"]));
        let mtime = chrono::DateTime::parse_from_rfc3339(modtime)
            .map(|d| d.timestamp())
            .unwrap_or(0);
        let entry = Entry {
            md5,
            stamp,
            mtime,
            size: it["Size"].as_u64().unwrap_or(0),
        };
        out.insert(path.to_string(), entry);
    }
    Ok(out)
}

type Files = BTreeMap<String, Entry>;

/// Which way a run may move files: Pull only brings Drive's changes, Push only sends the local
/// ones, Sync does both, deletions included. A file edited on both sides is handled the same
/// way by all three, so that none of them ever erases someone's edit.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Way {
    Pull,
    Push,
    Both,
}

impl Way {
    fn parse(mode: &str) -> Result<Self, String> {
        match mode {
            "pull" => Ok(Way::Pull),
            "push" => Ok(Way::Push),
            "sync" | "bisync" => Ok(Way::Both),
            _ => Err(format!("Unknown sync mode: {mode}")),
        }
    }

    fn allows(self, act: Act) -> bool {
        match act {
            Act::Download => self != Way::Push,
            Act::Upload => self != Way::Pull,
            Act::DeleteHere | Act::DeleteThere => self == Way::Both,
            Act::Keep | Act::SaveCopy => true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Act {
    Keep,
    Download,
    Upload,
    DeleteHere,
    DeleteThere,
    /// Edited on both sides: Drive's version is saved beside the local copy.
    SaveCopy,
}

/// What a run does, file by file (paths from the workspace's root).
#[derive(Debug, Default, PartialEq)]
struct Plan {
    download: Vec<String>,
    upload: Vec<String>,
    delete_here: Vec<String>,
    delete_there: Vec<String>,
    save_copy: Vec<String>,
    /// Conflicts whose two sides are now the same: their copy goes.
    settled: Vec<String>,
    /// Changed, but not this way (a Pull leaves local edits): they still count as changed.
    left: Vec<String>,
    /// Videos and recordings that are only on Drive, and stay there.
    held: Vec<String>,
}

fn is_media(path: &str) -> bool {
    let ext = Path::new(path).extension().and_then(|e| e.to_str());
    ext.is_some_and(|e| MEDIA.contains(&e.to_ascii_lowercase().as_str()))
}

fn local_changed(link: &DriveLink, path: &str, now: Option<&Entry>) -> bool {
    match &link.local_state {
        Some(base) => base.get(path).map(String::as_str) != now.and_then(|e| e.md5.as_deref()),
        None => now.is_some_and(|e| e.mtime > link.last_sync as i64),
    }
}

fn remote_changed(link: &DriveLink, path: &str, now: Option<&Entry>) -> bool {
    if link.remote_state.is_empty() {
        return now.is_some_and(|e| e.mtime > link.last_sync as i64);
    }
    link.remote_state.get(path) != now.map(|e| &e.stamp)
}

fn same_content(here: Option<&Entry>, there: Option<&Entry>) -> bool {
    matches!((here, there), (Some(h), Some(t)) if t.md5.is_some() && h.md5 == t.md5)
}

/// What to do with one file, from what changed on each side since the last sync. Nothing is
/// lost: a file deleted on one side and edited on the other comes back, one edited on both
/// keeps both versions.
fn decide(here: Option<&Entry>, there: Option<&Entry>, lc: bool, rc: bool) -> Act {
    if same_content(here, there) {
        return Act::Keep;
    }
    match (here, there) {
        (None, None) => Act::Keep,
        (Some(_), None) if rc && !lc => Act::DeleteHere,
        (Some(_), None) => Act::Upload,
        (None, Some(_)) if lc && !rc => Act::DeleteThere,
        (None, Some(_)) => Act::Download,
        (Some(_), Some(t)) => match (lc, rc) {
            (true, false) => Act::Upload,
            (false, true) => Act::Download,
            // A Google Doc has no md5 to compare its local export with.
            (false, false) if t.md5.is_none() => Act::Keep,
            _ => Act::SaveCopy,
        },
    }
}

fn plan(link: &DriveLink, way: Way, local: &Files, remote: &Files) -> Plan {
    let mut plan = Plan::default();
    let mut paths: BTreeSet<&str> = local
        .keys()
        .chain(remote.keys())
        .map(String::as_str)
        .collect();
    paths.extend(link.remote_state.keys().map(String::as_str));
    paths.extend(
        link.local_state
            .iter()
            .flat_map(|b| b.keys().map(String::as_str)),
    );
    for path in paths {
        let (here, there) = (local.get(path), remote.get(path));
        if let Some(c) = link.conflicts.get(path) {
            if same_content(here, there) {
                plan.settled.push(path.into());
            } else if there.is_some_and(|t| t.stamp != c.seen) {
                plan.save_copy.push(path.into());
            }
            continue;
        }
        // Even one that was here: deleting it makes room on this computer, and never deletes it
        // on Drive.
        if here.is_none() && there.is_some() && is_media(path) {
            plan.held.push(path.into());
            continue;
        }
        let act = decide(
            here,
            there,
            local_changed(link, path, here),
            remote_changed(link, path, there),
        );
        let list = match act {
            _ if !way.allows(act) => &mut plan.left,
            Act::Keep => continue,
            Act::Download => &mut plan.download,
            Act::Upload => &mut plan.upload,
            Act::DeleteHere => &mut plan.delete_here,
            Act::DeleteThere => &mut plan.delete_there,
            Act::SaveCopy => &mut plan.save_copy,
        };
        list.push(path.into());
    }
    plan
}

/// A path rclone gave that stays inside the workspace and fits on one line of a file list.
fn safe_rel(path: &str) -> bool {
    !path.contains(['\n', '\r', '\\'])
        && path
            .split('/')
            .all(|c| !c.is_empty() && c != "." && c != "..")
}

/// The name, from what the user reads, of the copy holding Drive's version of a file.
fn copy_label(label: Option<String>) -> String {
    let clean: String = label
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control() && !"/\\:*?\"<>|".contains(*c))
        .take(60)
        .collect();
    match clean.trim() {
        "" => "Google Drive version".into(),
        s => s.into(),
    }
}

/// `dir/name (label).ext` beside `path`, or `(label 2)`… when that name is taken.
fn copy_name(path: &str, label: &str, taken: impl Fn(&str) -> bool) -> String {
    let (dir, file) = match path.rsplit_once('/') {
        Some((d, f)) => (format!("{d}/"), f),
        None => (String::new(), path),
    };
    let (stem, ext) = match file.rfind('.') {
        Some(i) if i > 0 => file.split_at(i),
        _ => (file, ""),
    };
    let mut n = 1;
    loop {
        let suffix = if n == 1 {
            String::new()
        } else {
            format!(" {n}")
        };
        let name = format!("{dir}{stem} ({label}{suffix}){ext}");
        if !taken(&name) {
            return name;
        }
        n += 1;
    }
}

fn drive_args(link: &DriveLink) -> Vec<String> {
    vec!["--drive-root-folder-id".into(), link.folder_id.clone()]
}

fn exclude_args() -> Vec<String> {
    let mut args = Vec::with_capacity(SYNC_EXCLUDES.len() * 2);
    for pat in SYNC_EXCLUDES {
        args.push("--exclude".into());
        args.push((*pat).into());
    }
    args
}

/// Written both ways, "*.mp4" and "*.MP4": rclone tells them apart, and only its later versions
/// can be told not to for one pattern.
fn media_exclude_args() -> Vec<String> {
    MEDIA
        .iter()
        .flat_map(|ext| [ext.to_string(), ext.to_uppercase()])
        .flat_map(|ext| ["--exclude".to_string(), format!("*.{ext}")])
        .collect()
}

fn drive_status() -> DriveStatus {
    let remotes = all_remotes();
    let install = match remotes {
        Some(_) => None,
        None => crate::system::fix_of("rclone").map(crate::trust::issue),
    };
    DriveStatus {
        rclone_available: remotes.is_some(),
        install,
        remotes: remotes
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, kind)| kind == "drive")
            .map(|(name, _)| name)
            .collect(),
    }
}

/// Off the main thread, which draws the window: rclone takes a while to start.
#[tauri::command]
pub async fn gdrive_status() -> Result<DriveStatus, String> {
    tauri::async_runtime::spawn_blocking(drive_status)
        .await
        .map_err(|e| e.to_string())
}

fn given(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// The rclone configuration `text` with the secret of the remote `name`; `None` when that remote
/// is not in it (an encrypted configuration).
fn with_secret(text: &str, name: &str, secret: &str) -> Option<String> {
    let title = format!("[{name}]");
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let at = lines.iter().position(|l| l.trim() == title)?;
    lines.insert(at + 1, format!("client_secret = {secret}"));
    Some(lines.join("\n") + "\n")
}

/// Set by "Cancel" while rclone waits for the user in the browser.
static SIGN_IN_STOP: AtomicBool = AtomicBool::new(false);
/// A sign-in left there is over.
const SIGN_IN_MAX: Duration = Duration::from_secs(10 * 60);

/// Run rclone while the user signs in: it waits for them for as long as it takes, so it is stopped
/// when they give up. Whether it went to its end.
fn run_sign_in(args: &[String]) -> Result<bool, String> {
    let mut child = Command::new("rclone")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("rclone failed to start: {e}"))?;
    let since = Instant::now();
    while child.try_wait().map_err(|e| e.to_string())?.is_none() {
        if SIGN_IN_STOP.load(Ordering::Relaxed) || since.elapsed() > SIGN_IN_MAX {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(true);
    }
    let said = String::from_utf8_lossy(&out.stderr);
    Err(said
        .trim()
        .lines()
        .last()
        .unwrap_or("rclone failed")
        .to_string())
}

/// Create the Google Drive remote `name`, the user signing in in the browser. The secret is
/// written in rclone's own file, never given on its command line, which every user of the
/// computer can read while it runs.
fn create_remote(name: &str, id: Option<&str>, secret: Option<&str>) -> Result<bool, String> {
    let words = |list: &[&str]| -> Vec<String> { list.iter().map(|w| w.to_string()).collect() };
    let mut create = words(&["config", "create", name, "drive", "scope", "drive"]);
    if let Some(id) = id {
        create.extend(words(&["client_id", id]));
    }
    let Some(secret) = secret else {
        return run_sign_in(&create);
    };
    if secret.chars().any(char::is_control) {
        return Err("This secret holds characters it should not: copy it again.".into());
    }
    // Only written down, without the sign-in, which needs the secret.
    create.push("--non-interactive".into());
    run_rclone(&create)?;
    let said = run_rclone(&words(&["config", "file"]))?;
    let file = said.lines().last().unwrap_or_default().trim();
    // Where it really is, when it is a link: the link stays one.
    let file = fs::canonicalize(file).map_err(|e| format!("{file}: {e}"))?;
    let text = fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let text = with_secret(&text, name, secret).ok_or(
        "rclone's settings are protected by a password: add this account in a terminal, with \
         \"rclone config\".",
    )?;
    crate::config::write_private(&file, &text)?;
    run_sign_in(&words(&["config", "update", name]))
}

/// Add a Google Drive account; given up, the accounts are as they were.
#[tauri::command]
pub async fn gdrive_connect(
    client_id: Option<String>,
    client_secret: Option<String>,
) -> Result<DriveStatus, String> {
    SIGN_IN_STOP.store(false, Ordering::Relaxed);
    tauri::async_runtime::spawn_blocking(move || {
        let taken = all_remotes().ok_or("rclone is not installed.")??;
        let name = free_remote_name(&taken);
        let made = create_remote(&name, given(&client_id), given(&client_secret));
        if !matches!(made, Ok(true)) {
            // Nothing had this name before: only the account half made goes.
            let _ = run_rclone(&["config".into(), "delete".into(), name]);
        }
        made.map(|_| drive_status())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn gdrive_connect_cancel() {
    SIGN_IN_STOP.store(true, Ordering::Relaxed);
}

#[derive(Deserialize)]
struct RcloneEntry {
    #[serde(rename = "ID", alias = "id", default)]
    id: String,
    #[serde(rename = "Name", alias = "name", default)]
    name: String,
}

#[tauri::command]
pub async fn gdrive_list_folders(
    remote: String,
    scope: Option<String>,
    parent_id: Option<String>,
) -> Result<Vec<DriveFolder>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let remote_spec = format!("{}:", checked_remote(&remote)?);
        let pid = parent_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let scope = scope.as_deref().unwrap_or("my_drive");
        let args = if pid.is_none() && scope == "shared_drives" {
            vec!["backend".into(), "drives".into(), remote_spec]
        } else {
            let mut a = vec![
                "lsjson".into(),
                "--dirs-only".into(),
                "--no-modtime".into(),
                "--no-mimetype".into(),
                remote_spec,
            ];
            if let Some(id) = pid {
                a.push("--drive-root-folder-id".into());
                a.push(id);
            } else if scope == "shared_with_me" {
                a.push("--drive-shared-with-me".into());
            }
            a
        };
        let raw = run_rclone(&args)?;
        let entries: Vec<RcloneEntry> =
            serde_json::from_str(&raw).map_err(|e| format!("Invalid rclone output: {e}"))?;
        let mut folders: Vec<DriveFolder> = entries
            .into_iter()
            .filter(|e| !e.id.is_empty() && !e.name.is_empty())
            .map(|e| DriveFolder {
                id: e.id,
                name: e.name,
            })
            .collect();
        folders.sort_by_key(|a| a.name.to_lowercase());
        Ok(folders)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn is_empty_dir(path: &str) -> bool {
    fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
}

/// The local folder of the Drive folder `folder_id`: the one already linked to it, else a new one
/// named after it. Never one that holds something else: two clients both have a "Documents", and
/// the next sync would send the files of one to the Drive of the other.
fn workspace_for(
    projects_dir: Option<String>,
    name: &str,
    folder_id: &str,
    links: &BTreeMap<String, DriveLink>,
) -> Result<String, String> {
    for n in 1..100 {
        let folder = match n {
            1 => name.to_string(),
            _ => format!("{name} {n}"),
        };
        let path = workdir::create_conv_folder(projects_dir.clone(), Some(folder))?;
        let free = match links.get(&path) {
            Some(link) => link.folder_id == folder_id,
            None => is_empty_dir(&path),
        };
        if free {
            return Ok(path);
        }
    }
    Err(format!("Too many folders are already named “{name}”."))
}

/// Bring the Drive folder of `link`, holding `remote` when it was listed `at`, in a folder of its own, and keep the link. One already here is
/// only brought up to date: what was changed in it stays.
fn link_now(
    projects_dir: Option<String>,
    mut link: DriveLink,
    at: Instant,
    remote: &Files,
    label: &str,
) -> Result<DriveLinkResult, String> {
    let mut links = load_links();
    let path = workspace_for(projects_dir, &link.name, &link.folder_id, &links)?;
    if let Some(known) = links.remove(&path) {
        let link = sync_now(&path, known, Way::Pull, label)?.link;
        return Ok(DriveLinkResult { path, link });
    }
    // Kept before the files arrive: if that stops halfway, the same folder is completed next time.
    links.insert(path.clone(), link.clone());
    save_links(&links)?;
    let mut args = vec!["copy".into(), format!("{}:", link.remote), path.clone()];
    args.extend(drive_args(&link));
    args.extend(exclude_args());
    args.extend(media_exclude_args());
    run_rclone(&args)?;
    let mut local = list_entries(&path, &[])?;
    local.retain(|p, _| safe_rel(p));
    // As listed before the copy: what changed on Drive meanwhile comes with the next sync.
    record_state(&mut link, &local, remote, &BTreeSet::new());
    check::remember(&path, &link, at, remote);
    let mut links = load_links();
    links.insert(path.clone(), link.clone());
    save_links(&links)?;
    Ok(DriveLinkResult { path, link })
}

/// Link a Drive folder to a local one. A large folder is only brought here once `accepted`.
#[tauri::command]
pub async fn gdrive_link_workspace(
    projects_dir: Option<String>,
    remote: String,
    folder_input: String,
    name: Option<String>,
    label: Option<String>,
    accepted: bool,
) -> Result<DriveLinkAnswer, String> {
    let folder_id = extract_folder_id(&folder_input)
        .ok_or("Enter a valid Google Drive folder URL or folder ID.")?;
    if is_drive_root(&folder_id) {
        return Err("This link is a whole Drive, with everything in it. Open the project's folder in Google Drive and paste its link instead.".into());
    }
    let ws_name = name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("drive-{}", &folder_id[..folder_id.len().min(8)]));
    let remote = checked_remote(&remote)?;
    tauri::async_runtime::spawn_blocking(move || {
        let link = DriveLink {
            url: format!("https://drive.google.com/drive/folders/{folder_id}"),
            remote,
            folder_id,
            name: ws_name,
            last_sync: now_secs(),
            remote_state: BTreeMap::new(),
            local_state: None,
            conflicts: BTreeMap::new(),
        };
        let at = Instant::now();
        let files = remote_files(&link)?;
        let size = DriveSize::of(&files);
        let done = match size.is_a_lot() && !accepted {
            true => None,
            false => Some(link_now(
                projects_dir,
                link,
                at,
                &files,
                &copy_label(label),
            )?),
        };
        Ok(DriveLinkAnswer { done, size })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn gdrive_get_link(dir: String) -> Option<DriveLink> {
    let canonical = fs::canonicalize(&dir)
        .map(|p| p.display().to_string())
        .unwrap_or(dir);
    load_links().remove(&canonical)
}

#[tauri::command]
pub fn gdrive_unlink(dir: String) -> Result<(), String> {
    let canonical = fs::canonicalize(&dir)
        .map(|p| p.display().to_string())
        .unwrap_or(dir);
    let mut links = load_links();
    links.remove(&canonical);
    save_links(&links)
}

/// Both sides as they are now become the last state seen, except for the files a run left
/// different on purpose (`keep`): conflicts, and the changes a Pull or a Push does not carry.
fn record_state(link: &mut DriveLink, local: &Files, remote: &Files, keep: &BTreeSet<String>) {
    let mut local_state = link.local_state.take().unwrap_or_default();
    local_state.retain(|p, _| keep.contains(p));
    link.remote_state.retain(|p, _| keep.contains(p));
    for (path, e) in local.iter().filter(|(p, _)| !keep.contains(*p)) {
        if let Some(md5) = &e.md5 {
            local_state.insert(path.clone(), md5.clone());
        }
    }
    for (path, e) in remote.iter().filter(|(p, _)| !keep.contains(*p)) {
        link.remote_state.insert(path.clone(), e.stamp.clone());
    }
    link.local_state = Some(local_state);
}

/// Both sides' files, without the copies of Drive's versions (never sent) and the paths that
/// could leave the workspace.
fn listings(link: &DriveLink, dir: &str) -> Result<(Files, Files), String> {
    let copies: BTreeSet<&str> = link.conflicts.values().map(|c| c.copy.as_str()).collect();
    let mut local = list_entries(dir, &[])?;
    local.retain(|p, _| safe_rel(p) && !copies.contains(p.as_str()));
    Ok((local, remote_files(link)?))
}

fn remote_files(link: &DriveLink) -> Result<Files, String> {
    let mut remote = list_entries(&format!("{}:", link.remote), &drive_args(link))?;
    remote.retain(|p, _| safe_rel(p));
    Ok(remote)
}

/// The conflict on `path` ends with the local file as the one to keep: it counts as changed
/// here and Drive as last seen with the version its copy holds. The next sync sends it, unless
/// Drive changed again since the copy was saved (then it is a new conflict).
fn settle(link: &mut DriveLink, path: &str) -> Option<DriveConflict> {
    let c = link.conflicts.remove(path)?;
    link.remote_state.insert(path.into(), c.seen.clone());
    if let Some(base) = link.local_state.as_mut() {
        base.remove(path);
    }
    Some(c)
}

/// A copy of Drive's version the user deleted settles its conflict their way.
fn release_dropped_copies(link: &mut DriveLink, root: &Path) {
    let dropped: Vec<String> = link
        .conflicts
        .iter()
        .filter(|(_, c)| !root.join(&c.copy).exists())
        .map(|(p, _)| p.clone())
        .collect();
    for path in dropped {
        settle(link, &path);
    }
}

/// `rclone <head>` on the `files` only, given on its standard input. rclone takes no other
/// filter with such a list: the files come from listings that already left the excluded out.
fn rclone_files(link: &DriveLink, head: Vec<String>, files: &[String]) -> Result<(), String> {
    if files.is_empty() {
        return Ok(());
    }
    let mut args = head;
    args.extend(["--files-from-raw".into(), "-".into()]);
    args.extend(drive_args(link));
    let list: String = files.iter().map(|p| format!("/{p}\n")).collect();
    run_rclone_with(&args, Some(&list)).map(|_| ())
}

/// Drive's version of `path` saved beside the local copy, under a name no file uses.
fn save_copy(
    link: &mut DriveLink,
    root: &Path,
    path: &str,
    remote: &Files,
    label: &str,
) -> Result<(), String> {
    let Some(there) = remote.get(path) else {
        return Ok(());
    };
    let copy = match link.conflicts.get(path) {
        Some(c) => c.copy.clone(),
        None => copy_name(path, label, |c| {
            root.join(c).exists() || remote.contains_key(c)
        }),
    };
    let mut args = vec![
        "copyto".into(),
        format!("{}:{path}", link.remote),
        root.join(&copy).display().to_string(),
        "--ignore-times".into(),
    ];
    args.extend(drive_args(link));
    run_rclone(&args)?;
    let seen = there.stamp.clone();
    link.conflicts
        .insert(path.into(), DriveConflict { copy, seen });
    Ok(())
}

fn carry_out(
    link: &mut DriveLink,
    root: &Path,
    plan: &Plan,
    remote: &Files,
    label: &str,
) -> Result<(), String> {
    let (here, there) = (root.display().to_string(), format!("{}:", link.remote));
    let copy = |from: &str, to: &str| {
        vec![
            "copy".into(),
            from.into(),
            to.into(),
            "--ignore-times".into(),
        ]
    };
    rclone_files(link, copy(&there, &here), &plan.download)?;
    rclone_files(link, copy(&here, &there), &plan.upload)?;
    // Drive keeps what it deletes in its trash.
    rclone_files(
        link,
        vec!["delete".into(), there.clone()],
        &plan.delete_there,
    )?;
    // Only files left unchanged here since the last sync: their content is in Drive's trash.
    for path in &plan.delete_here {
        fs::remove_file(root.join(path)).map_err(|e| format!("{path}: {e}"))?;
    }
    for path in &plan.save_copy {
        save_copy(link, root, path, remote, label)?;
    }
    for path in &plan.settled {
        if let Some(c) = link.conflicts.remove(path) {
            let _ = fs::remove_file(root.join(c.copy));
        }
    }
    Ok(())
}

fn sync_now(
    dir: &str,
    mut link: DriveLink,
    way: Way,
    label: &str,
) -> Result<DriveSyncResult, String> {
    checked_remote(&link.remote)?;
    let root = Path::new(dir);
    release_dropped_copies(&mut link, root);
    let (local, remote) = listings(&link, dir)?;
    let plan = plan(&link, way, &local, &remote);
    let new_conflicts = plan
        .save_copy
        .iter()
        .filter(|p| !link.conflicts.contains_key(*p))
        .count();
    carry_out(&mut link, root, &plan, &remote, label)?;
    let at = Instant::now();
    let (local, remote) = listings(&link, dir)?;
    check::remember(dir, &link, at, &remote);
    let keep: BTreeSet<String> = plan
        .left
        .iter()
        .chain(link.conflicts.keys())
        .cloned()
        .collect();
    record_state(&mut link, &local, &remote, &keep);
    link.last_sync = now_secs();
    let mut links = load_links();
    links.insert(dir.to_string(), link.clone());
    save_links(&links)?;
    Ok(DriveSyncResult {
        link,
        downloaded: plan.download.len(),
        uploaded: plan.upload.len(),
        removed: plan.delete_here.len() + plan.delete_there.len(),
        new_conflicts,
    })
}

/// The real path of `dir` and its link to Drive, if it has one.
fn link_of(dir: String) -> Option<(String, DriveLink)> {
    let canonical = fs::canonicalize(&dir)
        .map(|p| p.display().to_string())
        .unwrap_or(dir);
    let link = load_links().remove(&canonical)?;
    Some((canonical, link))
}

fn linked(dir: String) -> Result<(String, DriveLink), String> {
    link_of(dir).ok_or_else(|| "This workspace is not linked to Google Drive.".into())
}

/// A file small enough to show, holding text.
fn readable_text(path: &Path) -> bool {
    const MAX_TEXT: u64 = 2 * 1024 * 1024;
    let small = fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= MAX_TEXT);
    small && fs::read(path).is_ok_and(|b| !b.contains(&0) && std::str::from_utf8(&b).is_ok())
}

/// The lines of a `git diff` from its first hunk: the file names and modes above it are ours.
fn diff_body(raw: &str) -> String {
    match raw.find("\n@@") {
        Some(i) => raw[i + 1..].trim_end().to_string(),
        None => raw.trim_end().to_string(),
    }
}

/// The conflict on `path` in a linked workspace, with both files' full paths (Drive's version,
/// then the local one), refused when its names could leave the workspace.
fn conflict_files(
    dir: String,
    path: &str,
) -> Result<(String, DriveLink, PathBuf, PathBuf), String> {
    let (canonical, link) = linked(dir)?;
    let c = link.conflicts.get(path).ok_or(
        "This file is no longer changed on both sides: sync again to see where it stands.",
    )?;
    if !safe_rel(path) || !safe_rel(&c.copy) {
        return Err("Invalid file name".into());
    }
    let root = Path::new(&canonical);
    let (theirs, mine) = (root.join(&c.copy), root.join(path));
    Ok((canonical, link, theirs, mine))
}

/// What changed between Drive's version of a file edited on both sides and the local one: the
/// lines of a unified diff, `-` only in Drive's, `+` only here. `None` for a file that is not
/// text (a document, an image…): both are then opened in their app.
#[tauri::command]
pub async fn gdrive_conflict_diff(dir: String, path: String) -> Result<Option<String>, String> {
    let (_, _, theirs, mine) = conflict_files(dir, &path)?;
    tauri::async_runtime::spawn_blocking(move || {
        if !readable_text(&theirs) || !readable_text(&mine) {
            return Ok(None);
        }
        let out = Command::new("git")
            .args([
                "diff",
                "--no-index",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "-U3",
                "--",
            ])
            .args([&theirs, &mine])
            .output()
            .map_err(|e| format!("git failed to start: {e}"))?;
        // `git diff --no-index` exits with 1 when the files differ.
        if out.status.code().is_some_and(|c| c > 1) {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(Some(diff_body(&String::from_utf8_lossy(&out.stdout))))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Settle a file edited on both sides: `keep` is "mine" (Drive's version is dropped), "theirs"
/// (it replaces the local file) or "both" (it becomes a file of its own, shared as well). The
/// next sync carries the choice to Drive.
#[tauri::command]
pub async fn gdrive_resolve(dir: String, path: String, keep: String) -> Result<DriveLink, String> {
    let (canonical, mut link, theirs, mine) = conflict_files(dir, &path)?;
    tauri::async_runtime::spawn_blocking(move || {
        match keep.as_str() {
            "mine" => fs::remove_file(&theirs).or_else(|e| match e.kind() {
                std::io::ErrorKind::NotFound => Ok(()),
                _ => Err(e),
            }),
            "theirs" => fs::rename(&theirs, &mine),
            "both" => Ok(()),
            _ => return Err(format!("Unknown choice: {keep}")),
        }
        .map_err(|e| e.to_string())?;
        settle(&mut link, &path);
        // Drive's version, now the local file, is level with what Drive held when it was saved.
        if keep == "theirs" {
            let md5 = list_entries(&canonical, &[])?
                .remove(&path)
                .and_then(|e| e.md5);
            if let (Some(base), Some(md5)) = (link.local_state.as_mut(), md5) {
                base.insert(path.clone(), md5);
            }
        }
        let mut links = load_links();
        links.insert(canonical, link.clone());
        save_links(&links)?;
        Ok(link)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Pull, Push or Sync (`mode`) a linked workspace. `label` names the copies of Drive's versions
/// of the files edited on both sides, in the user's language.
#[tauri::command]
pub async fn gdrive_sync(
    dir: String,
    mode: String,
    label: Option<String>,
) -> Result<DriveSyncResult, String> {
    let (canonical, link) = linked(dir)?;
    let way = Way::parse(&mode)?;
    let label = copy_label(label);
    tauri::async_runtime::spawn_blocking(move || sync_now(&canonical, link, way, &label))
        .await
        .map_err(|e| e.to_string())?
}

/// Bring one video or recording that is only on Drive. A file already here is never replaced.
#[tauri::command]
pub async fn gdrive_fetch(dir: String, path: String) -> Result<(), String> {
    let (canonical, link) = linked(dir)?;
    checked_remote(&link.remote)?;
    if !safe_rel(&path) || !is_media(&path) {
        return Err("Invalid file name".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let head = vec![
            "copy".into(),
            format!("{}:", link.remote),
            canonical.clone(),
            "--ignore-existing".into(),
        ];
        rclone_files(&link, head, std::slice::from_ref(&path))?;
        // rclone says nothing of a file that is no longer there.
        match Path::new(&canonical).join(&path).is_file() {
            true => Ok(()),
            false => Err("This file is no longer on Google Drive.".into()),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_drive_is_not_a_folder() {
        for link in [
            "https://drive.google.com/drive/folders/0AGabcdefghijUk9PVA",
            "https://drive.google.com/drive/u/0/folders/root",
        ] {
            assert!(is_drive_root(&extract_folder_id(link).unwrap()), "{link}");
        }
        assert!(!is_drive_root("1XyZ_987-abcdefgh"));
        assert!(!is_drive_root("0B1234567890abc"));
    }

    #[test]
    fn a_new_account_never_takes_the_name_of_another() {
        let taken =
            parse_remotes("odesk-gdrive:   drive\nmy files: s3\nodesk-gdrive-2: local a: b\n");
        assert_eq!(taken[1], ("my files".to_string(), "s3".to_string()));
        assert_eq!(taken[2].1, "local");
        assert_eq!(free_remote_name(&taken), "odesk-gdrive-3");
        assert_eq!(free_remote_name(&[]), "odesk-gdrive");
    }

    #[test]
    fn the_secret_goes_in_its_own_remote() {
        let text = "[other]\ntype = drive\n\n[mine]\ntype = drive\n";
        assert_eq!(
            with_secret(text, "mine", "s3").as_deref(),
            Some("[other]\ntype = drive\n\n[mine]\nclient_secret = s3\ntype = drive\n")
        );
        assert_eq!(
            with_secret("# Encrypted\nRCLONE_ENCRYPT_V0:\nx", "mine", "s"),
            None
        );
    }

    #[test]
    fn a_remote_is_a_name_never_a_backend_or_an_option() {
        assert_eq!(checked_remote(" gdrive: ").unwrap(), "gdrive");
        assert_eq!(checked_remote("my drive.2").unwrap(), "my drive.2");
        for bad in ["", ":local:", "-vv", "a/b", "x:/etc", "a\nb"] {
            assert!(checked_remote(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parses_drive_folder_urls_and_ids() {
        assert_eq!(
            extract_folder_id(
                "https://drive.google.com/drive/folders/1AbCdEfGhIjKlMnOp?usp=sharing"
            ),
            Some("1AbCdEfGhIjKlMnOp".into())
        );
        assert_eq!(
            extract_folder_id("https://drive.google.com/drive/u/0/folders/1XyZ_987-abc"),
            Some("1XyZ_987-abc".into())
        );
        assert_eq!(
            extract_folder_id("https://drive.google.com/open?id=1AbCdEfGhIjKl"),
            Some("1AbCdEfGhIjKl".into())
        );
        assert_eq!(
            extract_folder_id("1AbCdEfGhIjKlMnOp"),
            Some("1AbCdEfGhIjKlMnOp".into())
        );
        assert_eq!(extract_folder_id("short"), None);
        assert_eq!(extract_folder_id(""), None);
    }

    fn entry(md5: Option<&str>, mtime: i64) -> Entry {
        Entry {
            md5: md5.map(str::to_string),
            stamp: md5.map_or_else(|| format!("-1@{mtime}"), str::to_string),
            mtime,
            size: 0,
        }
    }

    fn files(list: &[(&str, Entry)]) -> BTreeMap<String, Entry> {
        list.iter()
            .map(|(p, e)| (p.to_string(), e.clone()))
            .collect()
    }

    fn link(state: &[(&str, &str)], last_sync: u64) -> DriveLink {
        let state: BTreeMap<String, String> = state
            .iter()
            .map(|(p, s)| (p.to_string(), s.to_string()))
            .collect();
        DriveLink {
            remote: "gd".into(),
            folder_id: "id".into(),
            name: "ws".into(),
            url: String::new(),
            last_sync,
            remote_state: state.clone(),
            local_state: Some(state),
            conflicts: BTreeMap::new(),
        }
    }

    #[test]
    fn two_drive_folders_of_the_same_name_never_share_a_folder() {
        let base = std::env::temp_dir().join(format!("odesk-same-name-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let mut links = BTreeMap::new();
        let place = |id: &str, links: &mut BTreeMap<String, DriveLink>| {
            let dir = Some(base.display().to_string());
            let path = workspace_for(dir, "Documents", id, links).unwrap();
            fs::write(Path::new(&path).join("a"), id).unwrap();
            let mut l = link(&[], 0);
            l.folder_id = id.into();
            links.insert(path.clone(), l);
            path
        };
        let first = place("client-a", &mut links);
        let second = place("client-b", &mut links);
        assert!(first.ends_with("Documents") && second.ends_with("Documents 2"));
        assert_eq!(place("client-b", &mut links), second);
        links.clear(); // no longer linked, but still holding files
        assert!(place("client-c", &mut links).ends_with("Documents 3"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_large_folder_is_asked_about() {
        let sized = |n: usize, size: u64| -> Files {
            (0..n)
                .map(|i| {
                    let e = Entry {
                        size,
                        ..entry(Some("x"), 0)
                    };
                    (format!("{i}.pdf"), e)
                })
                .collect()
        };
        assert!(!DriveSize::of(&sized(200, 1024)).is_a_lot());
        assert!(DriveSize::of(&sized(201, 0)).is_a_lot());
        assert!(DriveSize::of(&sized(2, 200 * 1024 * 1024)).is_a_lot());
    }

    #[test]
    fn videos_and_recordings_stay_on_drive_until_asked_for() {
        // "seen.mp4" was here and was deleted, "kept.mp3" is here, "gone.mov" was deleted on Drive.
        let base = [("seen.mp4", "s"), ("kept.mp3", "k"), ("gone.mov", "g")];
        let l = link(&base, 100);
        let local = md5s(&[("kept.mp3", "k2"), ("gone.mov", "g"), ("mine.wav", "m")]);
        let remote = md5s(&[
            ("a.pdf", "a"),
            ("sub/Demo.MP4", "d"),
            ("seen.mp4", "s"),
            ("kept.mp3", "k"),
        ]);
        for way in [Way::Both, Way::Pull] {
            let got = plan(&l, way, &local, &remote);
            assert_eq!(got.held, names(&["seen.mp4", "sub/Demo.MP4"]));
            assert_eq!(got.download, names(&["a.pdf"]));
            assert!(got.delete_there.is_empty());
        }
        let got = plan(&l, Way::Both, &local, &remote);
        assert_eq!(got.upload, names(&["kept.mp3", "mine.wav"]));
        assert_eq!(got.delete_here, names(&["gone.mov"]));
        let size = DriveSize::of(&remote);
        assert_eq!((size.files, size.media), (1, 3));
        assert!(!is_media("mp4") && !is_media("notes.mp4.txt") && !is_media("module.mts"));
    }

    /// With rclone itself, on a folder standing for Drive.
    #[test]
    fn the_first_copy_leaves_the_media() {
        let base = std::env::temp_dir().join(format!("odesk-media-{}", std::process::id()));
        let (drive, here) = (base.join("drive"), base.join("here"));
        fs::create_dir_all(drive.join("sub")).unwrap();
        fs::create_dir_all(&here).unwrap();
        for f in ["a.pdf", "b.mp4", "sub/C.MOV", "sub/d.txt"] {
            fs::write(drive.join(f), f).unwrap();
        }
        let mut args = vec![
            "copy".into(),
            drive.display().to_string(),
            here.display().to_string(),
        ];
        args.extend(exclude_args());
        args.extend(media_exclude_args());
        let copied = run_rclone(&args);
        let there = |f: &str| here.join(f).exists();
        let ok = there("a.pdf") && there("sub/d.txt") && !there("b.mp4") && !there("sub/C.MOV");
        let _ = fs::remove_dir_all(&base);
        // Not every machine that runs the tests has rclone.
        if copied.is_ok() {
            assert!(ok);
        }
    }

    fn md5s(list: &[(&str, &str)]) -> Files {
        list.iter()
            .map(|(p, m)| (p.to_string(), entry(Some(m), 0)))
            .collect()
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// Last seen level on both sides: a..h at "<x>0". Then edited here and on Drive.
    fn both_sides() -> (DriveLink, Files, Files) {
        let base: Vec<(String, String)> = "abcdefgh"
            .chars()
            .map(|c| (c.to_string(), format!("{c}0")))
            .collect();
        let base: Vec<(&str, &str)> = base.iter().map(|(p, s)| (p.as_str(), s.as_str())).collect();
        let local = md5s(&[
            ("a", "a1"), // edited here
            ("b", "b0"), // edited on Drive
            ("c", "c1"), // edited on both sides
            // d: deleted here
            ("e", "e0"), // deleted on Drive
            ("f", "f1"), // edited here, deleted on Drive
            // g: deleted here, edited on Drive
            ("h", "h9"), // edited on both sides the same way
            ("mine", "m"),
            ("both", "x"),
        ]);
        let remote = md5s(&[
            ("a", "a0"),
            ("b", "b1"),
            ("c", "c2"),
            ("d", "d0"),
            ("g", "g1"),
            ("h", "h9"),
            ("theirs", "t"),
            ("both", "y"),
        ]);
        (link(&base, 100), local, remote)
    }

    #[test]
    fn sync_carries_one_sided_changes_and_keeps_both_edits() {
        let (l, local, remote) = both_sides();
        assert_eq!(
            plan(&l, Way::Both, &local, &remote),
            Plan {
                download: names(&["b", "g", "theirs"]),
                upload: names(&["a", "f", "mine"]),
                delete_here: names(&["e"]),
                delete_there: names(&["d"]),
                save_copy: names(&["both", "c"]),
                ..Plan::default()
            }
        );
    }

    #[test]
    fn pull_and_push_leave_the_other_way_to_the_next_sync() {
        let (l, local, remote) = both_sides();
        let pull = plan(&l, Way::Pull, &local, &remote);
        assert_eq!(pull.download, names(&["b", "g", "theirs"]));
        assert_eq!(pull.save_copy, names(&["both", "c"]));
        assert!(
            pull.upload.is_empty() && pull.delete_here.is_empty() && pull.delete_there.is_empty()
        );
        assert_eq!(pull.left, names(&["a", "d", "e", "f", "mine"]));
        let push = plan(&l, Way::Push, &local, &remote);
        assert_eq!(push.upload, names(&["a", "f", "mine"]));
        assert_eq!(push.save_copy, names(&["both", "c"]));
        assert!(
            push.download.is_empty() && push.delete_here.is_empty() && push.delete_there.is_empty()
        );
        assert_eq!(push.left, names(&["b", "d", "e", "g", "theirs"]));
    }

    #[test]
    fn a_pending_conflict_waits_for_the_user() {
        let mut l = link(&[("c", "c0"), ("d", "d0"), ("e", "e0")], 100);
        for p in ["c", "d", "e"] {
            let conflict = DriveConflict {
                copy: format!("{p} (copy)"),
                seen: format!("{p}2"),
            };
            l.conflicts.insert(p.into(), conflict);
        }
        let local = md5s(&[("c", "c1"), ("d", "d1"), ("e", "same")]);
        let remote = md5s(&[("c", "c2"), ("d", "d3"), ("e", "same")]);
        let got = plan(&l, Way::Both, &local, &remote);
        assert_eq!(got.save_copy, names(&["d"])); // changed again on Drive: its copy is refreshed
        assert_eq!(got.settled, names(&["e"]));
        assert!(got.upload.is_empty() && got.download.is_empty());
    }

    #[test]
    fn deleting_the_copy_sends_the_local_file_unless_drive_changed_again() {
        let mut l = link(&[("c", "c0"), ("d", "d0")], 100);
        for p in ["c", "d"] {
            let conflict = DriveConflict {
                copy: format!("{p} (copy)"),
                seen: format!("{p}2"),
            };
            l.conflicts.insert(p.into(), conflict);
        }
        release_dropped_copies(&mut l, Path::new("/nonexistent-odesk-test"));
        assert!(l.conflicts.is_empty());
        let local = md5s(&[("c", "c1"), ("d", "d1")]);
        let remote = md5s(&[("c", "c2"), ("d", "d3")]);
        let got = plan(&l, Way::Both, &local, &remote);
        assert_eq!(got.upload, names(&["c"]));
        assert_eq!(got.save_copy, names(&["d"]));
    }

    #[test]
    fn a_link_from_an_older_version_judges_by_date() {
        let mut l = link(&[], 100);
        l.local_state = None;
        let local = files(&[
            ("old", entry(Some("1"), 50)),
            ("edited", entry(Some("1"), 150)),
            ("doc", entry(Some("1"), 50)),
            ("both", entry(Some("1"), 150)),
        ]);
        let remote = files(&[
            ("old", entry(Some("2"), 50)),
            ("edited", entry(Some("2"), 50)),
            ("doc", entry(None, 150)),
            ("both", entry(Some("2"), 150)),
            ("missing", entry(Some("3"), 50)),
        ]);
        let got = plan(&l, Way::Both, &local, &remote);
        assert_eq!(got.upload, names(&["edited"]));
        assert_eq!(got.download, names(&["doc", "missing"]));
        assert_eq!(got.save_copy, names(&["both", "old"]));
    }

    #[test]
    fn record_state_keeps_the_last_state_of_what_was_left() {
        let mut l = link(&[("a", "a0"), ("gone", "g0")], 100);
        let local = md5s(&[("a", "a1"), ("b", "b1")]);
        let remote = md5s(&[("a", "a2"), ("b", "b1")]);
        record_state(&mut l, &local, &remote, &BTreeSet::from(["a".to_string()]));
        assert_eq!(
            l.local_state.unwrap().into_iter().collect::<Vec<_>>(),
            vec![
                ("a".to_string(), "a0".to_string()),
                ("b".to_string(), "b1".to_string())
            ]
        );
        assert_eq!(l.remote_state.keys().collect::<Vec<_>>(), vec!["a", "b"]);
        assert_eq!(l.remote_state["a"], "a0");
    }

    #[test]
    fn copies_are_named_beside_the_file() {
        let none = |_: &str| false;
        assert_eq!(copy_name("notes.md", "Drive", none), "notes (Drive).md");
        assert_eq!(
            copy_name("sub/a.b.txt", "Drive", none),
            "sub/a.b (Drive).txt"
        );
        assert_eq!(copy_name(".env.local", "Drive", none), ".env (Drive).local");
        assert_eq!(copy_name("Makefile", "Drive", none), "Makefile (Drive)");
        assert_eq!(
            copy_name("notes.md", "Drive", |c| c == "notes (Drive).md"),
            "notes (Drive 2).md"
        );
        assert_eq!(copy_label(Some(" ../a:b ".into())), "..ab");
        assert_eq!(copy_label(Some("/".into())), "Google Drive version");
        assert_eq!(copy_label(None), "Google Drive version");
    }

    #[test]
    fn a_diff_is_shown_from_its_first_hunk() {
        let raw = "diff --git a/x b/y\nindex 1..2 100644\n--- a/x\n+++ b/y\n@@ -1 +1 @@\n-a\n+b\n";
        assert_eq!(diff_body(raw), "@@ -1 +1 @@\n-a\n+b");
        assert_eq!(diff_body(""), "");
    }

    #[test]
    fn only_small_text_files_are_compared() {
        let dir = std::env::temp_dir().join(format!("odesk-text-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (text, bin) = (dir.join("a.md"), dir.join("b.png"));
        fs::write(&text, "héllo\n").unwrap();
        fs::write(&bin, [0x89, b'P', 0, 1]).unwrap();
        assert!(readable_text(&text));
        assert!(
            !readable_text(&bin) && !readable_text(&dir.join("missing")) && !readable_text(&dir)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_paths_inside_the_workspace_are_synced() {
        assert!(safe_rel("a/b c.txt") && safe_rel("#x.md"));
        for bad in [
            "",
            "/etc/passwd",
            "a/../b",
            "..",
            "./a",
            "a//b",
            "a\nb",
            "a\\b",
        ] {
            assert!(!safe_rel(bad), "{bad:?}");
        }
    }

    #[test]
    fn parses_lsjson_with_and_without_md5() {
        let raw = r#"[{"Path":"a.txt","Size":2,"ModTime":"1970-01-01T00:01:40Z","Hashes":{"md5":"ab"}},
                      {"Path":"Doc","Size":-1,"ModTime":"1970-01-01T00:02:30Z"}]"#;
        let got = parse_entries(raw).unwrap();
        assert_eq!((got["a.txt"].size, got["Doc"].size), (2, 0));
        assert_eq!(got["a.txt"].md5.as_deref(), Some("ab"));
        assert_eq!(got["a.txt"].mtime, 100);
        assert_eq!(got["Doc"].md5, None);
        assert_eq!(got["Doc"].stamp, "-1@1970-01-01T00:02:30Z");
        assert_eq!(got["Doc"].mtime, 150);
    }
}
