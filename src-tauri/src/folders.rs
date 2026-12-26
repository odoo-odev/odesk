//! The folders offered to start a conversation in, or to add to one: those already worked in, and
//! the ones a search finds on this computer. Only names are read, and only for the user's eyes:
//! the AI gets nothing before a folder is picked. One a conversation cannot open (deleted, or
//! refused by `workdir`) is never offered.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const FOUND_MAX: usize = 12;
/// Past this, what was found so far, nearest first.
const FIND_TIME: Duration = Duration::from_millis(1500);
const DEPTH_MAX: usize = 5;
const SKIPPED: &[&str] = &["node_modules", "__pycache__", "target", "venv"];
/// macOS asks the user before an app reads these: a search must not raise that question.
const MAC_ASKS: &[&str] = &[
    "Desktop",
    "Downloads",
    "Library",
    "Movies",
    "Music",
    "Pictures",
];

fn usable(path: &str) -> bool {
    !crate::workdir::check_workdir(path.to_string()).risky && Path::new(path).is_dir()
}

/// The folders of the conversations, last used first, then `more`: each once, usable ones only.
#[tauri::command]
pub async fn usable_folders(more: Vec<String>) -> Vec<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let used = crate::sessions::folders();
        kept(used.into_iter().chain(more), usable)
    })
    .await
    .unwrap_or_default()
}

fn kept(folders: impl Iterator<Item = String>, usable: impl Fn(&str) -> bool) -> Vec<String> {
    let mut seen = HashSet::new();
    folders
        .filter(|f| seen.insert(f.clone()))
        .filter(|f| usable(f))
        .collect()
}

/// Those of `dirs` that are no longer there: deleted, moved, or on a disk not plugged in.
#[tauri::command]
pub async fn missing_folders(dirs: Vec<String>) -> Vec<String> {
    tauri::async_runtime::spawn_blocking(move || missing(dirs))
        .await
        .unwrap_or_default()
}

fn missing(dirs: Vec<String>) -> Vec<String> {
    dirs.into_iter()
        .filter(|d| !Path::new(&crate::workdir::check_workdir(d.clone()).resolved).is_dir())
        .collect()
}

/// The folders of this computer that `query` names, best first: in `near` (where the user keeps
/// their projects) and beside the folders already used, then in the personal folder.
#[tauri::command]
pub async fn find_folders(query: String, near: Vec<String>) -> Vec<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let home = dirs::home_dir().unwrap_or_default();
        let mut from: Vec<PathBuf> = near.iter().map(PathBuf::from).collect();
        from.extend(
            crate::sessions::folders()
                .iter()
                .filter_map(|f| Path::new(f).parent())
                .filter(|p| p.starts_with(&home))
                .map(Path::to_path_buf),
        );
        from.push(home.clone());
        let found = find_under(&from, &home, &query, Instant::now() + FIND_TIME);
        found
            .into_iter()
            .filter(|f| usable(f))
            .take(FOUND_MAX)
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// How well a path answers the words, lower first; None when it does not. Every word is in the
/// path, at least one in the folder's own name.
fn rank(path: &Path, home: &Path, words: &[String]) -> Option<u8> {
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    let whole = path.strip_prefix(home).unwrap_or(path);
    let whole = whole.to_string_lossy().to_lowercase();
    if !words.iter().all(|w| whole.contains(w)) || !words.iter().any(|w| name.contains(w)) {
        return None;
    }
    let first = &words[0];
    Some(match () {
        () if name == *first => 0,
        () if name.starts_with(first.as_str()) => 1,
        () => 2,
    })
}

/// A linked git worktree: a copy of a project, whose `.git` is a file leading to the real one.
fn is_copy(dir: &Path) -> bool {
    let git = dir.join(".git");
    git.is_file() && fs::read_to_string(git).is_ok_and(|t| t.contains("/worktrees/"))
}

/// Whether a search looks at `entry`, a folder or a link: Some(true) for a link.
fn looked_at(entry: &fs::DirEntry, in_home: bool) -> Option<bool> {
    let name = entry.file_name().to_string_lossy().into_owned();
    let asks = cfg!(target_os = "macos") && in_home && MAC_ASKS.contains(&&*name);
    if name.starts_with('.') || asks || SKIPPED.contains(&&*name) {
        return None;
    }
    let kind = entry.file_type().ok()?;
    (kind.is_dir() || kind.is_symlink()).then_some(kind.is_symlink())
}

fn find_under(from: &[PathBuf], home: &Path, query: &str, until: Instant) -> Vec<String> {
    let query = query.to_lowercase().replace('~', "");
    let words: Vec<String> = query
        .split(|c: char| c.is_whitespace() || c == '/')
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    if words.is_empty() {
        return vec![];
    }
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    let mut queue: VecDeque<(PathBuf, usize)> = from.iter().map(|d| (d.clone(), 0)).collect();
    while let Some((dir, depth)) = queue.pop_front() {
        if Instant::now() > until {
            break;
        }
        // A project is found by its name, not by the folders of its code.
        if !seen.insert(dir.clone()) || (depth > 0 && dir.join(".git").exists()) {
            continue;
        }
        let Ok(disk) = fs::metadata(&dir).map(|m| m.dev()) else {
            continue;
        };
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let Some(link) = looked_at(&entry, dir == home) else {
                continue;
            };
            let path = entry.path();
            if let (Some(how), Some(text)) = (rank(&path, home, &words), path.to_str()) {
                // A link may lead to a file, or nowhere.
                if (link && !path.is_dir()) || is_copy(&path) {
                    continue;
                }
                found.push((how, depth, text.to_string()));
            }
            // A link could lead round in circles. Another disk, or an online drive mounted there, would be slow to go through.
            if !link && depth + 1 < DEPTH_MAX && entry.metadata().is_ok_and(|m| m.dev() == disk) {
                queue.push_back((path, depth + 1));
            }
        }
    }
    found.sort();
    let mut once = HashSet::new();
    found
        .into_iter()
        .map(|(_, _, path)| path)
        .filter(|p| once.insert(p.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tree(PathBuf);
    impl Tree {
        fn new(name: &str, dirs: &[&str]) -> Self {
            let root =
                std::env::temp_dir().join(format!("odesk-folders-{name}-{}", std::process::id()));
            for d in dirs {
                fs::create_dir_all(root.join(d)).unwrap();
            }
            Tree(root)
        }
        fn find(&self, query: &str) -> Vec<String> {
            let until = Instant::now() + Duration::from_secs(20);
            let root = self.0.display().to_string();
            find_under(&[self.0.clone(), self.0.clone()], &self.0, query, until)
                .iter()
                .map(|p| p.replace(&format!("{root}/"), ""))
                .collect()
        }
    }
    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_search_finds_projects_not_the_folders_of_their_code() {
        let t = Tree::new(
            "find",
            &[
                "work/acme/.git",
                "work/acme/acme_sale",
                "clients/Acme Belgium",
                "clients/old-acme",
                ".cache/acme",
                "work/node_modules/acme",
            ],
        );
        let all = ["work/acme", "clients/Acme Belgium", "clients/old-acme"];
        assert_eq!(t.find("acme"), all);
        assert_eq!(t.find("clients acme"), all[1..]);
        assert_eq!(t.find("~/work/ac"), ["work/acme"]);
        assert!(t.find("  ").is_empty() && t.find("nothing").is_empty());
    }

    #[test]
    fn a_link_to_a_folder_is_found_by_its_name_and_never_entered() {
        let t = Tree::new("link", &["perso/SoEz/infra-docs", "old/infra"]);
        let link = |to: &str, at: &str| std::os::unix::fs::symlink(to, t.0.join(at)).unwrap();
        link("SoEz", "perso/infra");
        link("..", "perso/loop");
        link("gone", "perso/infra-gone");
        let mut found = t.find("infra");
        found.sort();
        assert_eq!(found, ["old/infra", "perso/SoEz/infra-docs", "perso/infra"]);
    }

    #[test]
    fn a_copy_of_a_project_is_left_out_not_a_submodule() {
        let t = Tree::new("copy", &["work/acme/.git", "trees/acme", "sub/acme"]);
        let git = |at: &str, to: &str| fs::write(t.0.join(at).join(".git"), to).unwrap();
        git("trees/acme", "gitdir: /h/work/acme/.git/worktrees/acme\n");
        git("sub/acme", "gitdir: ../.git/modules/acme\n");
        assert_eq!(t.find("acme"), ["sub/acme", "work/acme"]);
    }

    #[test]
    fn folders_are_offered_once_and_only_when_usable() {
        let all = ["/b", "/gone", "/a", "/b"].map(str::to_string);
        assert_eq!(kept(all.into_iter(), |f| f != "/gone"), ["/b", "/a"]);
        let t = Tree::new("usable", &["here"]);
        assert!(usable(&t.0.join("here").display().to_string()));
        assert!(!usable(&t.0.join("deleted").display().to_string()));
        assert!(!usable("~"));
        let deleted = t.0.join("deleted").display().to_string();
        let here = t.0.join("here").display().to_string();
        assert_eq!(missing(vec![here, deleted.clone(), "~".into()]), [deleted]);
    }
}
