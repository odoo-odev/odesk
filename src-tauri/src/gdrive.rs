//! Google Drive workspace sync via `rclone`.
//!
//! Workspaces stay real local folders under the user's Projects directory (so `bwrap`, `seatbelt`,
//! Claude memory and secret scanning work normally without FUSE/GVFS), while Odesk keeps a link
//! to a Google Drive folder in `~/.config/odev-desk/drive-links.json` and runs explicit Pull /
//! Push / Sync commands on the host.

use crate::config::{desk_dir, write_private};
use crate::workdir;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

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
const MAX_SYNC_FILES: u64 = 200;
const MAX_SYNC_BYTES: u64 = 250 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveLink {
    pub remote: String,
    pub folder_id: String,
    pub name: String,
    pub url: String,
    pub last_sync: u64,
    #[serde(default)]
    pub bisync_init: bool,
    /// What each Drive file was (md5, or size and date for a Google Doc) the last time this
    /// workspace's copy was brought level with Drive: a Push compares Drive with it to find
    /// the files someone else changed meanwhile.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub remote_state: BTreeMap<String, String>,
}

/// A file a Push would overwrite on Drive although someone changed it there since the last sync.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveConflict {
    pub path: String,
    /// Removed from Drive: a Push would bring it back.
    pub deleted: bool,
}

/// One file of an `rclone lsjson` listing.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    md5: Option<String>,
    stamp: String,
    mtime: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveStatus {
    pub rclone_available: bool,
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

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveSyncResult {
    pub link: DriveLink,
    pub summary: String,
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

fn drive_remotes() -> (bool, Vec<String>) {
    let Ok(out) = Command::new("rclone")
        .args(["listremotes", "--long"])
        .output()
    else {
        return (false, vec![]);
    };
    if !out.status.success() {
        return (true, vec![]);
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let remotes = text
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let name = parts.next()?.trim_end_matches(':');
            let kind = parts.next()?;
            (kind == "drive").then(|| name.to_string())
        })
        .collect();
    (true, remotes)
}

fn run_rclone(args: &[String]) -> Result<String, String> {
    let out = Command::new("rclone")
        .args(args)
        .output()
        .map_err(|e| format!("rclone failed to start: {e}"))?;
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
        out.insert(path.to_string(), Entry { md5, stamp, mtime });
    }
    Ok(out)
}

/// The Drive files that changed or went away since `link` last saw them, that a Push would
/// overwrite with a different local copy. Without a recorded state (a link made by an older
/// version), a file counts as changed when Drive dates it after the last sync.
fn push_conflicts(
    link: &DriveLink,
    local: &BTreeMap<String, Entry>,
    remote: &BTreeMap<String, Entry>,
) -> Vec<DriveConflict> {
    let mut out = Vec::new();
    for (path, mine) in local {
        let theirs = remote.get(path);
        let changed = match (link.remote_state.get(path), theirs) {
            (Some(seen), Some(now)) => *seen != now.stamp,
            (Some(_), None) => true,
            // New on Drive, or a link from before the state was recorded: judged by its date.
            (None, Some(now)) if link.remote_state.is_empty() => now.mtime > link.last_sync as i64,
            (None, Some(_)) => true,
            (None, None) => false,
        };
        let same = matches!((theirs, &mine.md5), (Some(t), Some(m)) if t.md5.as_ref() == Some(m));
        if changed && !same {
            out.push(DriveConflict {
                path: path.clone(),
                deleted: theirs.is_none(),
            });
        }
    }
    out
}

/// An rclone filter matching exactly `path` from the folder's root.
fn exact_filter(path: &str) -> String {
    let mut out = String::from("/");
    for c in path.chars() {
        if matches!(c, '\\' | '*' | '?' | '[' | ']' | '{' | '}') {
            out.push('\\');
        }
        out.push(c);
    }
    out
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

#[tauri::command]
pub fn gdrive_status() -> DriveStatus {
    let (rclone_available, remotes) = drive_remotes();
    DriveStatus {
        rclone_available,
        remotes,
    }
}

#[tauri::command]
pub async fn gdrive_connect(
    remote: String,
    client_id: Option<String>,
    client_secret: Option<String>,
) -> Result<DriveStatus, String> {
    let name = checked_remote(&remote)?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut args = vec![
            "config".into(),
            "create".into(),
            name,
            "drive".into(),
            "scope".into(),
            "drive".into(),
        ];
        if let Some(id) = client_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            args.push("client_id".into());
            args.push(id.into());
        }
        if let Some(sec) = client_secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            args.push("client_secret".into());
            args.push(sec.into());
        }
        run_rclone(&args)?;
        Ok(gdrive_status())
    })
    .await
    .map_err(|e| e.to_string())?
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

#[derive(Deserialize)]
struct RcloneSize {
    #[serde(default)]
    count: u64,
    #[serde(default)]
    bytes: u64,
}

fn check_drive_folder_size(remote: &str, folder_id: &str) -> Result<(), String> {
    let mut args = vec![
        "size".into(),
        "--json".into(),
        format!("{remote}:"),
        "--drive-root-folder-id".into(),
        folder_id.into(),
    ];
    args.extend(exclude_args());
    let Ok(raw) = run_rclone(&args) else {
        return Ok(());
    };
    let Ok(sz) = serde_json::from_str::<RcloneSize>(&raw) else {
        return Ok(());
    };
    if sz.count > MAX_SYNC_FILES || sz.bytes > MAX_SYNC_BYTES {
        let mb = sz.bytes / (1024 * 1024);
        return Err(format!(
            "This folder is too large ({} files, {} MB). Pick a more specific project sub-folder instead.",
            sz.count, mb
        ));
    }
    Ok(())
}

#[tauri::command]
pub async fn gdrive_link_workspace(
    projects_dir: Option<String>,
    remote: String,
    folder_input: String,
    name: Option<String>,
) -> Result<DriveLinkResult, String> {
    let folder_id = extract_folder_id(&folder_input)
        .ok_or("Enter a valid Google Drive folder URL or folder ID.")?;
    let ws_name = name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("drive-{}", &folder_id[..folder_id.len().min(8)]));
    let remote = checked_remote(&remote)?;
    tauri::async_runtime::spawn_blocking(move || {
        check_drive_folder_size(&remote, &folder_id)?;
        let path = workdir::create_conv_folder(projects_dir, Some(ws_name.clone()))?;
        let mut args = vec![
            "copy".into(),
            format!("{remote}:"),
            path.clone(),
            "--drive-root-folder-id".into(),
            folder_id.clone(),
        ];
        args.extend(exclude_args());
        run_rclone(&args)?;
        let url = format!("https://drive.google.com/drive/folders/{folder_id}");
        let mut link = DriveLink {
            remote,
            folder_id,
            name: ws_name,
            url,
            last_sync: now_secs(),
            bisync_init: false,
            remote_state: BTreeMap::new(),
        };
        record_remote_state(&mut link, None);
        let mut links = load_links();
        links.insert(path.clone(), link.clone());
        save_links(&links)?;
        Ok(DriveLinkResult { path, link })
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

/// What Drive holds now becomes what this workspace last saw there. After a Push, only the
/// files it uploaded (`pushed`): the ones it left alone are still unseen changes.
fn record_remote_state(link: &mut DriveLink, pushed: Option<&dyn Fn(&str) -> bool>) {
    let Ok(now) = list_entries(&format!("{}:", link.remote), &drive_args(link)) else {
        return;
    };
    match pushed {
        None => link.remote_state = now.into_iter().map(|(p, e)| (p, e.stamp)).collect(),
        Some(pushed) => {
            for (path, e) in now {
                if pushed(&path) {
                    link.remote_state.insert(path, e.stamp);
                }
            }
        }
    }
}

fn linked(dir: String) -> Result<(String, BTreeMap<String, DriveLink>, DriveLink), String> {
    let canonical = fs::canonicalize(&dir)
        .map(|p| p.display().to_string())
        .unwrap_or(dir);
    let links = load_links();
    let link = links
        .get(&canonical)
        .cloned()
        .ok_or("This workspace is not linked to Google Drive.")?;
    Ok((canonical, links, link))
}

/// The files a Push would overwrite on Drive although someone changed them there meanwhile.
#[tauri::command]
pub async fn gdrive_push_conflicts(dir: String) -> Result<Vec<DriveConflict>, String> {
    let (canonical, _, link) = linked(dir)?;
    tauri::async_runtime::spawn_blocking(move || {
        let local = list_entries(&canonical, &[])?;
        let remote = list_entries(&format!("{}:", link.remote), &drive_args(&link))?;
        Ok(push_conflicts(&link, &local, &remote))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Pull, Push or Sync a linked workspace. `skip`: files a Push leaves as they are on Drive.
#[tauri::command]
pub async fn gdrive_sync(
    dir: String,
    mode: String,
    skip: Option<Vec<String>>,
) -> Result<DriveSyncResult, String> {
    let (canonical, mut links, mut link) = linked(dir)?;
    let skip = skip.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        let remote_spec = format!("{}:", checked_remote(&link.remote)?);
        let mut args = match mode.as_str() {
            "pull" => vec!["copy".into(), remote_spec, canonical.clone()],
            "push" => vec!["copy".into(), canonical.clone(), remote_spec],
            "bisync" => {
                let mut a = vec!["bisync".into(), canonical.clone(), remote_spec];
                if !link.bisync_init {
                    a.push("--resync".into());
                }
                a
            }
            _ => return Err(format!("Unknown sync mode: {mode}")),
        };
        args.extend(drive_args(&link));
        if mode == "push" {
            for path in &skip {
                args.push("--exclude".into());
                args.push(exact_filter(path));
            }
        }
        args.extend(exclude_args());
        let summary = run_rclone(&args)?;
        link.last_sync = now_secs();
        if mode == "push" {
            let local = list_entries(&canonical, &[]).unwrap_or_default();
            let pushed = |p: &str| local.contains_key(p) && !skip.iter().any(|s| s == p);
            record_remote_state(&mut link, Some(&pushed));
        } else {
            record_remote_state(&mut link, None);
        }
        if mode == "bisync" {
            link.bisync_init = true;
        }
        links.insert(canonical, link.clone());
        save_links(&links)?;
        Ok(DriveSyncResult { link, summary })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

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
        }
    }

    fn files(list: &[(&str, Entry)]) -> BTreeMap<String, Entry> {
        list.iter()
            .map(|(p, e)| (p.to_string(), e.clone()))
            .collect()
    }

    fn link(state: &[(&str, &str)], last_sync: u64) -> DriveLink {
        DriveLink {
            remote: "gd".into(),
            folder_id: "id".into(),
            name: "ws".into(),
            url: String::new(),
            last_sync,
            bisync_init: false,
            remote_state: state
                .iter()
                .map(|(p, s)| (p.to_string(), s.to_string()))
                .collect(),
        }
    }

    fn paths(conflicts: Vec<DriveConflict>) -> Vec<(String, bool)> {
        conflicts.into_iter().map(|c| (c.path, c.deleted)).collect()
    }

    #[test]
    fn push_holds_back_files_changed_on_drive_since_the_last_sync() {
        let l = link(&[("a", "A0"), ("b", "B0"), ("gone", "G0")], 100);
        let local = files(&[
            ("a", entry(Some("A1"), 0)),    // edited here, untouched on Drive
            ("b", entry(Some("B0"), 0)),    // untouched here, edited on Drive
            ("gone", entry(Some("G0"), 0)), // removed from Drive
            ("new", entry(Some("N1"), 0)),  // added on both sides
            ("same", entry(Some("S"), 0)),  // edited on Drive the same way
            ("mine", entry(Some("M"), 0)),  // only here
        ]);
        let remote = files(&[
            ("a", entry(Some("A0"), 0)),
            ("b", entry(Some("B1"), 0)),
            ("new", entry(Some("N2"), 0)),
            ("same", entry(Some("S"), 0)),
        ]);
        assert_eq!(
            paths(push_conflicts(&l, &local, &remote)),
            vec![
                ("b".into(), false),
                ("gone".into(), true),
                ("new".into(), false)
            ]
        );
    }

    #[test]
    fn push_without_recorded_state_judges_by_date() {
        let l = link(&[], 100);
        let local = files(&[
            ("old", entry(Some("1"), 0)),
            ("recent", entry(Some("1"), 0)),
        ]);
        let remote = files(&[("old", entry(Some("2"), 50)), ("recent", entry(None, 150))]);
        assert_eq!(
            paths(push_conflicts(&l, &local, &remote)),
            vec![("recent".into(), false)]
        );
    }

    #[test]
    fn exact_filter_escapes_glob_characters() {
        assert_eq!(exact_filter("sub/b [1].txt"), "/sub/b \\[1\\].txt");
        assert_eq!(exact_filter("a*{x}?"), "/a\\*\\{x\\}\\?");
    }

    #[test]
    fn parses_lsjson_with_and_without_md5() {
        let raw = r#"[{"Path":"a.txt","Size":2,"ModTime":"1970-01-01T00:01:40Z","Hashes":{"md5":"ab"}},
                      {"Path":"Doc","Size":-1,"ModTime":"1970-01-01T00:02:30Z"}]"#;
        let got = parse_entries(raw).unwrap();
        assert_eq!(got["a.txt"], entry(Some("ab"), 100));
        assert_eq!(got["Doc"].md5, None);
        assert_eq!(got["Doc"].stamp, "-1@1970-01-01T00:02:30Z");
        assert_eq!(got["Doc"].mtime, 150);
    }
}
