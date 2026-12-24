//! The small marks of the Files panel: is a file sent, new, changed here or online? One answer
//! per folder, whether git, Google Drive or both follow it.

use crate::{gdrive, git};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;

/// From the least to the most important: a file followed twice shows the last one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mark {
    /// Left out on purpose: never sent.
    Ignored,
    New,
    Changed,
    /// Newer online.
    Online,
    /// Changed on both sides.
    Clash,
}

/// By path from the folder; one ending with `/` stands for all that folder holds.
pub(crate) type Marks = BTreeMap<String, Mark>;

pub(crate) fn raise(marks: &mut Marks, path: &str, mark: Mark) {
    let at = marks.entry(path.to_string()).or_insert(mark);
    *at = mark.max(*at);
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderMarks {
    marks: Marks,
    /// Everything here is known to be online too.
    all_sent: bool,
    /// What has no mark is known to be online: each file can be said sent, not only the whole.
    known: bool,
    drive: Option<gdrive::check::Pending>,
}

fn merge(git: Option<git::marks::GitMarks>, drive: Option<gdrive::check::Checked>) -> FolderMarks {
    let mut out = FolderMarks {
        known: git.is_some() || drive.is_some(),
        ..FolderMarks::default()
    };
    if let Some(g) = git {
        out.known &= g.complete;
        out.marks = g.marks;
    }
    let mut waiting = false;
    if let Some(d) = drive {
        // What git leaves out may well be on Drive: only Drive's own exclusions count then.
        out.marks.retain(|_, m| *m != Mark::Ignored);
        for (path, mark) in &d.marks {
            raise(&mut out.marks, path, *mark);
        }
        out.known &= d.complete && d.pending.looked_at();
        waiting = !d.pending.up_to_date();
        out.drive = Some(d.pending);
    }
    out.all_sent = out.known && !waiting && out.marks.values().all(|m| *m == Mark::Ignored);
    out
}

/// The marks of the folder `dir`. `with_git`: git's too, not only Google Drive's. `online`: look
/// at Google Drive again when the folder is linked to it, else use what was last seen there.
#[tauri::command]
pub async fn folder_marks(
    dir: String,
    with_git: bool,
    online: bool,
) -> Result<FolderMarks, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let git = with_git
            .then(|| git::marks::of_folder(Path::new(&dir)))
            .flatten();
        Ok(merge(git, gdrive::check::of_folder(dir, online)?))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(list: &[(&str, Mark)], complete: bool) -> Option<git::marks::GitMarks> {
        let marks = list.iter().map(|(p, m)| (p.to_string(), *m)).collect();
        Some(git::marks::GitMarks { marks, complete })
    }

    #[test]
    fn all_sent_needs_someone_following_and_nothing_waiting() {
        assert!(!merge(None, None).all_sent);
        assert!(merge(git(&[("x", Mark::Ignored)], true), None).all_sent);
        assert!(!merge(git(&[], false), None).all_sent);
        assert!(!merge(git(&[("x", Mark::New)], true), None).all_sent);
    }

    #[test]
    fn the_other_files_are_known_to_be_sent_while_one_waits() {
        let waiting = merge(git(&[("x", Mark::New)], true), None);
        assert!(waiting.known && !waiting.all_sent);
        assert!(!merge(git(&[("x", Mark::New)], false), None).known);
        assert!(!merge(None, None).known);
        // Drive not looked at yet, or not wholly read: nothing is promised, whatever git says.
        for complete in [true, false] {
            let drive = gdrive::check::Checked {
                marks: Marks::new(),
                pending: gdrive::check::Pending::default(),
                complete,
            };
            assert!(!merge(git(&[], true), Some(drive)).known);
        }
    }

    #[test]
    fn the_most_important_mark_wins() {
        let mut marks = Marks::new();
        for m in [Mark::New, Mark::Clash, Mark::Changed] {
            raise(&mut marks, "a", m);
        }
        assert_eq!(marks["a"], Mark::Clash);
    }
}
