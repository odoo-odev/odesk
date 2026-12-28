//! Which Drive folders may come here: a project's folder inside one of [`PLACES`], nothing else.
//! Checked against Drive itself when a folder is linked and again before its files move, so that
//! neither a pasted link nor a folder moved elsewhere brings other clients' files to the AI.

use super::{run_rclone, DriveFolder, DriveLink};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// A folder of Drive whose sub-folders hold the projects.
#[derive(Debug, Clone, Serialize)]
pub struct Place {
    pub id: &'static str,
    pub name: &'static str,
    /// How far below it a folder is one project: those above hold several.
    pub depth: usize,
}

pub const PLACES: &[Place] = &[
    Place {
        id: "0AB5FlH5tWSUkUk9PVA",
        name: "Quickstart",
        depth: 1,
    },
    Place {
        id: "1y0eggt1VqIe1WzIJHgGtLEc81BTm9qVm",
        name: "MMC",
        depth: 2,
    },
    // Google's own name for the top of the account's Drive.
    Place {
        id: "root",
        name: "My Drive",
        depth: 1,
    },
];

/// What the interface turns into a sentence in the user's language.
pub const NOT_ALLOWED: &str = "drive-not-allowed";

/// A pasted link says nothing of where its folder is: it is looked for this far down. Deeper, each
/// level multiplies the requests, and the folder is opened from the list instead.
const SEARCH_DEPTH: usize = 2;

/// A folder below another one: its path from there, and its id.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Dir {
    #[serde(rename = "Path", default)]
    pub path: String,
    #[serde(rename = "ID", default)]
    pub id: String,
}

pub fn place(id: &str) -> Option<&'static Place> {
    PLACES.iter().find(|p| p.id == id)
}

/// The folders below `parent`, down to `depth` levels. Shortcuts are left out: they lead elsewhere.
pub fn folders_below(remote: &str, parent: &str, depth: usize) -> Result<Vec<Dir>, String> {
    let mut args: Vec<String> = [
        "lsjson",
        "--dirs-only",
        "--no-modtime",
        "--no-mimetype",
        "--drive-skip-shortcuts",
        "--drive-root-folder-id",
        parent,
    ]
    .map(String::from)
    .to_vec();
    if depth > 1 {
        args.extend(["-R", "--checkers", "16", "--max-depth"].map(String::from));
        args.push(depth.to_string());
    }
    args.push(format!("{remote}:"));
    let raw = run_rclone(&args)?;
    let mut dirs: Vec<Dir> =
        serde_json::from_str(&raw).map_err(|e| format!("Invalid rclone output: {e}"))?;
    dirs.retain(|d| !d.id.is_empty() && !d.path.is_empty());
    Ok(dirs)
}

/// For each of `dirs`, the folders from the top down to it.
pub fn ways_to(dirs: &[Dir]) -> Vec<Vec<DriveFolder>> {
    let ids: HashMap<&str, &str> = dirs.iter().map(|d| (&*d.path, &*d.id)).collect();
    let folder = |path: &str, id: &str| DriveFolder {
        id: id.to_string(),
        name: path.rsplit('/').next().unwrap_or_default().to_string(),
    };
    dirs.iter()
        .filter_map(|d| {
            let above = d.path.match_indices('/').map(|(end, _)| &d.path[..end]);
            let mut way: Vec<DriveFolder> = above
                .map(|path| ids.get(path).map(|id| folder(path, id)))
                .collect::<Option<_>>()?;
            way.push(folder(&d.path, &d.id));
            Some(way)
        })
        .collect()
}

type List<'a> = &'a dyn Fn(&str, usize) -> Result<Vec<Dir>, String>;

/// `trail` goes from a place to `folder`, far enough down, each folder being in the one before.
fn holds(trail: &[String], folder: &str, list: List) -> bool {
    let Some(place) = trail.first().and_then(|id| place(id)) else {
        return false;
    };
    trail.len() > place.depth
        && trail.last().is_some_and(|id| id == folder)
        && trail
            .windows(2)
            .all(|w| list(&w[0], 1).is_ok_and(|dirs| dirs.iter().any(|d| d.id == w[1])))
}

/// The ids from `place` to `folder`, and the name of `folder`, when `dirs` (below `place`) has it.
fn trail_in(place: &Place, folder: &str, dirs: &[Dir]) -> Option<(Vec<String>, String)> {
    let found = dirs.iter().find(|d| d.id == folder)?;
    let ids: HashMap<&str, &str> = dirs.iter().map(|d| (&*d.path, &*d.id)).collect();
    let mut trail = vec![place.id.to_string()];
    for (end, _) in found.path.match_indices('/') {
        trail.push(ids.get(&found.path[..end])?.to_string());
    }
    trail.push(folder.to_string());
    let name = found.path.rsplit('/').next().unwrap_or_default();
    Some((trail, name.to_string()))
}

/// Look for `folder` in the places. One the account cannot open is passed over, unless it can open
/// none: Drive is then out of reach, which says nothing of the folder.
fn find(folder: &str, list: List) -> Result<(Vec<String>, String), String> {
    let mut opened = false;
    let mut error = None;
    for depth in 1..=SEARCH_DEPTH {
        for place in PLACES {
            match list(place.id, depth) {
                Ok(dirs) => {
                    opened = true;
                    if let Some((trail, name)) = trail_in(place, folder, &dirs) {
                        return match trail.len() > place.depth {
                            true => Ok((trail, name)),
                            false => Err(NOT_ALLOWED.into()),
                        };
                    }
                }
                Err(e) => error = Some(e),
            }
        }
    }
    Err(error
        .filter(|_| !opened)
        .unwrap_or_else(|| NOT_ALLOWED.into()))
}

fn authorize_with(link: &mut DriveLink, list: List) -> Result<Option<String>, String> {
    if holds(&link.trail, &link.folder_id, list) {
        return Ok(None);
    }
    let (trail, name) = find(&link.folder_id, list)?;
    link.trail = trail;
    Ok(Some(name))
}

/// Refuse the folder of `link` unless it is one project's in a place. When it had to be looked for
/// (a pasted link, a link made by an older version, a folder moved), its trail is updated and its
/// name on Drive given.
pub fn authorize(link: &mut DriveLink) -> Result<Option<String>, String> {
    let remote = super::checked_remote(&link.remote)?;
    authorize_with(link, &|parent, depth| folders_below(&remote, parent, depth))
}

#[cfg(test)]
mod tests {
    use super::super::tests::link;
    use super::*;

    const QS: &str = PLACES[0].id;
    const MMC: &str = PLACES[1].id;

    /// Quickstart/ACME/Docs and MMC/Team/Client/Specs.
    fn drive(parent: &str, depth: usize) -> Result<Vec<Dir>, String> {
        let all: &[(&str, &str)] = match parent {
            QS => &[("ACME", "acme"), ("ACME/Docs", "docs")],
            MMC => &[
                ("Team", "team"),
                ("Team/Client", "client"),
                ("Team/Client/Specs", "specs"),
            ],
            "root" => &[("Notes", "notes")],
            "acme" => &[("Docs", "docs")],
            "team" => &[("Client", "client"), ("Client/Specs", "specs")],
            "client" => &[("Specs", "specs")],
            _ => &[],
        };
        let near = |p: &str| p.matches('/').count() < depth;
        Ok(all
            .iter()
            .filter(|(p, _)| near(p))
            .map(|(p, id)| Dir {
                path: p.to_string(),
                id: id.to_string(),
            })
            .collect())
    }

    fn ask(folder: &str, trail: &[&str]) -> (Result<Option<String>, String>, Vec<String>) {
        let mut l = link(&[], 0);
        l.folder_id = folder.into();
        l.trail = trail.iter().map(|s| s.to_string()).collect();
        let said = authorize_with(&mut l, &drive);
        (said, l.trail)
    }

    #[test]
    fn a_project_folder_opened_from_the_list_is_allowed() {
        for (folder, trail) in [
            ("acme", vec![QS, "acme"]),
            ("docs", vec![QS, "acme", "docs"]),
            ("client", vec![MMC, "team", "client"]),
            ("specs", vec![MMC, "team", "client", "specs"]),
        ] {
            assert_eq!(ask(folder, &trail).0, Ok(None), "{folder}");
        }
    }

    #[test]
    fn a_pasted_link_is_looked_for_and_named() {
        let (said, trail) = ask("client", &[]);
        assert_eq!(said, Ok(Some("Client".into())));
        assert_eq!(trail, [MMC, "team", "client"]);
        assert_eq!(ask("acme", &[]).0, Ok(Some("ACME".into())));
        assert_eq!(ask("notes", &[]).1, ["root", "notes"]);
    }

    #[test]
    fn a_search_knows_the_way_to_each_folder() {
        let ways: Vec<Vec<(String, String)>> = ways_to(&drive(MMC, 2).unwrap())
            .into_iter()
            .map(|way| way.into_iter().map(|f| (f.name, f.id)).collect())
            .collect();
        let team = ("Team".to_string(), "team".to_string());
        let client = ("Client".to_string(), "client".to_string());
        assert_eq!(ways, [vec![team.clone()], vec![team, client]]);
    }

    #[test]
    fn anything_else_is_refused() {
        let refused = Err(NOT_ALLOWED.to_string());
        for (folder, trail) in [
            ("elsewhere", vec![]),
            // The places themselves, and what holds several clients.
            (QS, vec![QS]),
            (MMC, vec![MMC]),
            ("root", vec!["root"]),
            ("team", vec![MMC, "team"]),
            ("team", vec![]),
            // Trails that lie.
            ("elsewhere", vec![QS, "elsewhere"]),
            ("elsewhere", vec![QS, "acme"]),
            ("elsewhere", vec!["elsewhere", "elsewhere"]),
        ] {
            assert_eq!(ask(folder, &trail).0, refused, "{folder} {trail:?}");
        }
    }

    #[test]
    fn a_folder_moved_inside_the_places_is_found_again() {
        let (said, trail) = ask("client", &[QS, "acme", "client"]);
        assert!(said.is_ok());
        assert_eq!(trail, [MMC, "team", "client"]);
    }

    #[test]
    fn a_place_out_of_reach_does_not_hide_the_other() {
        let no_quickstart = |parent: &str, depth: usize| match parent {
            QS => Err("404".to_string()),
            _ => drive(parent, depth),
        };
        assert!(find("client", &no_quickstart).is_ok());
        assert_eq!(find("x", &no_quickstart), Err(NOT_ALLOWED.into()));
        let offline = |_: &str, _: usize| Err("offline".to_string());
        assert_eq!(find("client", &offline), Err("offline".into()));
    }
}
