//! What the Files panel marks in a folder under git: what is not sent to the server yet, and
//! what git leaves out. Reads only what is on this machine, never the server.

use super::exec::{git, Opts};
use super::porcelain::{GitFile, Parsed};
use super::{nested, repo_root, status_with};
use crate::marks::{raise, Mark, Marks};
use std::fs;
use std::path::Path;

pub(crate) struct GitMarks {
    pub(crate) marks: Marks,
    /// Every file is known to be followed and to have a server to go to: without a mark, it is
    /// there.
    pub(crate) complete: bool,
}

fn mark_of(f: &GitFile) -> Mark {
    if f.conflicted {
        Mark::Clash
    } else if f.untracked || f.staged.as_deref() == Some("A") {
        Mark::New
    } else {
        Mark::Changed
    }
}

/// `git log --name-status -z`: `A`, path, `M`, path…
fn parse_log(raw: &str) -> Vec<(Mark, String)> {
    let mut fields = raw.split('\0').map(str::trim_start);
    let mut out = Vec::new();
    while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
        let mark = if status == "A" {
            Mark::New
        } else {
            Mark::Changed
        };
        out.push((mark, path.to_string()));
    }
    out
}

/// The files of the commits on no server branch. `None` when nothing tells: no server, no
/// commit yet.
fn not_pushed(root: &Path) -> Option<Vec<(Mark, String)>> {
    let remotes = git(root, &["remote"], &Opts::read());
    if !remotes.ok() || remotes.stdout_text().trim().is_empty() {
        return None;
    }
    let args = [
        "log",
        "--format=",
        "--name-status",
        "--no-renames",
        "-z",
        "HEAD",
        "--not",
        "--remotes",
    ];
    let out = git(root, &args, &Opts::read());
    (out.ok() && !out.truncated).then(|| parse_log(&out.stdout_text()))
}

/// Marks from the root of the repository. A new file edited in a later commit stays new.
fn repo_marks(status: &Parsed, outgoing: &[(Mark, String)]) -> Marks {
    let mut marks = Marks::new();
    for (mark, path) in outgoing {
        let new = *mark == Mark::New || marks.get(path) == Some(&Mark::New);
        marks.insert(path.clone(), if new { Mark::New } else { Mark::Changed });
    }
    for f in &status.files {
        if marks.get(&f.path) != Some(&Mark::New) || f.conflicted {
            raise(&mut marks, &f.path, mark_of(f));
        }
    }
    for path in &status.ignored {
        raise(&mut marks, path, Mark::Ignored);
    }
    marks
}

/// `marks` as seen from the subfolder `sub` (`""`, or ending with `/`) of the repository. `None`
/// when git leaves that whole folder out; the mark of a folder new as a whole is under `""`.
fn below(marks: Marks, sub: &str) -> Option<Marks> {
    if sub.is_empty() {
        return Some(marks);
    }
    let mut out = Marks::new();
    for (path, mark) in marks {
        if path.ends_with('/') && sub.starts_with(&path) {
            if mark == Mark::Ignored {
                return None;
            }
            out.insert(String::new(), mark);
        } else if let Some(rel) = path.strip_prefix(sub) {
            out.insert(rel.into(), mark);
        }
    }
    Some(out)
}

fn in_repo(dir: &Path, root: &Path) -> Option<GitMarks> {
    let status = status_with(root, &["--ignored=traditional"]).ok()?;
    let outgoing = not_pushed(root);
    let rel = dir.strip_prefix(root).ok()?.to_string_lossy().into_owned();
    let sub = if rel.is_empty() {
        rel
    } else {
        format!("{rel}/")
    };
    let marks = repo_marks(&status, outgoing.as_deref().unwrap_or_default());
    Some(GitMarks {
        marks: below(marks, &sub)?,
        complete: outgoing.is_some(),
    })
}

/// The marks of the folder `dir`, inside a repository or holding some; `None` when git follows
/// nothing there.
pub(crate) fn of_folder(dir: &Path) -> Option<GitMarks> {
    let dir = fs::canonicalize(dir).ok()?;
    if let Ok(root) = repo_root(&dir) {
        return in_repo(&dir, &fs::canonicalize(root).ok()?);
    }
    let mut marks = Marks::new();
    let mut found = false;
    for repo in nested::find(&dir) {
        let repo = Path::new(&repo);
        let (Some(inner), Ok(rel)) = (in_repo(repo, repo), repo.strip_prefix(&dir)) else {
            continue;
        };
        found = true;
        let rel = rel.to_string_lossy();
        let prefixed = inner.marks.into_iter();
        marks.extend(prefixed.map(|(p, m)| (format!("{rel}/{p}"), m)));
    }
    // The files beside the repositories are followed by none of them.
    found.then_some(GitMarks {
        marks,
        complete: false,
    })
}

#[cfg(test)]
mod tests {
    use super::super::porcelain;
    use super::*;

    #[test]
    fn reads_the_files_of_the_commits_not_sent() {
        let got = parse_log("A\0d d\0M\0a\0");
        assert_eq!(
            got,
            [(Mark::New, "d d".into()), (Mark::Changed, "a".into())]
        );
        assert!(parse_log("").is_empty());
    }

    #[test]
    fn marks_what_is_not_sent_and_what_is_left_out() {
        let status = porcelain::parse(
            b"1 .M N... 100644 100644 100644 a a edited.md\0\
              1 .M N... 100644 100644 100644 a a added.md\0\
              u UU N... 1 1 1 1 a a a both.md\0? docs/\0! secret.env\0",
        );
        let outgoing = [
            (Mark::Changed, "added.md".to_string()),
            (Mark::New, "added.md".to_string()),
            (Mark::Changed, "sent-later.md".to_string()),
        ];
        let got = repo_marks(&status, &outgoing);
        let expected = [
            ("added.md", Mark::New),
            ("both.md", Mark::Clash),
            ("docs/", Mark::New),
            ("edited.md", Mark::Changed),
            ("secret.env", Mark::Ignored),
            ("sent-later.md", Mark::Changed),
        ];
        assert_eq!(got, expected.map(|(p, m)| (p.to_string(), m)).into());
    }

    #[test]
    fn a_subfolder_only_sees_its_own_files() {
        let marks: Marks = [
            ("a/b/c.md", Mark::Changed),
            ("ab.md", Mark::New),
            ("new/", Mark::New),
            ("out/", Mark::Ignored),
        ]
        .map(|(p, m)| (p.to_string(), m))
        .into();
        let of = |sub: &str| below(marks.clone(), sub);
        assert_eq!(of("a/"), Some([("b/c.md".into(), Mark::Changed)].into()));
        assert_eq!(of("new/x/"), Some([(String::new(), Mark::New)].into()));
        assert_eq!(of("out/x/"), None);
        assert_eq!(of("clean/"), Some(Marks::new()));
    }
}
