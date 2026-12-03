//! Repositories inside a folder that is not one itself: a workspace holding `odoo`,
//! `enterprise` and a client's repository side by side, as VS Code lists them.

use std::path::Path;

/// How deep below the folder repositories are looked for.
const DEPTH: usize = 2;
/// At most this many: a folder of hundreds of clones is not a workspace to show.
const CAP: usize = 40;
/// Folders never searched: dependencies and build output, never a repository of the user.
const SKIP: &[&str] = &[
    "node_modules",
    "target",
    "venv",
    ".venv",
    "__pycache__",
    "dist",
    "build",
];

/// The repositories under `path` (not `path` itself), up to [`DEPTH`] levels down, sorted.
/// A repository's own subfolders are not searched; symbolic links are not followed.
pub fn find(path: &Path) -> Vec<String> {
    let mut out = Vec::new();
    walk(path, DEPTH, &mut out);
    out.sort();
    out
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<String>) {
    if depth == 0 || out.len() >= CAP {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut dirs: Vec<_> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            !name.starts_with('.') && !SKIP.contains(&name)
        })
        .collect();
    dirs.sort();
    for sub in dirs {
        if out.len() >= CAP {
            return;
        }
        if sub.join(".git").exists() {
            out.push(sub.to_string_lossy().into_owned());
        } else {
            walk(&sub, depth - 1, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn repos_two_levels_down_not_inside_one() {
        let tmp = std::env::temp_dir().join(format!("odesk-nested-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        for d in [
            "odoo/.git",
            "odoo/addons/inner/.git",
            "src/client/.git",
            "src/deep/er/repo/.git",
            "node_modules/pkg/.git",
            ".hidden/.git",
        ] {
            fs::create_dir_all(tmp.join(d)).unwrap();
        }
        // A worktree's `.git` is a file.
        fs::create_dir_all(tmp.join("wt")).unwrap();
        fs::write(tmp.join("wt/.git"), "gitdir: elsewhere").unwrap();
        let found: Vec<String> = find(&tmp)
            .iter()
            .map(|p| {
                p.strip_prefix(&format!("{}/", tmp.display()))
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(found, ["odoo", "src/client", "wt"]);
        fs::remove_dir_all(&tmp).unwrap();
    }
}
