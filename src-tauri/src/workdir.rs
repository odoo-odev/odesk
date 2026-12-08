//! Whether a working directory is one odev's AI commands refuse to open in place.
//!
//! Mirrors `_resolve_sandbox_dirs` and `home_root_folders` of odev-plugin-ai
//! (common/mixins.py): the home directory itself, one of its XDG user folders
//! (Documents, Downloads...) and odev's own home make the run fall back silently to
//! `<odev home>/playground`.

use serde::Serialize;
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Serialize, Debug, PartialEq)]
pub struct WorkdirCheck {
    pub(crate) risky: bool,
    /// `"home"`, `"user_dir"`, `"odev_home"` or `"desk_config"`, `None` when not risky.
    pub(crate) reason: Option<String>,
    pub(crate) resolved: String,
    playground: String,
    /// odev plugins inside `path`: odev ai mounts them read-only over it, whatever the folder's
    /// own mode, as the agent must not change code odev runs outside its sandbox. Only one of
    /// them, added itself, is read-write.
    readonly_inside: Vec<String>,
}

/// `path` made absolute with `.` and `..` folded, without touching the filesystem.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// Like Python's non-strict `Path.resolve()`: symlinks of the longest existing ancestor
/// resolved, the missing rest appended as is.
fn resolve(path: &Path) -> PathBuf {
    let path = lexical(path);
    let mut existing = path.as_path();
    let mut rest = Vec::new();
    loop {
        if let Ok(real) = fs::canonicalize(existing) {
            return rest.iter().rev().fold(real, |acc, part| acc.join(part));
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_owned());
                existing = parent;
            }
            _ => return path,
        }
    }
}

fn expand_tilde(path: &str, home: &Path) -> PathBuf {
    match path.strip_prefix('~') {
        Some("") => home.to_path_buf(),
        Some(rest) if rest.starts_with('/') => home.join(rest.trim_start_matches('/')),
        _ => PathBuf::from(path),
    }
}

/// Value of a `XDG_*_DIR="..."` line of `user-dirs.dirs`.
fn user_dir_value(line: &str) -> Option<&str> {
    let (key, value) = line.trim().split_once('=')?;
    let key = key.trim();
    let valid_key = key.starts_with("XDG_")
        && key.ends_with("_DIR")
        && key.len() > "XDG__DIR".len()
        && key.chars().all(|c| c.is_ascii_uppercase() || c == '_');
    let value = value.trim().strip_prefix('"')?.strip_suffix('"')?;
    valid_key.then_some(value)
}

/// XDG user folders sitting directly under `home` (which is already resolved).
fn home_root_folders(home: &Path, config_home: &Path) -> Vec<PathBuf> {
    let Ok(text) = fs::read_to_string(config_home.join("user-dirs.dirs")) else {
        return vec![];
    };
    let home_str = home.display().to_string();
    text.lines()
        .filter_map(user_dir_value)
        .map(|v| {
            resolve(Path::new(
                &v.replace("${HOME}", &home_str).replace("$HOME", &home_str),
            ))
        })
        .filter(|p| p != home && p.parent() == Some(home))
        .collect()
}

/// odev's `HOME_PATH`: `~/odev` for legacy installs still having it, `~/odoo` otherwise.
pub(crate) fn odev_home(home: &Path) -> PathBuf {
    let legacy = home.join("odev");
    if legacy.is_dir() {
        legacy
    } else {
        home.join("odoo")
    }
}

/// Directories holding Odesk's own configuration and WebView storage: an agent must never get
/// access to them (otherwise it could widen its own extra folders, launchers or yolo flags).
pub(crate) fn protected_desk_dirs(home: &Path, config_home: &Path) -> Vec<PathBuf> {
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));
    vec![
        resolve(&config_home.join("odev-desk")),
        resolve(&data_home.join("com.odoo.odev-desk")),
        resolve(&home.join("Library/Application Support/com.odoo.odev-desk")),
        resolve(&home.join("Library/WebKit/com.odoo.odev-desk")),
    ]
}

fn touches_desk_config(target: &Path, home: &Path, config_home: &Path) -> bool {
    protected_desk_dirs(home, config_home)
        .iter()
        .any(|d| target.starts_with(d) || d.starts_with(target))
}

/// True when `path` is inside, equal to, or an ancestor of Odesk's own config/storage folders.
pub(crate) fn is_desk_config_path(path: &str) -> bool {
    let home = resolve(&dirs::home_dir().unwrap_or_default());
    let config_home = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let cwd = std::env::current_dir().unwrap_or_else(|_| home.clone());
    let target = resolve(&cwd.join(expand_tilde(path.trim(), &home)));
    touches_desk_config(&target, &home, &config_home)
}

fn risk_reason(
    target: &Path,
    home: &Path,
    config_home: &Path,
    odev: &Path,
) -> Option<&'static str> {
    if target == odev.join("playground") {
        // odev's own fallback: running from there or being sent there is the same run.
        None
    } else if target == home {
        Some("home")
    } else if touches_desk_config(target, home, config_home) {
        Some("desk_config")
    } else if home_root_folders(home, config_home)
        .iter()
        .any(|d| d == target)
    {
        Some("user_dir")
    } else if target.starts_with(odev) {
        Some("odev_home")
    } else {
        None
    }
}

/// Folders of the odev plugins (the links of `<config>/odev/plugins`) strictly inside `target`.
fn plugins_inside(target: &Path, config_home: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(config_home.join("odev/plugins")) else {
        return vec![];
    };
    let mut found: Vec<String> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_symlink()))
        .filter_map(|e| fs::canonicalize(e.path()).ok())
        .filter(|p| p != target && p.starts_with(target))
        .map(|p| p.display().to_string())
        .collect();
    found.sort();
    found
}

fn check(path: &str, home: &Path, config_home: &Path, cwd: &Path) -> WorkdirCheck {
    let home = resolve(home);
    let target = resolve(&cwd.join(expand_tilde(path.trim(), &home)));
    let odev = odev_home(&home);
    let reason = risk_reason(&target, &home, config_home, &resolve(&odev));
    WorkdirCheck {
        risky: reason.is_some(),
        reason: reason.map(str::to_string),
        resolved: target.display().to_string(),
        playground: odev.join("playground").display().to_string(),
        readonly_inside: plugins_inside(&target, config_home),
    }
}

/// Whether odev would ignore `path` as working directory and use its playground instead.
#[tauri::command]
pub fn check_workdir(path: String) -> WorkdirCheck {
    let home = dirs::home_dir().unwrap_or_default();
    let config_home = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let cwd = std::env::current_dir().unwrap_or_else(|_| home.clone());
    check(&path, &home, &config_home, &cwd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    /// Fake home with a `user-dirs.dirs`, removed on drop.
    struct FakeHome(PathBuf);

    impl FakeHome {
        fn new(legacy_odev: bool) -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!("odev-desk-wd-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            for sub in [
                "Documents",
                "Téléchargements",
                "Documents/project",
                ".config",
            ] {
                fs::create_dir_all(dir.join(sub)).unwrap();
            }
            fs::create_dir_all(dir.join(if legacy_odev { "odev" } else { "odoo" })).unwrap();
            fs::write(
                dir.join(".config/user-dirs.dirs"),
                "# comment\n\
                 XDG_DOCUMENTS_DIR=\"$HOME/Documents\"\n\
                 XDG_DOWNLOAD_DIR=\"${HOME}/Téléchargements\"\n\
                 XDG_DESKTOP_DIR=\"$HOME/\"\n\
                 XDG_MUSIC_DIR=\"/mnt/music\"\n\
                 XDG_PICTURES_DIR=\"$HOME/Media/Pictures\"\n",
            )
            .unwrap();
            FakeHome(fs::canonicalize(dir).unwrap())
        }

        fn check(&self, path: &str) -> WorkdirCheck {
            check(path, &self.0, &self.0.join(".config"), &self.0)
        }
    }

    impl Drop for FakeHome {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn reason(c: &WorkdirCheck) -> Option<&str> {
        c.reason.as_deref()
    }

    #[test]
    fn home_is_risky() {
        let h = FakeHome::new(false);
        for p in ["~", "~/", &h.0.display().to_string(), "~/Documents/.."] {
            let c = h.check(p);
            assert!(c.risky, "{p}");
            assert_eq!(reason(&c), Some("home"), "{p}");
            assert_eq!(c.resolved, h.0.display().to_string());
        }
    }

    #[test]
    fn user_dirs_are_risky_but_not_their_subfolders() {
        let h = FakeHome::new(false);
        assert_eq!(reason(&h.check("~/Documents")), Some("user_dir"));
        assert_eq!(reason(&h.check("~/Téléchargements")), Some("user_dir"));
        assert_eq!(reason(&h.check("~/Documents/project")), None);
        // Not directly under home, or outside it: not guarded.
        assert_eq!(reason(&h.check("~/Media/Pictures")), None);
        assert_eq!(reason(&h.check("/mnt/music")), None);
        // Not a configured user dir and does not expose Odesk's config.
        assert_eq!(reason(&h.check("~/.cache")), None);
    }

    #[test]
    fn desk_config_paths_are_guarded() {
        let h = FakeHome::new(false);
        assert_eq!(reason(&h.check("~/.config/odev-desk")), Some("desk_config"));
        assert_eq!(
            reason(&h.check("~/.config/odev-desk/projects.json")),
            Some("desk_config")
        );
        // Parent folders that would expose Odesk's config/storage are also guarded.
        assert_eq!(reason(&h.check("~/.config")), Some("desk_config"));
        assert_eq!(
            reason(&h.check("~/.local/share/com.odoo.odev-desk")),
            Some("desk_config")
        );
    }

    #[test]
    fn odev_home_and_inside_are_risky() {
        let h = FakeHome::new(false);
        assert_eq!(reason(&h.check("~/odoo")), Some("odev_home"));
        assert_eq!(reason(&h.check("~/odoo/worktrees/x")), Some("odev_home"));
        assert_eq!(reason(&h.check("~/odoo/playground")), None);
        assert_eq!(
            reason(&h.check("~/odoo/playground/project")),
            Some("odev_home")
        );
        assert_eq!(reason(&h.check("~/odev")), None);
        let c = h.check("~/Documents/project");
        assert!(!c.risky);
        assert_eq!(
            c.playground,
            h.0.join("odoo/playground").display().to_string()
        );
    }

    #[test]
    fn legacy_odev_home_wins_when_present() {
        let h = FakeHome::new(true);
        assert_eq!(reason(&h.check("~/odev/plugins")), Some("odev_home"));
        assert_eq!(reason(&h.check("~/odoo")), None);
        assert_eq!(
            h.check("~").playground,
            h.0.join("odev/playground").display().to_string()
        );
    }

    #[test]
    fn missing_paths_are_resolved_lexically() {
        let h = FakeHome::new(false);
        let c = h.check("~/nowhere/../Documents/./new");
        assert!(!c.risky);
        assert_eq!(c.resolved, h.0.join("Documents/new").display().to_string());
        assert_eq!(reason(&h.check("relative/../Documents")), Some("user_dir"));
    }

    #[test]
    fn plugins_inside_are_listed() {
        let h = FakeHome::new(false);
        let repos = h.0.join("Documents/project/odoo-odev");
        for p in ["odev-plugin-ai", "odev-plugin-project", "other"] {
            fs::create_dir_all(repos.join(p)).unwrap();
        }
        let links = h.0.join(".config/odev/plugins");
        fs::create_dir_all(&links).unwrap();
        for p in ["odev-plugin-ai", "odev-plugin-project"] {
            std::os::unix::fs::symlink(repos.join(p), links.join(p)).unwrap();
        }
        let ai = repos.join("odev-plugin-ai").display().to_string();
        let project = repos.join("odev-plugin-project").display().to_string();
        assert_eq!(
            h.check("~/Documents/project").readonly_inside,
            vec![ai.clone(), project]
        );
        // The plugin itself, or a folder beside it: nothing mounted over it.
        assert!(h.check(&ai).readonly_inside.is_empty());
        assert!(h
            .check("~/Documents/project/odoo-odev/other")
            .readonly_inside
            .is_empty());
    }

    #[test]
    fn missing_config_guards_only_home() {
        let h = FakeHome::new(false);
        fs::remove_file(h.0.join(".config/user-dirs.dirs")).unwrap();
        assert_eq!(reason(&h.check("~/Documents")), None);
        assert_eq!(reason(&h.check("~")), Some("home"));
    }
}
