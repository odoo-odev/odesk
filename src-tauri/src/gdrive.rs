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
    let name = remote.trim().to_string();
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("Invalid remote name".into());
    }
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
        let remote_spec = format!("{}:", remote.trim_end_matches(':'));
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
    let remote = remote.trim().trim_end_matches(':').to_string();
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
        let link = DriveLink {
            remote,
            folder_id,
            name: ws_name,
            url,
            last_sync: now_secs(),
            bisync_init: false,
        };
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

#[tauri::command]
pub async fn gdrive_sync(dir: String, mode: String) -> Result<DriveSyncResult, String> {
    let canonical = fs::canonicalize(&dir)
        .map(|p| p.display().to_string())
        .unwrap_or(dir);
    let mut links = load_links();
    let mut link = links
        .get(&canonical)
        .cloned()
        .ok_or("This workspace is not linked to Google Drive.")?;
    tauri::async_runtime::spawn_blocking(move || {
        let remote_spec = format!("{}:", link.remote);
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
        args.push("--drive-root-folder-id".into());
        args.push(link.folder_id.clone());
        args.extend(exclude_args());
        let summary = run_rclone(&args)?;
        link.last_sync = now_secs();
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
}
