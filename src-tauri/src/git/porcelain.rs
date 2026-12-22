//! Parser of `git status --porcelain=v2 --branch -z`.

use serde::Serialize;

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct GitFile {
    /// Relative to the repository root.
    pub path: String,
    /// Original path of a rename or copy.
    pub orig_path: Option<String>,
    /// One letter (M A D R C T), `None` when nothing is staged.
    pub staged: Option<String>,
    /// One letter (M D T), `None` when the work tree matches the index.
    pub unstaged: Option<String>,
    pub untracked: bool,
    pub conflicted: bool,
}

#[derive(Debug, Default, PartialEq)]
pub(super) struct Parsed {
    /// Full sha of HEAD, `None` on an unborn branch.
    pub(super) oid: Option<String>,
    /// `None` when detached.
    pub(super) branch: Option<String>,
    pub(super) upstream: Option<String>,
    pub(super) ahead: u32,
    pub(super) behind: u32,
    pub(super) files: Vec<GitFile>,
    /// Left out by git, only listed with `--ignored`; a whole folder ends with `/`.
    pub(super) ignored: Vec<String>,
}

impl Parsed {
    /// Short sha of HEAD, `""` on an unborn branch.
    pub(super) fn head(&self) -> String {
        self.oid
            .as_deref()
            .map(|oid| oid.chars().take(7).collect())
            .unwrap_or_default()
    }

    fn header(&mut self, line: &str) {
        let Some((key, value)) = line.split_once(' ') else {
            return;
        };
        match key {
            "branch.oid" => self.oid = (value != "(initial)").then(|| value.to_string()),
            "branch.head" => self.branch = (value != "(detached)").then(|| value.to_string()),
            "branch.upstream" => self.upstream = Some(value.to_string()),
            "branch.ab" => (self.ahead, self.behind) = ahead_behind(value),
            _ => {}
        }
    }
}

/// `+A -B` → (A, B).
fn ahead_behind(value: &str) -> (u32, u32) {
    let mut nums = value
        .split(' ')
        .map(|n| n.trim_start_matches(['+', '-']).parse().unwrap_or(0));
    (nums.next().unwrap_or(0), nums.next().unwrap_or(0))
}

fn letter(c: char) -> Option<String> {
    (c != '.').then(|| c.to_string())
}

/// The `n` space-separated fields of a record, the last one (the path) keeping its spaces.
fn fields(body: &str, n: usize) -> Option<Vec<&str>> {
    let parts: Vec<&str> = body.splitn(n, ' ').collect();
    (parts.len() == n).then_some(parts)
}

/// `1 XY sub mH mI mW hH hI path` or `2 XY sub mH mI mW hH hI Xscore path`.
fn changed(body: &str, n: usize, orig_path: Option<String>) -> Option<GitFile> {
    let parts = fields(body, n)?;
    let mut xy = parts[0].chars();
    Some(GitFile {
        path: parts[n - 1].to_string(),
        orig_path,
        staged: xy.next().and_then(letter),
        unstaged: xy.next().and_then(letter),
        ..GitFile::default()
    })
}

/// `u XY sub m1 m2 m3 mW h1 h2 h3 path`.
fn unmerged(body: &str) -> Option<GitFile> {
    let parts = fields(body, 10)?;
    Some(GitFile {
        path: parts[9].to_string(),
        conflicted: true,
        ..GitFile::default()
    })
}

fn entry<'a>(record: &str, rest: &mut impl Iterator<Item = &'a str>) -> Option<GitFile> {
    let (kind, body) = record.split_once(' ')?;
    match kind {
        "1" => changed(body, 8, None),
        // The original path of a rename is the next NUL-separated field.
        "2" => {
            let orig = rest.next().map(str::to_string);
            changed(body, 9, orig)
        }
        "u" => unmerged(body),
        "?" => Some(GitFile {
            path: body.to_string(),
            untracked: true,
            ..GitFile::default()
        }),
        _ => None,
    }
}

pub(super) fn parse(raw: &[u8]) -> Parsed {
    let text = String::from_utf8_lossy(raw);
    let mut records = text.split('\0').filter(|r| !r.is_empty());
    let mut parsed = Parsed::default();
    while let Some(record) = records.next() {
        if let Some(header) = record.strip_prefix("# ") {
            parsed.header(header);
        } else if let Some(path) = record.strip_prefix("! ") {
            parsed.ignored.push(path.to_string());
        } else {
            parsed.files.extend(entry(record, &mut records));
        }
    }
    parsed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> GitFile {
        GitFile {
            path: path.into(),
            ..GitFile::default()
        }
    }

    #[test]
    fn parses_headers() {
        let raw = "# branch.oid 0123456789abcdef\0# branch.head main\0\
                   # branch.upstream origin/main\0# branch.ab +3 -12\0";
        let p = parse(raw.as_bytes());
        assert_eq!(p.oid.as_deref(), Some("0123456789abcdef"));
        assert_eq!(p.head(), "0123456");
        assert_eq!(p.branch.as_deref(), Some("main"));
        assert_eq!(p.upstream.as_deref(), Some("origin/main"));
        assert_eq!((p.ahead, p.behind), (3, 12));
        assert!(p.files.is_empty());
    }

    #[test]
    fn parses_unborn_and_detached() {
        let p = parse(b"# branch.oid (initial)\0# branch.head (detached)\0");
        assert_eq!(p.oid, None);
        assert_eq!(p.head(), "");
        assert_eq!(p.branch, None);
        assert_eq!(p.upstream, None);
        assert_eq!((p.ahead, p.behind), (0, 0));
    }

    #[test]
    fn parses_entries() {
        let h = "aaaaaaa bbbbbbb";
        let raw = format!(
            "1 M. N... 100644 100644 100644 {h} src/a b.rs\0\
             1 .D N... 100644 100644 000000 {h} gone.txt\0\
             1 AM N... 000000 100644 100644 {h} new.rs\0\
             2 R. N... 100644 100644 100644 {h} R100 new name.rs\0old name.rs\0\
             u UU N... 100644 100644 100644 100644 {h} ccccccc both.rs\0\
             ? notes dir/\0\
             1 .T N... 100644 120000 120000 {h} link\0"
        );
        let p = parse(raw.as_bytes());
        let expected = vec![
            GitFile {
                staged: Some("M".into()),
                ..file("src/a b.rs")
            },
            GitFile {
                unstaged: Some("D".into()),
                ..file("gone.txt")
            },
            GitFile {
                staged: Some("A".into()),
                unstaged: Some("M".into()),
                ..file("new.rs")
            },
            GitFile {
                staged: Some("R".into()),
                orig_path: Some("old name.rs".into()),
                ..file("new name.rs")
            },
            GitFile {
                conflicted: true,
                ..file("both.rs")
            },
            GitFile {
                untracked: true,
                ..file("notes dir/")
            },
            GitFile {
                unstaged: Some("T".into()),
                ..file("link")
            },
        ];
        assert_eq!(p.files, expected);
    }

    #[test]
    fn ignores_malformed_records() {
        let p = parse(b"1 M. too short\0! ignored.log\0garbage\0");
        assert!(p.files.is_empty());
        assert_eq!(p.ignored, ["ignored.log"]);
    }
}
