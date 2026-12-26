//! Odesk's own updates, from the releases of github.com/odoo-odev/odesk: their `latest.json`
//! (`plugins.updater` in tauri.conf.json, written by scripts/updater-manifest.mjs) gives the
//! version and, for each kind of install, the file and its signature. The updater plugin
//! downloads the file and checks the signature against the key built into Odesk, then:
//! - macOS: the plugin replaces Odesk.app; the new version starts with the next launch;
//! - Linux: the checked .rpm / .deb is saved in Odesk's cache folder and installed by dnf or
//!   apt in a terminal, where the user types their password and sees what happens (the plugin
//!   would run `rpm -U` / `dpkg -i`, which resolve no dependency and need a polkit agent).
//!
//! A build that was not installed from a package or a .dmg (development) never looks.

use crate::pty::shell_quote;
use crate::system::run_with;
use crate::updates::{is_newer, package_version};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);
/// How long a restart waits for the conversations to stop: odev takes seconds to close a sandbox.
const STOP_TIMEOUT: Duration = Duration::from_secs(10);

/// Which package installed the running Odesk.
const OWNER: &str = "if rpm -q --quiet odesk 2>/dev/null; then echo rpm; \
elif dpkg-query -W -f='${Status}' odesk 2>/dev/null | grep -q 'ok installed'; then echo deb; fi";

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Rpm,
    Deb,
    App,
}

/// The update found by the last check, kept for the download.
static PENDING: Mutex<Option<Update>> = Mutex::new(None);

/// How the running Odesk was installed, if from a release. Blocking (asks rpm / dpkg).
fn install_kind() -> Option<Kind> {
    let exe = std::env::current_exe().ok()?;
    if cfg!(target_os = "macos") {
        return exe
            .to_string_lossy()
            .contains(".app/Contents/MacOS/")
            .then_some(Kind::App);
    }
    // A development build run on a machine where the package is installed too.
    if !exe.starts_with("/usr") {
        return None;
    }
    kind_of(&run_with(OWNER, Duration::from_secs(3)).text)
}

fn kind_of(text: &str) -> Option<Kind> {
    match text.lines().map(str::trim).rfind(|l| !l.is_empty())? {
        "rpm" => Some(Kind::Rpm),
        "deb" => Some(Kind::Deb),
        _ => None,
    }
}

/// The command giving the version installed on the disk.
fn installed_cmd(kind: Kind, exe: &Path) -> Option<String> {
    Some(match kind {
        Kind::Rpm => "rpm -q --qf '%{VERSION}\\n' odesk".into(),
        Kind::Deb => "dpkg-query -W -f='${Version}\\n' odesk".into(),
        Kind::App => {
            // Odesk.app/Contents/MacOS/odesk
            let plist = exe.parent()?.parent()?.join("Info.plist");
            format!(
                "/usr/bin/plutil -extract CFBundleShortVersionString raw -o - {}",
                shell_quote(&plist.to_string_lossy())
            )
        }
    })
}

/// The version installed over the running one, which goes on until Odesk restarts; `None` when
/// they are the same. Blocking.
pub(crate) fn waiting_for_restart() -> Option<String> {
    let cmd = installed_cmd(install_kind()?, &std::env::current_exe().ok()?)?;
    let out = run_with(&cmd, Duration::from_secs(3));
    let installed = out.ok().then(|| package_version(&out.text)).flatten()?;
    is_newer(Some(&installed), Some(env!("CARGO_PKG_VERSION"))).then_some(installed)
}

/// The key of this install in `latest.json`.
fn target(kind: Kind) -> String {
    let arch = std::env::consts::ARCH;
    match kind {
        Kind::App => "darwin-universal".into(),
        Kind::Rpm => format!("linux-{arch}-rpm"),
        Kind::Deb => format!("linux-{arch}-deb"),
    }
}

async fn check(app: &AppHandle, kind: Kind) -> Result<Option<Update>, String> {
    let updater = app
        .updater_builder()
        .target(target(kind))
        .timeout(CHECK_TIMEOUT)
        .build()
        .map_err(|e| e.to_string())?;
    let found = updater.check().await.map_err(|e| e.to_string())?;
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = found.clone();
    Ok(found)
}

/// The newest released version, or the running one when it is the newest; `None` when this is
/// no released build or GitHub did not answer. Blocking: called from the update probes' thread.
pub(crate) fn latest_version(app: &AppHandle) -> Option<String> {
    let kind = install_kind()?;
    let found = tauri::async_runtime::block_on(check(app, kind)).ok()?;
    Some(found.map_or_else(|| env!("CARGO_PKG_VERSION").to_string(), |u| u.version))
}

/// The pending update, downloaded, its signature checked.
async fn download(app: &AppHandle, kind: Kind) -> Result<(Update, Vec<u8>), String> {
    let pending = PENDING.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let update = match pending {
        Some(u) => u,
        None => check(app, kind)
            .await
            .map_err(|_| "GitHub did not answer: check the connection and try again.")?
            .ok_or("Odesk is already up to date.")?,
    };
    let installed = tauri::async_runtime::spawn_blocking(waiting_for_restart)
        .await
        .ok()
        .flatten();
    if installed.is_some() && !is_newer(Some(&update.version), installed.as_deref()) {
        return Err("The new version is already installed: restart Odesk to use it.".into());
    }
    let mut update = update;
    // The check's short timeout is carried over to the download, which needs much longer.
    update.timeout = Some(DOWNLOAD_TIMEOUT);
    let bytes = update
        .download(|_, _| {}, || {})
        .await
        .map_err(|e| format!("The new version could not be downloaded: {e}"))?;
    Ok((update, bytes))
}

/// Linux: the terminal line installing the new release, once downloaded and checked; `None`
/// when no release of GitHub is pending (the package manager's own repository may have one).
pub(crate) async fn install_line(app: &AppHandle) -> Result<Option<String>, String> {
    if PENDING.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
        return Ok(None);
    }
    let kind = tauri::async_runtime::spawn_blocking(install_kind)
        .await
        .ok()
        .flatten();
    let Some(kind @ (Kind::Rpm | Kind::Deb)) = kind else {
        return Ok(None);
    };
    let (update, bytes) = download(app, kind).await?;
    let file = save(kind, &update.version, &bytes)
        .map_err(|e| format!("The new version could not be saved: {e}"))?;
    Ok(Some(package_line(kind, &file)))
}

/// In a folder of its own under the user's cache: no other user can swap the file before it
/// is installed, as they could in /tmp.
fn save(kind: Kind, version: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let dir = dirs::cache_dir()
        .ok_or_else(|| std::io::Error::other("no cache folder"))?
        .join("odesk")
        .join("update");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let ext = if kind == Kind::Rpm { "rpm" } else { "deb" };
    let file = dir.join(format!("odesk-{version}.{ext}"));
    std::fs::write(&file, bytes)?;
    Ok(file)
}

fn package_line(kind: Kind, file: &Path) -> String {
    let f = shell_quote(&file.to_string_lossy());
    match kind {
        Kind::Rpm => format!(
            "if command -v dnf >/dev/null 2>&1; then sudo dnf install {f}; else sudo rpm -U {f}; fi"
        ),
        _ => format!("sudo apt-get install {f}"),
    }
}

/// macOS: downloads the new release, checks it and replaces Odesk.app with it. The running
/// Odesk goes on; the new one starts with the next launch.
#[tauri::command]
pub async fn odesk_install(app: AppHandle) -> Result<(), String> {
    let kind = tauri::async_runtime::spawn_blocking(install_kind)
        .await
        .ok()
        .flatten();
    if kind != Some(Kind::App) {
        return Err(
            "This copy of Odesk was not installed from a release: it cannot update itself.".into(),
        );
    }
    let (update, bytes) = download(&app, Kind::App).await?;
    update
        .install(bytes)
        .map_err(|e| format!("The new version could not be installed: {e}"))?;
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(())
}

/// Close Odesk and open it again, on the version installed meanwhile. The conversations are stopped
/// first, or the new Odesk would find them still open elsewhere.
#[tauri::command]
pub async fn odesk_restart(app: AppHandle) {
    let handle = app.clone();
    let _ = tauri::async_runtime::spawn_blocking(move || {
        let mut left = crate::chat::stop_all();
        left.extend(crate::pty::stop_all(
            &handle.state::<crate::pty::PtyState>(),
        ));
        let start = Instant::now();
        while left.iter().any(|t| !t.is_finished()) && start.elapsed() < STOP_TIMEOUT {
            std::thread::sleep(Duration::from_millis(50));
        }
    })
    .await;
    app.request_restart();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_owner() {
        assert_eq!(kind_of("motd\nrpm\n"), Some(Kind::Rpm));
        assert_eq!(kind_of("deb"), Some(Kind::Deb));
        assert_eq!(kind_of(""), None);
        assert_eq!(kind_of("odesk is not installed"), None);
    }

    #[test]
    fn asks_for_the_version_on_the_disk() {
        let exe = Path::new("/Applications/My Apps/Odesk.app/Contents/MacOS/odesk");
        let mac = installed_cmd(Kind::App, exe).unwrap();
        assert!(mac.ends_with("'/Applications/My Apps/Odesk.app/Contents/Info.plist'"));
        let rpm = installed_cmd(Kind::Rpm, exe).unwrap();
        assert_eq!(rpm, r"rpm -q --qf '%{VERSION}\n' odesk");
        let deb = installed_cmd(Kind::Deb, exe).unwrap();
        assert_eq!(deb, r"dpkg-query -W -f='${Version}\n' odesk");
    }

    #[test]
    fn targets_match_the_manifest() {
        assert_eq!(target(Kind::App), "darwin-universal");
        assert!(target(Kind::Rpm).starts_with("linux-") && target(Kind::Rpm).ends_with("-rpm"));
    }

    #[test]
    fn installs_with_the_package_manager() {
        let f = Path::new("/home/a b/.cache/odesk/update/odesk-1.0.0.rpm");
        let rpm = package_line(Kind::Rpm, f);
        assert!(rpm.contains("sudo dnf install '/home/a b/.cache/odesk/update/odesk-1.0.0.rpm'"));
        let deb = package_line(Kind::Deb, Path::new("/x/odesk-1.0.0.deb"));
        assert_eq!(deb, "sudo apt-get install /x/odesk-1.0.0.deb");
    }
}
