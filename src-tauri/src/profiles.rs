//! Spaces (called profiles in the code and in `~/.config/odev-desk/profiles.json`).
//!
//! Each space binds a set of root folders (e.g. `~/odoo`, `~/perso`) to the defaults of the
//! conversations working there: accent colour, AI, extra folders, launcher template, Odoo UI
//! toggle, commit prompt, browser and yolo mode. A conversation's space is resolved from its
//! working directory by longest matching root.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// Stable identifier (e.g. `"odoo"`, `"perso"`). Derived from `name` if omitted.
    #[serde(default)]
    pub id: String,
    /// Display name shown in the UI (e.g. `"Odoo"`, `"Perso"`).
    pub name: String,
    /// Root directories belonging to this profile (supports `~` expansion).
    #[serde(default)]
    pub roots: Vec<String>,
    /// Default launcher command template for this profile (e.g. `"odev ai"`, `"sarang -y"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher: Option<String>,
    /// Optional accent colour (CSS hex, e.g. `"#714b67"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    /// Whether Odoo-specific UI controls are enabled for this profile.
    #[serde(default = "default_true")]
    pub odoo_features: bool,
    /// Optional custom commit-message prompt for this profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_prompt: Option<String>,
    /// Optional browser command for opening URLs in this profile (e.g. `"firefox"`,
    /// `"google-chrome --profile-directory='Profile 2'"`). Falls back to the global browser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<String>,
    /// New conversations in this profile start in yolo mode. Only ever applied once the command
    /// line authorized yolo (`odesk --yolo on`); the app offers the switch only then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub yolo: bool,
    /// The AI its new conversations start with (`"claude"`, `"copilot"`…), when not their folder's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Other folders every conversation of the space can open, on top of its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dirs: Vec<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ProfilesFile {
    List(Vec<Profile>),
    Wrapped { profiles: Vec<Profile> },
}

pub(crate) fn profiles_file() -> PathBuf {
    crate::config::desk_dir().join("profiles.json")
}

pub(crate) fn slugify(name: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    slug.trim_end_matches('-').to_string()
}

fn clean_opt(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn clean_vec(values: Vec<String>) -> Vec<String> {
    values
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn normalize_profile(mut profile: Profile) -> Result<Profile, String> {
    profile.name = profile.name.trim().to_string();
    if profile.name.is_empty() {
        return Err("Profile name cannot be empty.".into());
    }
    profile.id = profile.id.trim().to_lowercase();
    if profile.id.is_empty() {
        profile.id = slugify(&profile.name);
    }
    if !is_valid_id(&profile.id) {
        return Err(format!("Invalid profile id: {}", profile.id));
    }
    profile.roots = clean_vec(profile.roots);
    profile.launcher = clean_opt(profile.launcher);
    profile.accent = clean_opt(profile.accent);
    profile.commit_prompt = clean_opt(profile.commit_prompt);
    profile.browser = clean_opt(profile.browser);
    profile.agent = clean_opt(profile.agent);
    let mut dirs: Vec<String> = Vec::new();
    for dir in clean_vec(profile.dirs) {
        if crate::workdir::is_desk_config_path(&dir) {
            return Err(format!(
                "Cannot expose Odesk configuration directory to an agent: {dir}"
            ));
        }
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    profile.dirs = dirs;
    Ok(profile)
}

fn expand_home_with(raw: &str, home: Option<&Path>) -> PathBuf {
    if raw == "~" {
        return home
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("~"));
    }
    if let (Some(rest), Some(h)) = (raw.strip_prefix("~/"), home) {
        return h.join(rest);
    }
    PathBuf::from(raw)
}

fn normalize_path(raw: &str, home: Option<&Path>) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let expanded = expand_home_with(trimmed, home);
    let mut normalized = PathBuf::new();
    for comp in expanded.components() {
        if comp != Component::CurDir {
            normalized.push(comp.as_os_str());
        }
    }
    if normalized.as_os_str().is_empty() {
        None
    } else {
        Some(normalized)
    }
}

/// `*` and `?` inside one folder name: `?` one character, `*` any run of them.
fn glob_segment(pat: &[char], name: &[char]) -> bool {
    match pat.split_first() {
        None => name.is_empty(),
        Some(('*', rest)) => (0..=name.len()).any(|i| glob_segment(rest, &name[i..])),
        Some((c, rest)) => name
            .split_first()
            .is_some_and(|(n, tail)| (*c == '?' || c == n) && glob_segment(rest, tail)),
    }
}

/// Whether `target` is the folder `pat` names or one inside it; `**` spans any number of folders.
fn glob_prefix(pat: &[Vec<char>], target: &[Vec<char>]) -> bool {
    let Some((first, rest)) = pat.split_first() else {
        return true;
    };
    if first.iter().collect::<String>() == "**" {
        return glob_prefix(rest, target) || (!target.is_empty() && glob_prefix(pat, &target[1..]));
    }
    target
        .split_first()
        .is_some_and(|(t, tail)| glob_segment(first, t) && glob_prefix(rest, tail))
}

fn segments(path: &Path) -> Vec<Vec<char>> {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().chars().collect())
        .collect()
}

fn resolve_in(profiles: &[Profile], cwd: &str, home: Option<&Path>) -> Option<Profile> {
    let target = segments(&normalize_path(cwd, home)?);
    let mut best: Option<(usize, &Profile)> = None;
    for profile in profiles {
        for root in &profile.roots {
            let Some(norm_root) = normalize_path(root, home) else {
                continue;
            };
            if glob_prefix(&segments(&norm_root), &target) {
                // The most specific root wins: a wildcard counts for less than a letter.
                let text = norm_root.to_string_lossy();
                let score = text.len() - text.matches(['*', '?']).count();
                if best.is_none_or(|(best_len, _)| score > best_len) {
                    best = Some((score, profile));
                }
            }
        }
    }
    best.map(|(_, p)| p.clone())
}

/// Resolve the profile matching `cwd` from an already-loaded slice of profiles.
pub(crate) fn resolve_profile_in(profiles: &[Profile], cwd: &str) -> Option<Profile> {
    let home = dirs::home_dir();
    resolve_in(profiles, cwd, home.as_deref())
}

pub(crate) fn read_profiles_at(path: &Path) -> Result<Vec<Profile>, String> {
    let text = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let raw = match serde_json::from_str::<ProfilesFile>(&text).map_err(|e| e.to_string())? {
        ProfilesFile::List(list) | ProfilesFile::Wrapped { profiles: list } => list,
    };
    raw.into_iter().map(normalize_profile).collect()
}

fn write_profiles_at(path: &Path, profiles: &[Profile]) -> Result<(), String> {
    let text = serde_json::to_string_pretty(profiles).map_err(|e| e.to_string())?;
    crate::config::write_atomic(path, &format!("{text}\n"), None)
}

/// Load all configured profiles, falling back to an empty list on read/parse error.
pub(crate) fn load_profiles() -> Vec<Profile> {
    read_profiles_at(&profiles_file()).unwrap_or_default()
}

fn upsert_profile_at(path: &Path, profile: Profile) -> Result<Profile, String> {
    let normalized = normalize_profile(profile)?;
    let mut all = read_profiles_at(path)?;
    if let Some(existing) = all.iter_mut().find(|p| p.id == normalized.id) {
        *existing = normalized.clone();
    } else {
        all.push(normalized.clone());
    }
    write_profiles_at(path, &all)?;
    Ok(normalized)
}

pub(crate) fn replace_profiles_at(
    path: &Path,
    profiles: Vec<Profile>,
) -> Result<Vec<Profile>, String> {
    let mut seen = HashSet::new();
    let mut normalized = Vec::with_capacity(profiles.len());
    for profile in profiles {
        let p = normalize_profile(profile)?;
        if !seen.insert(p.id.clone()) {
            return Err(format!("Duplicate profile id: {}", p.id));
        }
        normalized.push(p);
    }
    let before = read_profiles_at(path).unwrap_or_default();
    write_profiles_at(path, &normalized)?;
    let dirs_of = |list: &[Profile]| -> Vec<(String, Vec<String>)> {
        list.iter()
            .map(|p| (p.id.clone(), p.dirs.clone()))
            .collect()
    };
    if dirs_of(&before) != dirs_of(&normalized) {
        crate::audit::record(
            "dirs.space",
            serde_json::json!({ "spaces": normalized.iter().filter(|p| !p.dirs.is_empty()).count() }),
        );
    }
    Ok(normalized)
}

/// Take `dir` out of the extra folders of space `id` (Settings → Folders, the audit's ✕).
pub(crate) fn remove_profile_dir(id: &str, dir: &str) -> Result<(), String> {
    let path = profiles_file();
    let mut all = read_profiles_at(&path)?;
    if let Some(p) = all.iter_mut().find(|p| p.id == id) {
        p.dirs.retain(|d| d != dir);
    }
    write_profiles_at(&path, &all)
}

fn delete_profile_at(path: &Path, id: &str) -> Result<bool, String> {
    let mut all = read_profiles_at(path)?;
    let before = all.len();
    all.retain(|p| p.id != id);
    let removed = all.len() != before;
    if removed {
        write_profiles_at(path, &all)?;
    }
    Ok(removed)
}

/// List all profiles configured in `~/.config/odev-desk/profiles.json`.
#[tauri::command]
pub fn list_profiles() -> Result<Vec<Profile>, String> {
    read_profiles_at(&profiles_file())
}

/// Return a single profile by its `id`, if it exists.
#[tauri::command]
pub fn get_profile(id: String) -> Result<Option<Profile>, String> {
    let all = read_profiles_at(&profiles_file())?;
    Ok(all.into_iter().find(|p| p.id == id))
}

/// Create or update a profile in `~/.config/odev-desk/profiles.json`.
#[tauri::command]
pub fn save_profile(profile: Profile) -> Result<Profile, String> {
    upsert_profile_at(&profiles_file(), profile)
}

/// Replace the full ordered list of profiles in `~/.config/odev-desk/profiles.json`.
#[tauri::command]
pub fn save_profiles(profiles: Vec<Profile>) -> Result<Vec<Profile>, String> {
    replace_profiles_at(&profiles_file(), profiles)
}

/// Delete a profile by `id` from `~/.config/odev-desk/profiles.json`.
#[tauri::command]
pub fn delete_profile(id: String) -> Result<bool, String> {
    delete_profile_at(&profiles_file(), &id)
}

/// Resolve the profile matching `cwd` by longest matching root.
#[tauri::command]
pub fn resolve_profile(cwd: String) -> Result<Option<Profile>, String> {
    let all = read_profiles_at(&profiles_file())?;
    Ok(resolve_profile_in(&all, &cwd))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: &str, name: &str, roots: &[&str]) -> Profile {
        Profile {
            id: id.into(),
            name: name.into(),
            roots: roots.iter().map(|s| (*s).into()).collect(),
            launcher: None,
            accent: None,
            odoo_features: true,
            commit_prompt: None,
            browser: None,
            yolo: false,
            agent: None,
            dirs: Vec::new(),
        }
    }

    #[test]
    fn resolves_longest_matching_root_and_respects_boundaries() {
        let home = Path::new("/home/alice");
        let profiles = vec![
            sample("perso", "Perso", &["~/perso/"]),
            sample("odoo", "Odoo", &["~/odoo", "~/perso/odoo-client"]),
        ];

        let p1 = resolve_in(&profiles, "/home/alice/perso/odev-desk", Some(home));
        assert_eq!(p1.as_ref().map(|p| p.id.as_str()), Some("perso"));

        let p2 = resolve_in(&profiles, "~/perso/odoo-client/custom", Some(home));
        assert_eq!(p2.as_ref().map(|p| p.id.as_str()), Some("odoo"));

        // Sibling directory sharing a string prefix must not match.
        let p3 = resolve_in(&profiles, "/home/alice/perso2/app", Some(home));
        assert!(p3.is_none());

        // Exact root match works.
        let p4 = resolve_in(&profiles, "/home/alice/odoo", Some(home));
        assert_eq!(p4.as_ref().map(|p| p.id.as_str()), Some("odoo"));
    }

    #[test]
    fn roots_accept_globs() {
        let home = Path::new("/home/alice");
        let profiles = vec![
            sample("odoo", "Odoo", &["~/odoo"]),
            sample("ai", "AI", &["~/odoo/ps/odev-plugin-ai*"]),
            sample("deep", "Deep", &["~/src/**/client-?"]),
        ];
        let id = |cwd: &str| resolve_in(&profiles, cwd, Some(home)).map(|p| p.id);

        assert_eq!(
            id("/home/alice/odoo/ps/odev-plugin-ai-tools/src").as_deref(),
            Some("ai")
        );
        assert_eq!(
            id("/home/alice/odoo/ps/odev-plugin-ai").as_deref(),
            Some("ai")
        );
        // The wildcard stays inside one folder name.
        assert_eq!(
            id("/home/alice/odoo/ps/odev-plugin-x").as_deref(),
            Some("odoo")
        );
        assert_eq!(
            id("/home/alice/src/a/b/client-1/app").as_deref(),
            Some("deep")
        );
        assert_eq!(id("/home/alice/src/client-2").as_deref(), Some("deep"));
        assert_eq!(id("/home/alice/src/a/client-12"), None);
    }

    #[test]
    fn parses_wrapped_and_list_formats_with_defaults() {
        let dir = std::env::temp_dir().join(format!("odev-desk-profiles-{}", std::process::id()));
        let file = dir.join("profiles.json");
        let _ = fs::remove_dir_all(&dir);

        assert!(read_profiles_at(&file).unwrap().is_empty());

        fs::create_dir_all(&dir).unwrap();
        fs::write(
            &file,
            r#"{"profiles":[{"name":"Perso Dev","roots":["~/perso"],"launcher":"sarang -y","odoo_features":false}]}"#,
        )
        .unwrap();
        let loaded = read_profiles_at(&file).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, "perso-dev");
        assert!(!loaded[0].odoo_features);
        assert_eq!(loaded[0].launcher.as_deref(), Some("sarang -y"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn crud_round_trip_and_validation() {
        let name = format!("odev-desk-profiles-crud-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let file = dir.join("profiles.json");
        let _ = fs::remove_dir_all(&dir);

        let saved = upsert_profile_at(&file, sample("", "Odoo", &["~/odoo"])).unwrap();
        assert_eq!(saved.id, "odoo");

        let mut updated = saved.clone();
        updated.accent = Some("#714b67".into());
        upsert_profile_at(&file, updated).unwrap();
        let all = read_profiles_at(&file).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].accent.as_deref(), Some("#714b67"));

        let dup_list = vec![sample("a", "A", &[]), sample("a", "A2", &[])];
        let dup = replace_profiles_at(&file, dup_list);
        assert!(dup.is_err());

        let mut with_dirs = sample("odoo", "Odoo", &["~/odoo"]);
        with_dirs.dirs = vec![" /tmp/a ".into(), "/tmp/a".into(), String::new()];
        with_dirs.agent = Some(" copilot ".into());
        let saved = replace_profiles_at(&file, vec![with_dirs]).unwrap();
        assert_eq!(saved[0].dirs, vec!["/tmp/a"]);
        assert_eq!(saved[0].agent.as_deref(), Some("copilot"));
        let mut exposing = sample("odoo", "Odoo", &[]);
        exposing.dirs = vec!["~/.config/odev-desk".into()];
        assert!(replace_profiles_at(&file, vec![exposing]).is_err());

        assert!(delete_profile_at(&file, "odoo").unwrap());
        assert!(!delete_profile_at(&file, "odoo").unwrap());
        assert!(read_profiles_at(&file).unwrap().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
