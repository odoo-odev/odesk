//! Files handed to a conversation: copied into its working folder, which the sandbox
//! of `odev ai` already exposes, so the agent can open them with an `@` mention.

use std::fs;
use std::path::{Path, PathBuf};

/// A file name Claude Code's `@` mentions read whole: spaces and shell-special
/// characters become `_`.
fn mention_safe(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || "._-+".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let s = s.trim_start_matches('.').to_string();
    if s.is_empty() {
        "file".into()
    } else {
        s
    }
}

/// `dir/name`, or `dir/stem-2.ext`, `dir/stem-3.ext`… when taken by another file.
/// The same file copied twice is reused rather than duplicated.
fn free_path(dir: &Path, name: &str, src: Option<&Path>) -> PathBuf {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    let mut n = 1;
    loop {
        let candidate = if n == 1 {
            dir.join(name)
        } else {
            dir.join(format!("{stem}-{n}{ext}"))
        };
        match fs::metadata(&candidate) {
            Err(_) => return candidate,
            Ok(meta) if meta.is_file() && src.is_some_and(|s| same_content(&candidate, s)) => {
                return candidate
            }
            Ok(_) => n += 1,
        }
    }
}

fn same_content(a: &Path, b: &Path) -> bool {
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(x), Ok(y)) if x.len() == y.len() => fs::read(a).ok() == fs::read(b).ok(),
        _ => false,
    }
}

/// Copy `src` into the folder `dir` and return the name it got there.
#[tauri::command]
pub fn add_file(src: String, dir: String) -> Result<String, String> {
    let src = PathBuf::from(src);
    let dir = PathBuf::from(dir);
    if !src.is_file() {
        return Err(format!("{} n'est pas un fichier", src.display()));
    }
    ensure_dir(&dir)?;
    let name = mention_safe(&src.file_name().unwrap_or_default().to_string_lossy());
    let dest = free_path(&dir, &name, Some(&src));
    if dest.canonicalize().ok() != src.canonicalize().ok() && !dest.exists() {
        fs::copy(&src, &dest).map_err(|e| format!("Copie impossible : {e}"))?;
    }
    Ok(dest
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned())
}

/// The folder a new conversation will start in may not exist yet (odev's playground is
/// created on first use): create it, but only inside the home directory.
fn ensure_dir(dir: &Path) -> Result<(), String> {
    if dir.is_dir() {
        return Ok(());
    }
    let home = dirs::home_dir().unwrap_or_default();
    if home.as_os_str().is_empty() || !dir.starts_with(&home) {
        return Err(format!("Le dossier {} n'existe pas", dir.display()));
    }
    fs::create_dir_all(dir).map_err(|e| format!("Création de {} impossible : {e}", dir.display()))
}

/// Write `data` (a pasted text or image) as `name` in the folder `dir`, never over an
/// existing file, and return the name it got there.
#[tauri::command]
pub fn write_file(dir: String, name: String, data: Vec<u8>) -> Result<String, String> {
    let dir = PathBuf::from(dir);
    ensure_dir(&dir)?;
    let dest = free_path(&dir, &mention_safe(&name), None);
    fs::write(&dest, data).map_err(|e| format!("Écriture impossible : {e}"))?;
    Ok(dest
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned())
}

/// The most of a failed commit's or push's output kept for the agent: its end, where the
/// error is.
const GIT_LOG_MAX: usize = 256 * 1024;

/// The git folder of the repository `repo`: `.git` itself, or the folder a linked worktree's
/// `.git` file names. Read by hand: running git here could run the repository's settings.
fn git_dir(repo: &Path) -> Option<PathBuf> {
    let dot = repo.join(".git");
    let meta = fs::symlink_metadata(&dot).ok()?;
    if meta.is_dir() {
        return Some(dot);
    }
    if !meta.is_file() {
        return None;
    }
    let text = fs::read_to_string(&dot).ok()?;
    let dir = text.strip_prefix("gitdir:")?.trim();
    Some(repo.join(dir))
}

fn is_symlink(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

/// The end of `text`, at most `max` bytes, cut on a character boundary.
fn tail(text: &str, max: usize) -> &str {
    let mut start = text.len().saturating_sub(max);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

fn write_git_log_in(repo: &Path, cmd: &str, output: &str) -> Result<PathBuf, String> {
    let name = match cmd {
        "git_commit" => "commit-error.log",
        "git_push" => "push-error.log",
        _ => return Err(format!("Commande inconnue : {cmd}")),
    };
    let dir = git_dir(repo)
        .ok_or_else(|| format!("{} n'est pas un dépôt git", repo.display()))?
        .join("odesk");
    let dest = dir.join(name);
    // Written where the user did not look: never through a link to somewhere else.
    if is_symlink(&dir) || is_symlink(&dest) {
        return Err(format!("{} est un lien", dest.display()));
    }
    fs::create_dir_all(&dir)
        .map_err(|e| format!("Création de {} impossible : {e}", dir.display()))?;
    fs::write(&dest, tail(output, GIT_LOG_MAX))
        .map_err(|e| format!("Écriture impossible : {e}"))?;
    Ok(dest)
}

/// Save what a failed commit or push said under the repository's git folder, which git never
/// tracks (the log cannot end up in the fix's commit), and return the file's path for the
/// agent to read.
#[tauri::command]
pub fn write_git_log(repo: String, cmd: String, output: String) -> Result<String, String> {
    write_git_log_in(Path::new(&repo), &cmd, &output).map(|p| p.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_log_goes_to_the_git_folder() {
        let root = std::env::temp_dir().join(format!("odev-desk-gitlog-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (repo, wt, other) = (root.join("repo"), root.join("wt"), root.join("other"));
        fs::create_dir_all(repo.join(".git/worktrees/wt")).unwrap();
        fs::create_dir_all(&wt).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(
            wt.join(".git"),
            format!("gitdir: {}\n", repo.join(".git/worktrees/wt").display()),
        )
        .unwrap();

        let p = write_git_log_in(&repo, "git_push", "\u{1b}boom").unwrap();
        assert_eq!(p, repo.join(".git/odesk/push-error.log"));
        assert_eq!(fs::read_to_string(&p).unwrap(), "\u{1b}boom");
        let p = write_git_log_in(&wt, "git_commit", "hook failed").unwrap();
        assert_eq!(p, repo.join(".git/worktrees/wt/odesk/commit-error.log"));

        assert!(write_git_log_in(&other, "git_push", "x").is_err());
        assert!(write_git_log_in(&repo, "git_fetch", "x").is_err());
        #[cfg(unix)]
        {
            let dest = repo.join(".git/odesk/commit-error.log");
            std::os::unix::fs::symlink(other.join("stolen"), &dest).unwrap();
            assert!(write_git_log_in(&repo, "git_commit", "x").is_err());
            assert!(!other.join("stolen").exists());
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tail_keeps_the_end_on_a_char_boundary() {
        assert_eq!(tail("abcdef", 3), "def");
        assert_eq!(tail("ab", 10), "ab");
        assert_eq!(tail("aé", 1), "");
        assert_eq!(tail("aéb", 2), "b");
    }

    #[test]
    fn names_are_mention_safe() {
        assert_eq!(
            mention_safe("Cahier des charges v2.pdf"),
            "Cahier_des_charges_v2.pdf"
        );
        assert_eq!(mention_safe(".env"), "env");
        assert_eq!(mention_safe("devis(1)&co.xlsx"), "devis_1__co.xlsx");
    }

    #[test]
    fn copies_without_overwriting() {
        let root = std::env::temp_dir().join(format!("odev-desk-files-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (a, b, dir) = (root.join("a"), root.join("b"), root.join("conv"));
        for d in [&a, &b, &dir] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(a.join("spec file.txt"), "one").unwrap();
        fs::write(b.join("spec file.txt"), "two").unwrap();
        let d = dir.display().to_string();
        let first = add_file(a.join("spec file.txt").display().to_string(), d.clone()).unwrap();
        let again = add_file(a.join("spec file.txt").display().to_string(), d.clone()).unwrap();
        let other = add_file(b.join("spec file.txt").display().to_string(), d.clone()).unwrap();
        assert_eq!(
            (first.as_str(), again.as_str(), other.as_str()),
            ("spec_file.txt", "spec_file.txt", "spec_file-2.txt")
        );
        assert_eq!(
            fs::read_to_string(dir.join("spec_file-2.txt")).unwrap(),
            "two"
        );
        let w1 = write_file(d.clone(), "texte collé.md".into(), b"a".to_vec()).unwrap();
        let w2 = write_file(d, "texte collé.md".into(), b"a".to_vec()).unwrap();
        assert_eq!(
            (w1.as_str(), w2.as_str()),
            ("texte_collé.md", "texte_collé-2.md")
        );
        let _ = fs::remove_dir_all(&root);
    }
}
