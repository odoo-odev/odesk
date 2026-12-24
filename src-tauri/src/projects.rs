//! Project and launcher settings stored as a flat JSON file in
//! `~/.config/odev-desk/projects.json`.

use crate::audit;
use crate::config::{desk_dir, write_private};
use crate::workdir;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupSetting {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub yolo: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dirs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LauncherOverride {
    pub folder: String,
    pub template: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectsConfig {
    #[serde(default)]
    pub project_dirs: BTreeMap<String, Vec<String>>,
    /// Settings of the groups that came before spaces: only read, once, by the UI that turns
    /// them into spaces, then saved empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub group_settings: BTreeMap<String, GroupSetting>,
    #[serde(default)]
    pub launchers: Vec<LauncherOverride>,
    #[serde(default)]
    pub project_agent: BTreeMap<String, String>,
    #[serde(default)]
    pub project_yolo: BTreeMap<String, bool>,
    #[serde(default)]
    pub allow_yolo: bool,
}

pub(crate) fn projects_file() -> PathBuf {
    desk_dir().join("projects.json")
}

fn clean_dirs(dirs: Vec<String>) -> Result<Vec<String>, String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in dirs {
        let dir = raw.trim().to_string();
        if dir.is_empty() || !seen.insert(dir.clone()) {
            continue;
        }
        if workdir::is_desk_config_path(&dir) {
            return Err(format!(
                "Cannot expose Odesk configuration directory to an agent: {dir}"
            ));
        }
        out.push(dir);
    }
    Ok(out)
}

fn normalize_config(mut cfg: ProjectsConfig) -> Result<ProjectsConfig, String> {
    let mut clean_projects = BTreeMap::new();
    for (folder, dirs) in cfg.project_dirs {
        let key = folder.trim().to_string();
        let cleaned = clean_dirs(dirs)?;
        if !key.is_empty() && !cleaned.is_empty() {
            clean_projects.insert(key, cleaned);
        }
    }
    cfg.project_dirs = clean_projects;

    cfg.launchers
        .retain(|l| !l.folder.trim().is_empty() && !l.template.trim().is_empty());
    cfg.project_agent
        .retain(|k, v| !k.trim().is_empty() && !v.trim().is_empty());
    cfg.project_yolo.retain(|k, _| !k.trim().is_empty());
    Ok(cfg)
}

fn read_at(path: &Path) -> Result<ProjectsConfig, String> {
    if !path.exists() {
        return Ok(ProjectsConfig::default());
    }
    let text =
        fs::read_to_string(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    if text.trim().is_empty() {
        return Ok(ProjectsConfig::default());
    }
    serde_json::from_str(&text).map_err(|e| format!("Invalid {}: {e}", path.display()))
}

fn write_at(path: &Path, cfg: &ProjectsConfig) -> Result<(), String> {
    let text = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    write_private(path, &format!("{text}\n"))
}

#[tauri::command]
pub fn get_projects_config() -> Result<ProjectsConfig, String> {
    read_at(&projects_file())
}

#[tauri::command]
pub fn save_projects_config(config: ProjectsConfig) -> Result<ProjectsConfig, String> {
    let path = projects_file();
    let prev = read_at(&path).unwrap_or_default();
    let mut normalized = normalize_config(config)?;
    // The groups' settings wait for `spaces_from_groups`: the UI no longer holds them.
    normalized.group_settings = prev.group_settings.clone();
    write_at(&path, &normalized)?;
    if prev.project_dirs != normalized.project_dirs {
        audit::record(
            "dirs.project",
            json!({ "projects": normalized.project_dirs.len() }),
        );
    }
    Ok(normalized)
}

/// A group of the list as the UI kept it, before spaces.
#[derive(Debug, Clone, Deserialize)]
pub struct OldGroup {
    pub id: String,
    pub name: String,
}

fn has_settings(gs: &GroupSetting) -> bool {
    gs != &GroupSetting::default()
}

/// A space id not taken yet: the name's, numbered when it is.
fn free_id(name: &str, taken: &HashSet<String>) -> String {
    let base = Some(crate::profiles::slugify(name))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "space".into());
    let mut id = base.clone();
    let mut n = 2;
    while taken.contains(&id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

/// The spaces the groups become: their folders, colour and settings. Default holds every folder
/// moved nowhere else, so with settings of its own it covers the home folder.
fn spaces_of(
    groups: &[OldGroup],
    folders: &BTreeMap<String, String>,
    settings: &BTreeMap<String, GroupSetting>,
    taken: &mut HashSet<String>,
) -> Vec<crate::profiles::Profile> {
    let mut out = Vec::new();
    for g in groups {
        let gs = settings.get(&g.id).cloned().unwrap_or_default();
        let mut roots: Vec<String> = folders
            .iter()
            .filter(|(_, id)| **id == g.id)
            .map(|(f, _)| f.clone())
            .collect();
        if g.id == "default" {
            if !has_settings(&gs) {
                continue;
            }
            if roots.is_empty() {
                roots.push("~".into());
            }
        } else if roots.is_empty() && !has_settings(&gs) {
            continue;
        }
        let id = free_id(&g.name, taken);
        taken.insert(id.clone());
        out.push(crate::profiles::Profile {
            id,
            name: g.name.clone(),
            roots,
            launcher: gs.launcher,
            accent: gs.color,
            odoo_features: true,
            commit_prompt: None,
            browser: None,
            yolo: gs.yolo,
            agent: gs.agent,
            dirs: gs.dirs,
        });
    }
    out
}

fn spaces_from_groups_at(
    projects: &Path,
    profiles: &Path,
    groups: &[OldGroup],
    folders: &BTreeMap<String, String>,
) -> Result<Vec<crate::profiles::Profile>, String> {
    let mut cfg = read_at(projects)?;
    let mut all = crate::profiles::read_profiles_at(profiles)?;
    let mut taken: HashSet<String> = all.iter().map(|p| p.id.clone()).collect();
    let made = spaces_of(groups, folders, &cfg.group_settings, &mut taken);
    if !made.is_empty() {
        all.extend(made.iter().cloned());
        crate::profiles::replace_profiles_at(profiles, all)?;
    }
    if !cfg.group_settings.is_empty() {
        cfg.group_settings.clear();
        write_at(projects, &cfg)?;
    }
    Ok(made)
}

/// Turn the groups of the list (kept by the UI) and their settings (kept here) into spaces, once.
/// Returns the spaces made, none when there was nothing to turn.
#[tauri::command]
pub fn spaces_from_groups(
    groups: Vec<OldGroup>,
    folders: BTreeMap<String, String>,
) -> Result<Vec<crate::profiles::Profile>, String> {
    let made = spaces_from_groups_at(
        &projects_file(),
        &crate::profiles::profiles_file(),
        &groups,
        &folders,
    )?;
    if !made.is_empty() {
        audit::record("spaces.from_groups", json!({ "spaces": made.len() }));
    }
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_file() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("odev-desk-proj-{}-{n}.json", std::process::id()))
    }

    #[test]
    fn roundtrip_and_cleanup() {
        let path = temp_file();
        let mut cfg = ProjectsConfig::default();
        cfg.project_dirs.insert(
            "/tmp/repo".into(),
            vec!["/tmp/a".into(), "/tmp/a".into(), " ".into()],
        );
        let norm = normalize_config(cfg).unwrap();
        write_at(&path, &norm).unwrap();
        let loaded = read_at(&path).unwrap();
        assert_eq!(loaded.project_dirs["/tmp/repo"], vec!["/tmp/a"]);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn rejects_desk_config_dir() {
        let mut cfg = ProjectsConfig::default();
        cfg.project_dirs
            .insert("/tmp/repo".into(), vec!["~/.config/odev-desk".into()]);
        assert!(normalize_config(cfg).is_err());
    }

    #[test]
    fn groups_become_spaces_once() {
        let projects = temp_file();
        let profiles = temp_file();
        let mut cfg = ProjectsConfig::default();
        cfg.group_settings.insert(
            "g1".into(),
            GroupSetting {
                color: Some("#e5484d".into()),
                agent: Some("copilot".into()),
                dirs: vec!["/tmp/shared".into()],
                ..Default::default()
            },
        );
        cfg.group_settings.insert(
            "default".into(),
            GroupSetting {
                yolo: true,
                ..Default::default()
            },
        );
        write_at(&projects, &cfg).unwrap();
        fs::write(
            &profiles,
            r#"[{"id":"client-a","name":"Perso","roots":["~/perso"]}]"#,
        )
        .unwrap();
        let groups = vec![
            OldGroup {
                id: "default".into(),
                name: "Tout".into(),
            },
            OldGroup {
                id: "g1".into(),
                name: "Client A".into(),
            },
            OldGroup {
                id: "g2".into(),
                name: "Empty".into(),
            },
        ];
        let folders = BTreeMap::from([("/w/a".to_string(), "g1".to_string())]);

        let made = spaces_from_groups_at(&projects, &profiles, &groups, &folders).unwrap();
        assert_eq!(made.len(), 2);
        assert_eq!(made[0].roots, vec!["~"]);
        assert!(made[0].yolo);
        // Its name's id is taken: numbered.
        assert_eq!(made[1].id, "client-a-2");
        assert_eq!(made[1].roots, vec!["/w/a"]);
        assert_eq!(made[1].accent.as_deref(), Some("#e5484d"));
        assert_eq!(made[1].dirs, vec!["/tmp/shared"]);
        assert_eq!(
            crate::profiles::read_profiles_at(&profiles).unwrap().len(),
            3
        );
        assert!(read_at(&projects).unwrap().group_settings.is_empty());

        // Settings gone: only groups with folders would come again, and the UI forgets them.
        let again =
            spaces_from_groups_at(&projects, &profiles, &groups[..1], &BTreeMap::new()).unwrap();
        assert!(again.is_empty());
        let _ = fs::remove_file(&projects);
        let _ = fs::remove_file(&profiles);
    }
}
