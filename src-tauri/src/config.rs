//! Files the app reads and writes: its own per-conversation settings, odev.cfg, and
//! the global AGENTS.md (`~/.agents/AGENTS.md`) with per-agent symlinks and version history.

use chrono::Local;
use serde::Serialize;
use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) fn home() -> PathBuf {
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

/// Replace `path` with `text` in one step: written beside it, then renamed over it, so a
/// crash or a reader at the wrong moment (odev reads odev.cfg) never sees half a file. The
/// file gets `mode`, or keeps its own when there is one.
pub(crate) fn write_atomic(
    path: &std::path::Path,
    text: &str,
    mode: Option<u32>,
) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    let fail = |e: std::io::Error| format!("Cannot write {}: {e}", path.display());
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(fail)?;
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let mode = mode.or_else(|| {
        fs::metadata(path)
            .ok()
            .map(|m| m.permissions().mode() & 0o777)
    });
    let written = (|| {
        let mut file = fs::File::create(&tmp)?;
        if let Some(mode) = mode {
            file.set_permissions(fs::Permissions::from_mode(mode))?;
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written.map_err(fail)
}

pub(crate) fn write_private(path: &std::path::Path, text: &str) -> Result<(), String> {
    write_atomic(path, text, Some(0o600))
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

/// Refuse an edit that would write more than the one `key = value` line asked for: a line break
/// would start a section of its own ([security] among them), a `=` or `:` in the key another key.
fn cfg_edit_allowed(section: &str, key: &str, value: &str) -> Result<(), String> {
    let broken = |s: &str| s.contains(['\n', '\r', '\0']);
    let section_name = section.trim();
    if HIDDEN_SECTIONS
        .iter()
        .any(|h| h.eq_ignore_ascii_case(section_name))
    {
        return Err(format!("Section [{section_name}] cannot be edited here."));
    }
    if section_name.is_empty()
        || key.trim().is_empty()
        || broken(section)
        || broken(key)
        || broken(value)
        || section.contains(['[', ']'])
        || key.contains(['=', ':', '[', ']'])
    {
        return Err("This setting cannot be saved: its name or value has characters odev.cfg does not allow.".into());
    }
    Ok(())
}

/// Change one value in place, keeping every other line, comment and order intact.
/// A backup of the original file is kept once, as `odev.cfg.odev-desk.bak`.
#[tauri::command]
pub fn set_odev_cfg(section: String, key: String, value: String) -> Result<(), String> {
    cfg_edit_allowed(&section, &key, &value)?;
    let path = odev_cfg_path();
    let text = fs::read_to_string(&path).unwrap_or_default();
    let backup = path.with_extension("cfg.odev-desk.bak");
    if !backup.exists() && !text.is_empty() {
        write_private(&backup, &text)?;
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
    write_atomic(&path, &out, None)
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
    if !canonical.exists() && !migrate_agents_md(base_home, hist_dir, &canonical) {
        return;
    }
    let Ok(canonical_bytes) = fs::read(&canonical) else {
        return;
    };
    for &(_, rel) in AGENT_MD_TARGETS {
        link_agent_md(&base_home.join(rel), &canonical, &canonical_bytes);
    }
}

/// The agents' own instruction files that are real, non-empty files.
fn real_agent_md_files(base_home: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    AGENT_MD_TARGETS
        .iter()
        .map(|&(_, rel)| base_home.join(rel))
        .filter(|p| !p.is_symlink() && p.is_file())
        .filter_map(|p| fs::read(&p).ok().map(|bytes| (p, bytes)))
        .filter(|(_, bytes)| !bytes.is_empty())
        .collect()
}

/// Create the missing canonical file from the agents' files when they all agree; false when
/// there is nothing (or nothing unambiguous) to migrate, or it could not be written.
fn migrate_agents_md(base_home: &Path, hist_dir: &Path, canonical: &Path) -> bool {
    if canonical.is_symlink() {
        return false;
    }
    let real_files = real_agent_md_files(base_home);
    let Some((_, first)) = real_files.first() else {
        return false;
    };
    if real_files.iter().any(|(_, b)| b != first) {
        return false;
    }
    if !has_history(hist_dir) {
        if let Ok(text) = std::str::from_utf8(first) {
            let _ = snapshot(hist_dir, text);
        }
    }
    let parent_ok = canonical
        .parent()
        .is_none_or(|parent| fs::create_dir_all(parent).is_ok());
    if !parent_ok || fs::write(canonical, first).is_err() {
        return false;
    }
    for (p, _) in &real_files {
        let _ = replace_with_symlink(p, canonical);
    }
    true
}

/// Link one installed agent's instruction file to the canonical one, unless it is a real
/// file whose content differs.
fn link_agent_md(target: &Path, canonical: &Path, canonical_bytes: &[u8]) {
    if !target.parent().is_some_and(Path::is_dir) || target.is_symlink() {
        return;
    }
    if !target.exists() {
        let _ = create_file_symlink(target, canonical);
        return;
    }
    let same = target.is_file() && fs::read(target).is_ok_and(|b| b == canonical_bytes);
    if same {
        let _ = replace_with_symlink(target, canonical);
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

pub(crate) fn sync_agents_md_default() {
    let (_, hist_dir) = claude_md_paths();
    let base_home = home();
    sync_agents_md_in(&base_home, &hist_dir);
}

#[tauri::command]
pub fn agents_md_status() -> Vec<AgentMdTarget> {
    sync_agents_md_default();
    agents_md_status_in(&home())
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
    fn sync_links_missing_and_preserves_separate_target() {
        let home = temp_home("save");
        let hist = home.join("history");
        fs::create_dir_all(home.join(".claude")).unwrap();
        fs::create_dir_all(home.join(".gemini")).unwrap();
        fs::create_dir_all(home.join(".agents")).unwrap();
        fs::write(home.join(".gemini/GEMINI.md"), "Keep Gemini\n").unwrap();
        fs::write(home.join(CANONICAL_AGENTS_MD), "Shared rules\n").unwrap();

        sync_agents_md_in(&home, &hist);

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_odev_cfg_edit_writes_one_line_only() {
        assert!(cfg_edit_allowed("ai", "net_filter", "on").is_ok());
        assert!(cfg_edit_allowed("security", "encryption_key", "x").is_err());
        assert!(cfg_edit_allowed(" Security ", "k", "x").is_err());
        assert!(cfg_edit_allowed("ai", "k", "x\n[security]\nencryption_key = y").is_err());
        assert!(cfg_edit_allowed("ai", "k = v\r", "x").is_err());
        assert!(cfg_edit_allowed("ai]\n[security", "k", "x").is_err());
        assert!(cfg_edit_allowed("ai", "k=v", "x").is_err());
        assert!(cfg_edit_allowed("ai", "", "x").is_err());
    }

    #[test]
    fn atomic_write_replaces_and_keeps_the_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("odesk-atomic-{}", std::process::id()));
        let file = dir.join("a.cfg");
        write_atomic(&file, "one", Some(0o640)).unwrap();
        write_atomic(&file, "two", None).unwrap();
        let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        let text = fs::read_to_string(&file).unwrap();
        let leftovers = fs::read_dir(&dir).unwrap().count();
        let _ = fs::remove_dir_all(&dir);
        assert_eq!((text.as_str(), mode, leftovers), ("two", 0o640, 1));
    }
}
