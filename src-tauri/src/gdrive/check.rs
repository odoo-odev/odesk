//! What a Sync would do in a folder linked to Google Drive, without doing it: the panel reminds
//! the user of it, and marks the files. The plan is the Sync's own, so both always agree.

use super::{
    link_of, list_entries, plan, release_dropped_copies, remote_files, run_rclone, safe_rel,
    DriveLink, Entry, Files, Plan, Way, SYNC_EXCLUDES,
};
use crate::marks::{raise, Mark, Marks};
use serde::Serialize;
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

/// Entries looked at for the files never sent: only there to end a walk gone wrong.
const MAX_WALK: usize = 200_000;

/// A video or a recording that is only on Drive.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Held {
    path: String,
    /// 0 while Drive was not looked at.
    size: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    /// Files a Sync would send to Drive, or remove there.
    to_send: usize,
    /// Files it would bring from Drive, or remove here.
    to_get: usize,
    clashes: usize,
    held: Vec<Held>,
    /// When Drive itself was last looked at (seconds), `None` when it was not since the start.
    checked: Option<u64>,
    /// Why Drive could not be looked at just now.
    error: Option<String>,
}

impl Pending {
    pub(crate) fn up_to_date(&self) -> bool {
        self.to_send + self.to_get + self.clashes == 0 && self.looked_at()
    }

    /// Drive itself was seen, and the last look did not fail.
    pub(crate) fn looked_at(&self) -> bool {
        self.checked.is_some() && self.error.is_none()
    }
}

pub(crate) struct Checked {
    pub(crate) marks: Marks,
    pub(crate) pending: Pending,
    /// Every file here was looked at: one a Sync leaves out has its mark.
    pub(crate) complete: bool,
}

/// Drive's files as listed at `at`.
struct Seen {
    at: Instant,
    secs: u64,
    files: Files,
}

#[derive(Default)]
struct Cache {
    remote: HashMap<String, Seen>,
    /// Local files by size and date, and the same with their md5: only read again when the
    /// first changed.
    local: HashMap<String, (Files, Files)>,
}

fn cache() -> MutexGuard<'static, Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

fn key(dir: &str, link: &DriveLink) -> String {
    format!("{dir}\0{}\0{}", link.remote, link.folder_id)
}

/// Keep `files`, Drive's listing asked at `at`, unless a later one is already known (a Sync
/// ended while a check was reading).
pub(super) fn remember(dir: &str, link: &DriveLink, at: Instant, files: &Files) {
    let mut cache = cache();
    let key = key(dir, link);
    if cache.remote.get(&key).is_some_and(|s| s.at > at) {
        return;
    }
    let seen = Seen {
        at,
        secs: super::now_secs(),
        files: files.clone(),
    };
    cache.remote.insert(key, seen);
}

fn look_online(dir: &str, link: &DriveLink) -> Result<(), String> {
    super::checked_remote(&link.remote)?;
    let at = Instant::now();
    let files = remote_files(link)?;
    remember(dir, link, at, &files);
    Ok(())
}

fn local_files(dir: &str) -> Result<Files, String> {
    let mut args = vec![
        "lsjson".into(),
        "-R".into(),
        "--files-only".into(),
        dir.into(),
    ];
    args.extend(super::exclude_args());
    let quick = super::parse_entries(&run_rclone(&args)?)?;
    if let Some((seen, files)) = cache().local.get(dir) {
        if *seen == quick {
            return Ok(files.clone());
        }
    }
    let files = list_entries(dir, &[])?;
    cache()
        .local
        .insert(dir.to_string(), (quick, files.clone()));
    Ok(files)
}

/// Drive as it was at the last sync, while it has not been looked at: only the local changes
/// show then.
fn as_last_synced(link: &DriveLink) -> Files {
    let entry = |stamp: &String| Entry {
        md5: (!stamp.contains('@')).then(|| stamp.clone()),
        stamp: stamp.clone(),
        mtime: 0,
        size: 0,
    };
    let state = link.remote_state.iter();
    state.map(|(p, s)| (p.clone(), entry(s))).collect()
}

fn describe(link: &DriveLink, plan: &Plan, local: &Files, remote: &Files) -> (Marks, Pending) {
    let mut marks = Marks::new();
    for p in &plan.upload {
        let new = !remote.contains_key(p);
        raise(&mut marks, p, if new { Mark::New } else { Mark::Changed });
    }
    for p in &plan.delete_there {
        raise(&mut marks, p, Mark::Changed);
    }
    for p in plan.download.iter().chain(&plan.delete_here) {
        raise(&mut marks, p, Mark::Online);
    }
    let settled: BTreeSet<&String> = plan.settled.iter().collect();
    let waiting = link.conflicts.keys().filter(|p| !settled.contains(p));
    let clashes: BTreeSet<&String> = waiting.chain(&plan.save_copy).collect();
    for p in clashes.iter().filter(|p| local.contains_key(**p)) {
        raise(&mut marks, p, Mark::Clash);
    }
    let pending = Pending {
        to_send: plan.upload.len() + plan.delete_there.len(),
        to_get: plan.download.len() + plan.delete_here.len(),
        clashes: clashes.len(),
        held: plan
            .held
            .iter()
            .map(|p| Held {
                path: p.clone(),
                size: remote.get(p).map_or(0, |e| e.size),
            })
            .collect(),
        ..Pending::default()
    };
    (marks, pending)
}

/// `*` stands for any characters, as in the patterns of [`SYNC_EXCLUDES`].
fn glob(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == name,
        Some((head, rest)) => name.strip_prefix(head).is_some_and(|tail| {
            tail.char_indices()
                .map(|(i, _)| i)
                .chain([tail.len()])
                .any(|i| glob(rest, &tail[i..]))
        }),
    }
}

fn excluded(name: &str, is_dir: bool) -> bool {
    SYNC_EXCLUDES.iter().any(|p| match p.strip_suffix("/**") {
        Some(folder) => is_dir && folder == name,
        None => !is_dir && glob(p, name),
    })
}

/// Mark what a Sync never sends: the excluded files and folders, and the links.
fn mark_excluded(dir: &Path, prefix: &str, left: &mut usize, marks: &mut Marks) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if *left == 0 {
            return;
        }
        *left -= 1;
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = format!("{prefix}{name}");
        if kind.is_symlink() || excluded(&name, kind.is_dir()) {
            let end = if kind.is_dir() { "/" } else { "" };
            raise(marks, &format!("{path}{end}"), Mark::Ignored);
        } else if kind.is_dir() {
            mark_excluded(&entry.path(), &format!("{path}/"), left, marks);
        }
    }
}

/// The state of `dir`, `None` when it is not linked to Drive. Drive being out of reach is part
/// of the answer, not an error: the local changes still show.
pub(crate) fn of_folder(dir: String, online: bool) -> Result<Option<Checked>, String> {
    let Some((dir, mut link)) = link_of(dir) else {
        return Ok(None);
    };
    let root = Path::new(&dir);
    release_dropped_copies(&mut link, root);
    let error = online.then(|| look_online(&dir, &link).err()).flatten();
    let seen = cache()
        .remote
        .get(&key(&dir, &link))
        .map(|s| (s.secs, s.files.clone()));
    let checked = seen.as_ref().map(|(secs, _)| *secs);
    let mut out = Checked {
        marks: Marks::new(),
        pending: Pending::default(),
        complete: true,
    };
    // A link made by an older version says nothing of Drive until it is looked at.
    if seen.is_some() || !link.remote_state.is_empty() {
        let remote = seen.map_or_else(|| as_last_synced(&link), |(_, files)| files);
        let copies: BTreeSet<&str> = link.conflicts.values().map(|c| c.copy.as_str()).collect();
        let mut local = local_files(&dir)?;
        out.complete = local.keys().all(|p| safe_rel(p));
        local.retain(|p, _| safe_rel(p) && !copies.contains(p.as_str()));
        let plan = plan(&link, Way::Both, &local, &remote);
        (out.marks, out.pending) = describe(&link, &plan, &local, &remote);
    }
    let mut left = MAX_WALK;
    mark_excluded(root, "", &mut left, &mut out.marks);
    out.complete &= left > 0;
    out.pending.checked = checked;
    out.pending.error = error;
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::super::DriveConflict;
    use super::*;
    use std::collections::BTreeMap;

    fn files(list: &[(&str, &str)]) -> Files {
        let entry = |md5: &str| Entry {
            md5: Some(md5.into()),
            stamp: md5.into(),
            mtime: 0,
            size: 0,
        };
        list.iter()
            .map(|(p, md5)| (p.to_string(), entry(md5)))
            .collect()
    }

    fn link(synced: &[(&str, &str)]) -> DriveLink {
        let state: BTreeMap<String, String> = synced
            .iter()
            .map(|(p, s)| (p.to_string(), s.to_string()))
            .collect();
        DriveLink {
            remote: "gd".into(),
            folder_id: "id".into(),
            name: "ws".into(),
            url: String::new(),
            last_sync: 1,
            remote_state: state.clone(),
            local_state: Some(state),
            conflicts: BTreeMap::new(),
            trail: Vec::new(),
        }
    }

    fn check(link: &DriveLink, local: &Files, remote: &Files) -> (Marks, Pending) {
        describe(link, &plan(link, Way::Both, local, remote), local, remote)
    }

    #[test]
    fn says_what_a_sync_would_do() {
        let link = link(&[("same", "1"), ("mine", "1"), ("theirs", "1"), ("both", "1")]);
        let local = files(&[
            ("same", "1"),
            ("mine", "2"),
            ("theirs", "1"),
            ("both", "2"),
            ("new", "1"),
        ]);
        let remote = files(&[
            ("same", "1"),
            ("mine", "1"),
            ("theirs", "2"),
            ("both", "3"),
            ("sub/added", "1"),
        ]);
        let (marks, pending) = check(&link, &local, &remote);
        let expected = [
            ("both", Mark::Clash),
            ("mine", Mark::Changed),
            ("new", Mark::New),
            ("sub/added", Mark::Online),
            ("theirs", Mark::Online),
        ];
        assert_eq!(marks, expected.map(|(p, m)| (p.to_string(), m)).into());
        assert_eq!(
            (pending.to_send, pending.to_get, pending.clashes),
            (2, 2, 1)
        );
    }

    #[test]
    fn local_changes_show_before_drive_is_looked_at() {
        let mut link = link(&[("a", "1"), ("gone", "1")]);
        link.remote_state.insert("Doc.docx".into(), "-1@d".into());
        let base = link.local_state.as_mut().unwrap();
        base.insert("Doc.docx".into(), "9".into());
        let local = files(&[("a", "2"), ("Doc.docx", "9")]);
        let (marks, pending) = check(&link, &local, &as_last_synced(&link));
        assert_eq!(marks.get("a"), Some(&Mark::Changed));
        assert_eq!(marks.get("Doc.docx"), None);
        assert_eq!((pending.to_send, pending.to_get), (2, 0));
        assert!(!pending.up_to_date());
        assert!(!Pending::default().up_to_date(), "Drive was not looked at");
    }

    #[test]
    fn a_video_left_on_drive_is_listed_but_waits_for_nothing() {
        let link = link(&[("a", "1")]);
        let (marks, pending) = check(
            &link,
            &files(&[("a", "1")]),
            &files(&[("a", "1"), ("demo.mp4", "2")]),
        );
        assert!(marks.is_empty());
        assert_eq!(pending.held[0].path, "demo.mp4");
        assert_eq!(pending.to_get, 0);
    }

    #[test]
    fn a_pending_conflict_still_counts() {
        let mut link = link(&[("a", "1")]);
        let (copy, seen) = ("a (Drive)".into(), "3".into());
        link.conflicts
            .insert("a".into(), DriveConflict { copy, seen });
        let (marks, pending) = check(&link, &files(&[("a", "2")]), &files(&[("a", "3")]));
        assert_eq!(marks.get("a"), Some(&Mark::Clash));
        assert_eq!((pending.to_send, pending.clashes), (0, 1));
    }

    #[test]
    fn a_later_listing_is_never_replaced_by_an_older_one() {
        let link = link(&[]);
        let before = Instant::now();
        let after = before + std::time::Duration::from_secs(1);
        remember("/t", &link, after, &files(&[("new", "1")]));
        remember("/t", &link, before, &files(&[("old", "1")]));
        assert!(cache().remote[&key("/t", &link)].files.contains_key("new"));
    }

    #[test]
    fn knows_the_files_never_sent() {
        for name in [
            ".env",
            ".env.local",
            "x.pem",
            "id_rsa.pub",
            "my-credentials-2.json",
        ] {
            assert!(excluded(name, false), "{name}");
        }
        assert!(excluded("node_modules", true));
        for name in ["env", "notes.md", "credentials.txt", "node_modules"] {
            assert!(!excluded(name, false), "{name}");
        }
    }
}
