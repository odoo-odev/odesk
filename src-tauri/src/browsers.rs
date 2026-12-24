//! The browsers of this computer, for Settings → Conversations → Browsers to offer them by name
//! instead of asking for a command. Only looked for: none is started here.

use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Serialize, Debug, PartialEq)]
pub struct Browser {
    name: &'static str,
    /// What the setting keeps, as a user would have typed it.
    cmd: String,
}

/// Name, commands it may have, Flatpak id, macOS application.
const KNOWN: [(&str, &[&str], &str, &str); 9] = [
    ("Firefox", &["firefox"], "org.mozilla.firefox", "Firefox"),
    (
        "Google Chrome",
        &["google-chrome", "google-chrome-stable"],
        "com.google.Chrome",
        "Google Chrome",
    ),
    (
        "Chromium",
        &["chromium", "chromium-browser"],
        "org.chromium.Chromium",
        "Chromium",
    ),
    (
        "Brave",
        &["brave-browser", "brave"],
        "com.brave.Browser",
        "Brave Browser",
    ),
    (
        "Microsoft Edge",
        &["microsoft-edge", "microsoft-edge-stable"],
        "com.microsoft.Edge",
        "Microsoft Edge",
    ),
    (
        "Vivaldi",
        &["vivaldi", "vivaldi-stable"],
        "com.vivaldi.Vivaldi",
        "Vivaldi",
    ),
    ("Opera", &["opera"], "com.opera.Opera", "Opera"),
    (
        "LibreWolf",
        &["librewolf"],
        "io.gitlab.librewolf-community",
        "LibreWolf",
    ),
    ("Zen", &["zen-browser", "zen"], "app.zen_browser.zen", "Zen"),
];

/// The browsers found in `dirs` (those of the PATH, then Flatpak's), each once.
fn found_in(dirs: &[PathBuf]) -> Vec<Browser> {
    let there = |name: &str| dirs.iter().any(|d| d.join(name).is_file());
    KNOWN
        .iter()
        .filter_map(|(name, commands, flatpak, _)| {
            let cmd = commands.iter().chain([flatpak]).find(|c| there(c))?;
            Some(Browser {
                name,
                cmd: (*cmd).to_string(),
            })
        })
        .collect()
}

/// The applications of macOS, opened by their name; Safari is always there.
fn mac_apps(dirs: &[PathBuf]) -> Vec<Browser> {
    let there = |app: &str| dirs.iter().any(|d| d.join(format!("{app}.app")).is_dir());
    KNOWN
        .iter()
        .map(|(name, _, _, app)| (*name, *app))
        .chain([("Safari", "Safari")])
        .filter(|(_, app)| there(app))
        .map(|(name, app)| Browser {
            name,
            cmd: format!("open -a \"{app}\""),
        })
        .collect()
}

#[tauri::command]
pub fn installed_browsers() -> Vec<Browser> {
    let home = dirs::home_dir().unwrap_or_default();
    if cfg!(target_os = "macos") {
        return mac_apps(&["/Applications".into(), home.join("Applications")]);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut places: Vec<PathBuf> = std::env::split_paths(&path).collect();
    places.push(Path::new("/var/lib/flatpak/exports/bin").into());
    places.push(home.join(".local/share/flatpak/exports/bin"));
    found_in(&places)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn browsers_are_found_once_and_by_name() {
        let root = std::env::temp_dir().join(format!("odesk-browsers-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (bin, flat) = (root.join("bin"), root.join("flatpak"));
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(flat.join("Safari.app")).unwrap();
        for f in ["google-chrome", "google-chrome-stable", "vim"] {
            fs::write(bin.join(f), "").unwrap();
        }
        fs::write(flat.join("org.mozilla.firefox"), "").unwrap();
        let cmds = |l: Vec<Browser>| l.into_iter().map(|b| b.cmd).collect::<Vec<_>>();
        assert_eq!(
            cmds(found_in(&[bin, flat.clone()])),
            ["org.mozilla.firefox", "google-chrome"]
        );
        assert_eq!(cmds(mac_apps(&[flat])), ["open -a \"Safari\""]);
        let _ = fs::remove_dir_all(&root);
    }
}
