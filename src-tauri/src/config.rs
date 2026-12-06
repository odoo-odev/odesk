//! Files the app reads and writes: its own per-conversation settings, odev.cfg, and
//! the global AGENTS.md (`~/.agents/AGENTS.md`) with per-agent symlinks and version history.

use chrono::Local;
use serde::Serialize;
use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_default()
}

/// Still named after Odev Desk, as Odesk was first called: the settings of earlier
/// installs stay where they are (as the app identifier does, which keeps the WebView's data).
pub(crate) fn desk_dir() -> PathBuf {
    home().join(".config").join("odev-desk")
}

// ---------------------------------------------------------------- conversations

fn conv_file() -> PathBuf {
    desk_dir().join("conversations.json")
}

pub(crate) fn load_convs() -> Map<String, Value> {
    fs::read_to_string(conv_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub(crate) fn write_private(path: &std::path::Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(path, text).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub(crate) fn save_convs(all: &Map<String, Value>) -> Result<(), String> {
    let text = serde_json::to_string_pretty(all).map_err(|e| e.to_string())?;
    write_private(&conv_file(), &text)
}

/// Settings of every conversation, keyed by session id: `{dirs: [], model: ""}`.
#[tauri::command]
pub fn get_conv_settings() -> Map<String, Value> {
    load_convs()
}

#[tauri::command]
pub fn set_conv_settings(id: String, settings: Value) -> Result<(), String> {
    if let Some(dirs) = settings.get("dirs").and_then(|v| v.as_array()) {
        for dir in dirs.iter().filter_map(|v| v.as_str()) {
            if crate::workdir::is_desk_config_path(dir) {
                return Err(format!(
                    "Cannot expose Odesk configuration directory to an agent: {dir}"
                ));
            }
        }
    }
    let mut all = load_convs();
    all.insert(id, settings);
    save_convs(&all)
}

// ---------------------------------------------------------------- odev.cfg

/// Same location as odev's own `CONFIG_DIR` (odev/common/config.py).
pub fn odev_cfg_path() -> PathBuf {
    home().join(".config").join("odev").join("odev.cfg")
}

/// Sections never shown nor written by the app.
pub const HIDDEN_SECTIONS: &[&str] = &["security"];

#[derive(Serialize)]
pub struct CfgSection {
    pub name: String,
    pub entries: Vec<(String, String)>,
}

pub fn parse_cfg(text: &str) -> Vec<CfgSection> {
    let mut sections: Vec<CfgSection> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            sections.push(CfgSection {
                name: line[1..line.len() - 1].trim().into(),
                entries: vec![],
            });
        } else if let (Some(section), Some((k, v))) = (sections.last_mut(), line.split_once('=')) {
            section.entries.push((k.trim().into(), v.trim().into()));
        }
    }
    sections
}

pub fn cfg_get(section: &str, key: &str) -> Option<String> {
    let text = fs::read_to_string(odev_cfg_path()).ok()?;
    parse_cfg(&text)
        .into_iter()
        .find(|s| s.name == section)?
        .entries
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

#[tauri::command]
pub fn read_odev_cfg() -> Result<Vec<CfgSection>, String> {
    let text = fs::read_to_string(odev_cfg_path()).map_err(|e| e.to_string())?;
    Ok(parse_cfg(&text)
        .into_iter()
        .filter(|s| !HIDDEN_SECTIONS.contains(&s.name.as_str()))
        .collect())
}

/// Change one value in place, keeping every other line, comment and order intact.
/// A backup of the original file is kept once, as `odev.cfg.odev-desk.bak`.
#[tauri::command]
pub fn set_odev_cfg(section: String, key: String, value: String) -> Result<(), String> {
    if HIDDEN_SECTIONS.contains(&section.as_str()) {
        return Err(format!("Section [{section}] cannot be edited here."));
    }
    let path = odev_cfg_path();
    let text = fs::read_to_string(&path).unwrap_or_default();
    let backup = path.with_extension("cfg.odev-desk.bak");
    if !backup.exists() && !text.is_empty() {
        fs::write(&backup, &text).map_err(|e| e.to_string())?;
    }

    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let mut current = String::new();
    let mut section_end: Option<usize> = None;
    let mut done = false;
    for (i, line) in lines.iter_mut().enumerate() {
        let t = line.trim().to_string();
        if t.starts_with('[') && t.ends_with(']') {
            current = t[1..t.len() - 1].trim().to_string();
            continue;
        }
        if current == section {
            if !t.is_empty() {
                section_end = Some(i);
            }
            if let Some((k, _)) = t.split_once('=') {
                if k.trim() == key {
                    *line = format!("{key} = {value}");
                    done = true;
                    break;
                }
            }
        }
    }
    if !done {
        match section_end.or_else(|| {
            lines
                .iter()
                .position(|l| l.trim() == format!("[{section}]"))
        }) {
            Some(i) => lines.insert(i + 1, format!("{key} = {value}")),
            None => {
                lines.push(String::new());
                lines.push(format!("[{section}]"));
                lines.push(format!("{key} = {value}"));
            }
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    fs::write(&path, out).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------- AGENTS.md

const CANONICAL_AGENTS_MD: &str = ".agents/AGENTS.md";

const AGENT_MD_TARGETS: &[(&str, &str)] = &[
    ("Claude", ".claude/CLAUDE.md"),
    ("Copilot", ".copilot/copilot-instructions.md"),
    ("OpenCode", ".config/opencode/AGENTS.md"),
    ("Gemini", ".gemini/GEMINI.md"),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentMdTarget {
    pub agent: String,
    pub path: String,
    pub state: String,
}

fn claude_md_paths() -> (PathBuf, PathBuf) {
    (
        home().join(CANONICAL_AGENTS_MD),
        desk_dir().join("claude-md-history"),
    )
}

#[cfg(unix)]
fn create_file_symlink(target: &Path, canonical: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(canonical, target)
}

#[cfg(not(unix))]
fn create_file_symlink(_target: &Path, _canonical: &Path) -> std::io::Result<()> {
    Ok(())
}

fn replace_with_symlink(target: &Path, canonical: &Path) -> std::io::Result<()> {
    fs::remove_file(target)?;
    create_file_symlink(target, canonical)
}

fn symlink_points_to(link: &Path, canonical: &Path) -> bool {
    if !link.is_symlink() {
        return false;
    }
    match (fs::canonicalize(link), fs::canonicalize(canonical)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn has_history(hist_dir: &Path) -> bool {
    fs::read_dir(hist_dir)
        .map(|mut d| d.next().is_some())
        .unwrap_or(false)
}

/// Migrate an unambiguous existing instruction file into `~/.agents/AGENTS.md` and link
/// installed agents to it. Never overwrites or deletes any real file with differing content.
fn sync_agents_md_in(base_home: &Path, hist_dir: &Path) {
    let canonical = base_home.join(CANONICAL_AGENTS_MD);

    if !canonical.exists() {
        if canonical.is_symlink() {
            return;
        }
        let mut real_files: Vec<(PathBuf, Vec<u8>)> = Vec::new();
        for &(_, rel) in AGENT_MD_TARGETS {
            let p = base_home.join(rel);
            if p.is_symlink() || !p.is_file() {
                continue;
            }
            if let Ok(bytes) = fs::read(&p) {
                if !bytes.is_empty() {
                    real_files.push((p, bytes));
                }
            }
        }
        if real_files.is_empty() {
            return;
        }
        let first = &real_files[0].1;
        if real_files.iter().any(|(_, b)| b != first) {
            return;
        }
        if !has_history(hist_dir) {
            if let Ok(text) = std::str::from_utf8(first) {
                let _ = snapshot(hist_dir, text);
            }
        }
        if let Some(parent) = canonical.parent() {
            if fs::create_dir_all(parent).is_err() {
                return;
            }
        }
        if fs::write(&canonical, first).is_err() {
            return;
        }
        for (p, _) in &real_files {
            let _ = replace_with_symlink(p, &canonical);
        }
    }

    let Ok(canonical_bytes) = fs::read(&canonical) else {
        return;
    };

    for &(_, rel) in AGENT_MD_TARGETS {
        let target = base_home.join(rel);
        let Some(parent) = target.parent() else {
            continue;
        };
        if !parent.is_dir() {
            continue;
        }
        if target.is_symlink() {
            continue;
        }
        if target.exists() {
            if target.is_file()
                && fs::read(&target)
                    .map(|b| b == canonical_bytes)
                    .unwrap_or(false)
            {
                let _ = replace_with_symlink(&target, &canonical);
            }
            continue;
        }
        let _ = create_file_symlink(&target, &canonical);
    }
}

fn agents_md_status_in(base_home: &Path) -> Vec<AgentMdTarget> {
    let canonical = base_home.join(CANONICAL_AGENTS_MD);
    AGENT_MD_TARGETS
        .iter()
        .map(|&(agent, rel)| {
            let target = base_home.join(rel);
            let parent_ok = target.parent().is_some_and(Path::is_dir);
            let state = if !parent_ok {
                "not_installed"
            } else if target.is_symlink() {
                if symlink_points_to(&target, &canonical) {
                    "linked"
                } else {
                    "other_link"
                }
            } else if target.exists() {
                "separate"
            } else {
                "missing"
            };
            AgentMdTarget {
                agent: agent.to_string(),
                path: format!("~/{rel}"),
                state: state.to_string(),
            }
        })
        .collect()
}

#[tauri::command]
pub fn agents_md_status() -> Vec<AgentMdTarget> {
    let (_, hist_dir) = claude_md_paths();
    let base_home = home();
    sync_agents_md_in(&base_home, &hist_dir);
    agents_md_status_in(&base_home)
}

#[tauri::command]
pub fn read_claude_md() -> String {
    let (md_path, hist_dir) = claude_md_paths();
    let base_home = home();
    sync_agents_md_in(&base_home, &hist_dir);
    fs::read_to_string(&md_path)
        .or_else(|_| fs::read_to_string(base_home.join(".claude").join("CLAUDE.md")))
        .unwrap_or_default()
}

fn snapshot(hist_dir: &Path, content: &str) -> Result<(), String> {
    fs::create_dir_all(hist_dir).map_err(|e| e.to_string())?;
    let mut name = Local::now().format("%Y%m%d-%H%M%S").to_string();
    // Two saves within the same second must not overwrite each other.
    while hist_dir.join(format!("{name}.md")).exists() {
        name.push('b');
    }
    fs::write(hist_dir.join(format!("{name}.md")), content).map_err(|e| e.to_string())
}

fn save_agents_md_in(base_home: &Path, hist_dir: &Path, content: &str) -> Result<(), String> {
    let md_path = base_home.join(CANONICAL_AGENTS_MD);
    let had_history = has_history(hist_dir);
    let current = fs::read_to_string(&md_path)
        .or_else(|_| fs::read_to_string(base_home.join(".claude").join("CLAUDE.md")))
        .unwrap_or_default();
    if !had_history && !current.is_empty() {
        snapshot(hist_dir, &current)?;
    }
    if current == content && had_history && md_path.exists() {
        sync_agents_md_in(base_home, hist_dir);
        return Ok(());
    }
    if let Some(parent) = md_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(&md_path, content).map_err(|e| e.to_string())?;
    snapshot(hist_dir, content)?;
    sync_agents_md_in(base_home, hist_dir);
    Ok(())
}

/// Write `~/.agents/AGENTS.md`, keep a copy in the history, and symlink installed agents
/// without overwriting any separate real instruction files.
#[tauri::command]
pub fn save_claude_md(content: String) -> Result<(), String> {
    let (_, hist_dir) = claude_md_paths();
    save_agents_md_in(&home(), &hist_dir, &content)
}

#[derive(Serialize)]
pub struct Version {
    name: String,
    lines: usize,
    size: usize,
}

#[tauri::command]
pub fn list_claude_md_history() -> Vec<Version> {
    let (_, hist_dir) = claude_md_paths();
    let mut out: Vec<Version> = fs::read_dir(hist_dir)
        .map(|d| {
            d.flatten()
                .filter_map(|e| {
                    let name = e
                        .file_name()
                        .to_string_lossy()
                        .strip_suffix(".md")?
                        .to_string();
                    let text = fs::read_to_string(e.path()).ok()?;
                    Some(Version {
                        name,
                        lines: text.lines().count(),
                        size: text.len(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| b.name.cmp(&a.name));
    out
}

#[tauri::command]
pub fn read_claude_md_version(name: String) -> Result<String, String> {
    if name.contains('/') || name.contains("..") {
        return Err("invalid version name".into());
    }
    let (_, hist_dir) = claude_md_paths();
    fs::read_to_string(hist_dir.join(format!("{name}.md"))).map_err(|e| e.to_string())
}

/// `key = value` lines of a Ghostty config (comments and blank lines skipped, the last
/// value of a key wins).
fn parse_ghostty(text: &str, out: &mut std::collections::BTreeMap<String, String>) {
    for line in text.lines().map(str::trim) {
        if line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let (k, v) = (k.trim(), v.trim().trim_matches('"'));
            // `palette = 3=#f9e2af` sets one of the 16 colours: kept as `palette.3`.
            match (k, v.split_once('=')) {
                ("palette", Some((n, c))) => {
                    out.insert(format!("palette.{}", n.trim()), c.trim().into())
                }
                _ => out.insert(k.to_string(), v.to_string()),
            };
        }
    }
}

/// Folders holding Ghostty's themes: the user's own, then those Ghostty installs.
fn ghostty_theme_dirs() -> Vec<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config"));
    vec![
        config.join("ghostty/themes"),
        PathBuf::from("/usr/share/ghostty/themes"),
        PathBuf::from("/usr/local/share/ghostty/themes"),
        home().join(".local/share/ghostty/themes"),
        PathBuf::from("/Applications/Ghostty.app/Contents/Resources/ghostty/themes"),
    ]
}

/// Names of the Ghostty themes installed on this machine, sorted, for Settings → Terminal.
#[tauri::command]
pub fn ghostty_themes() -> Vec<String> {
    let mut names: Vec<String> = ghostty_theme_dirs()
        .iter()
        .filter_map(|d| fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter(|e| e.path().is_file())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    names
}

/// Colours of the Ghostty theme `name`: background, foreground, cursor-color,
/// selection-background… and `palette.0` to `palette.15`.
#[tauri::command]
pub fn ghostty_theme(name: String) -> Result<std::collections::BTreeMap<String, String>, String> {
    if name.is_empty() || name.contains('/') || name.starts_with('.') {
        return Err("Invalid theme name.".into());
    }
    let text = ghostty_theme_dirs()
        .iter()
        .find_map(|d| fs::read_to_string(d.join(&name)).ok())
        .ok_or_else(|| format!("Ghostty theme not found: {name}"))?;
    let mut out = std::collections::BTreeMap::new();
    parse_ghostty(&text, &mut out);
    Ok(out)
}

/// The user's Ghostty settings, for "Import from Ghostty" in Settings → Terminal: read from
/// `~/.config/ghostty/config` then `config.ghostty`. Empty when Ghostty is not configured.
#[tauri::command]
pub fn ghostty_settings() -> std::collections::BTreeMap<String, String> {
    let dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config"))
        .join("ghostty");
    let mut out = std::collections::BTreeMap::new();
    for name in ["config", "config.ghostty"] {
        if let Ok(text) = fs::read_to_string(dir.join(name)) {
            parse_ghostty(&text, &mut out);
        }
    }
    out
}

#[cfg(test)]
mod ghostty_tests {
    #[test]
    fn reads_ghostty_lines() {
        let mut m = std::collections::BTreeMap::new();
        super::parse_ghostty(
            "# Theme\ntheme = Catppuccin Mocha\nfont-family = \"JetBrainsMono Nerd Font\"\n\nfont-size = 10\nfont-size = 11\n",
            &mut m,
        );
        assert_eq!(m["theme"], "Catppuccin Mocha");
        assert_eq!(m["font-family"], "JetBrainsMono Nerd Font");
        assert_eq!(m["font-size"], "11");
        super::parse_ghostty("palette = 3=#f9e2af\npalette = 12=#aeccfc\n", &mut m);
        assert_eq!(m["palette.3"], "#f9e2af");
        assert_eq!(m["palette.12"], "#aeccfc");
        assert!(super::ghostty_theme("../x".into()).is_err());
    }
}

#[cfg(all(test, unix))]
mod agents_md_tests {
    use super::*;

    fn temp_home(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("odev-desk-agents-md-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn migrates_single_claude_md_and_links_installed_agents() {
        let home = temp_home("migrate");
        let hist = home.join("history");
        fs::create_dir_all(home.join(".claude")).unwrap();
        fs::create_dir_all(home.join(".gemini")).unwrap();
        fs::write(home.join(".claude/CLAUDE.md"), "# Rules\n").unwrap();

        sync_agents_md_in(&home, &hist);

        let canonical = home.join(CANONICAL_AGENTS_MD);
        assert_eq!(fs::read_to_string(&canonical).unwrap(), "# Rules\n");
        assert!(home.join(".claude/CLAUDE.md").is_symlink());
        assert!(home.join(".gemini/GEMINI.md").is_symlink());
        assert!(!home.join(".copilot").exists());
        assert!(has_history(&hist));

        let status = agents_md_status_in(&home);
        assert_eq!(status[0].state, "linked"); // Claude
        assert_eq!(status[1].state, "not_installed"); // Copilot
        assert_eq!(status[3].state, "linked"); // Gemini

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn never_overwrites_conflicting_files() {
        let home = temp_home("conflict");
        let hist = home.join("history");
        fs::create_dir_all(home.join(".claude")).unwrap();
        fs::create_dir_all(home.join(".gemini")).unwrap();
        fs::write(home.join(".claude/CLAUDE.md"), "Claude\n").unwrap();
        fs::write(home.join(".gemini/GEMINI.md"), "Gemini\n").unwrap();

        sync_agents_md_in(&home, &hist);

        assert!(!home.join(CANONICAL_AGENTS_MD).exists());
        assert_eq!(
            fs::read_to_string(home.join(".claude/CLAUDE.md")).unwrap(),
            "Claude\n"
        );
        assert_eq!(
            fs::read_to_string(home.join(".gemini/GEMINI.md")).unwrap(),
            "Gemini\n"
        );

        let status = agents_md_status_in(&home);
        assert_eq!(status[0].state, "separate");
        assert_eq!(status[3].state, "separate");

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn save_writes_canonical_and_preserves_separate_target() {
        let home = temp_home("save");
        let hist = home.join("history");
        fs::create_dir_all(home.join(".claude")).unwrap();
        fs::create_dir_all(home.join(".gemini")).unwrap();
        fs::write(home.join(".gemini/GEMINI.md"), "Keep Gemini\n").unwrap();

        save_agents_md_in(&home, &hist, "Shared rules\n").unwrap();

        assert_eq!(
            fs::read_to_string(home.join(CANONICAL_AGENTS_MD)).unwrap(),
            "Shared rules\n"
        );
        assert!(home.join(".claude/CLAUDE.md").is_symlink());
        assert!(!home.join(".gemini/GEMINI.md").is_symlink());
        assert_eq!(
            fs::read_to_string(home.join(".gemini/GEMINI.md")).unwrap(),
            "Keep Gemini\n"
        );

        let _ = fs::remove_dir_all(&home);
    }
}
