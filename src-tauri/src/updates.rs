//! Whether newer odev and Claude Code releases are out. Everything is read-only:
//! the odev checkout is never fetched nor changed.
//!
//! - odev: like `Odev.update` (odev/common/odev.py), an update is pending when the
//!   release channel branch (`[update] release` in odev.cfg, `main` by default) has
//!   commits the local checkout lacks, asked with `git ls-remote`; the version is
//!   read from `odev/_version.py` on that branch on GitHub.
//! - Claude Code: the version file of its release channel (`autoUpdatesChannel` in
//!   `~/.claude/settings.json`, `latest` by default) used by the native installer,
//!   or the npm dist-tag of the same name.
//! - Odesk itself: the latest release on GitHub (self_update.rs). Without an answer (offline,
//!   or an install still fed by packages.soez.be before the first GitHub release), on Linux, the
//!   version the package manager would install, read from its cache only (`dnf -C`,
//!   `apt-cache`). Nothing for a build that was not installed from a release.

use crate::config::cfg_get;
use crate::pty::shell_quote;
use crate::system::{odev_line, run_with, version_of, Out};
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};
use tauri::AppHandle;

const STEP_TIMEOUT: Duration = Duration::from_millis(3500);
const TTL: Duration = Duration::from_secs(3600);
const OFFLINE_TTL: Duration = Duration::from_secs(300);
const CLAUDE_RELEASES: &str = "https://downloads.claude.ai/claude-code-releases";
const COPILOT_LATEST: &str = "https://registry.npmjs.org/@github/copilot/latest";
const AGY_MANIFEST_BASE: &str =
    "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests";

/// The newest odesk package the package manager knows of, from its cache.
const ODESK_LATEST: &str = "if command -v dnf >/dev/null 2>&1; then \
dnf -C -q repoquery --latest-limit=1 --queryformat '%{version}\\n' odesk 2>/dev/null; \
else apt-cache policy odesk 2>/dev/null | sed -n 's/^ *Candidate: *//p'; fi";

/// Upgrades the odesk package, with the password typed in the terminal.
const ODESK_UPGRADE: &str =
    "if command -v dnf >/dev/null 2>&1; then sudo dnf upgrade --refresh odesk; \
else sudo apt-get update && sudo apt-get install --only-upgrade odesk; fi";

/// Where the odev checkout is and what it is on, as `key=value` lines.
const ODEV_REPO_SCRIPT: &str = r#"cd "$(dirname "$(readlink -f "$(command -v odev)")")" &&
printf 'dir=%s\nbranch=%s\nurl=%s\n' "$(git rev-parse --show-toplevel)" "$(git symbolic-ref --short -q HEAD)" "$(git remote get-url origin)""#;

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Upd {
    current: Option<String>,
    latest: Option<String>,
    update_available: bool,
    /// Odesk only: the version already installed, used once it restarts.
    restart: Option<String>,
}

#[derive(Serialize, Clone, Default)]
pub struct UpdateStatus {
    odev: Upd,
    claude: Upd,
    copilot: Upd,
    agy: Upd,
    odesk: Upd,
}

static CACHE: Mutex<Option<(Instant, UpdateStatus)>> = Mutex::new(None);

// ---------------------------------------------------------------- versions

/// `2.1.3` → ([2, 1, 3], no pre-release); `1.0.0-beta.2` → ([1, 0, 0], pre-release).
fn parse_version(v: &str) -> Option<(Vec<u64>, Option<&str>)> {
    let v = v.trim().trim_start_matches('v');
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (v, None),
    };
    let nums = core
        .split('.')
        .map(|n| n.parse().ok())
        .collect::<Option<Vec<u64>>>()?;
    Some((nums, pre))
}

/// Semantic comparison; a release is newer than its pre-releases.
fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    let (an, ap) = parse_version(a)?;
    let (bn, bp) = parse_version(b)?;
    let len = an.len().max(bn.len());
    let pad = |v: &[u64]| {
        (0..len)
            .map(|i| v.get(i).copied().unwrap_or(0))
            .collect::<Vec<_>>()
    };
    Some(pad(&an).cmp(&pad(&bn)).then(match (ap, bp) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => x.cmp(y),
    }))
}

pub(crate) fn is_newer(latest: Option<&str>, current: Option<&str>) -> bool {
    matches!(
        (latest, current),
        (Some(l), Some(c)) if compare_versions(l, c) == Some(Ordering::Greater)
    )
}

/// The version on the last non-empty line, if it looks like one.
fn version_line(out: &Out) -> Option<String> {
    let line = out.text.lines().map(str::trim).rfind(|l| !l.is_empty())?;
    parse_version(line).map(|_| line.to_string())
}

/// `{"version": "1.5.24", ...}` → `1.5.24`.
fn json_version(text: &str) -> Option<String> {
    let v = serde_json::from_str::<serde_json::Value>(text).ok()?;
    let ver = v.get("version")?.as_str()?.trim();
    parse_version(ver).map(|_| ver.to_string())
}

fn agy_manifest_url() -> String {
    let platform = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "darwin_arm64",
        ("macos", _) => "darwin_amd64",
        ("linux", "aarch64") => "linux_arm64",
        _ => "linux_amd64",
    };
    format!("{AGY_MANIFEST_BASE}/{platform}.json")
}

/// `__version__ = "4.35.0"` → `4.35.0`.
fn python_version(text: &str) -> Option<String> {
    let line = text
        .lines()
        .find(|l| l.trim_start().starts_with("__version__"))?;
    let value = line.split_once('=')?.1.trim().trim_matches(['"', '\'']);
    parse_version(value).map(|_| value.to_string())
}

/// `git@github.com:owner/repo.git` or `https://github.com/owner/repo` → `owner/repo`.
fn github_slug(url: &str) -> Option<String> {
    let rest = url
        .trim()
        .strip_prefix("git@github.com:")
        .or_else(|| url.trim().strip_prefix("https://github.com/"))
        .or_else(|| url.trim().strip_prefix("ssh://git@github.com/"))?;
    let slug = rest.trim_end_matches('/').trim_end_matches(".git");
    (slug.split('/').count() == 2).then(|| slug.to_string())
}

fn key_values(text: &str) -> HashMap<&str, &str> {
    text.lines()
        .filter_map(|l| l.trim().split_once('='))
        .collect()
}

// ---------------------------------------------------------------- probes

fn run_parallel(cmds: &[String]) -> Vec<Out> {
    thread::scope(|s| {
        let handles: Vec<_> = cmds
            .iter()
            .map(|c| s.spawn(move || run_with(c, STEP_TIMEOUT)))
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join().unwrap_or(Out {
                    code: None,
                    text: String::new(),
                })
            })
            .collect()
    })
}

fn claude_channel() -> String {
    let path = dirs::home_dir()
        .unwrap_or_default()
        .join(".claude")
        .join("settings.json");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("autoUpdatesChannel")?.as_str().map(str::to_string))
        .filter(|c| c == "stable" || c == "latest")
        .unwrap_or_else(|| "latest".into())
}

fn claude_latest_cmd() -> String {
    let ch = claude_channel();
    format!(
        "curl -fsSL -m 3 {CLAUDE_RELEASES}/{ch} || npm view @anthropic-ai/claude-code dist-tags.{ch}"
    )
}

fn odev_channel() -> String {
    cfg_get("update", "release").unwrap_or_else(|| "main".into())
}

/// Remote head of the channel branch and whether the checkout already has it.
fn odev_remote_cmd(dir: &str, slug: &str, channel: &str) -> String {
    let url = shell_quote(&format!("https://github.com/{slug}.git"));
    let head = shell_quote(&format!("refs/heads/{channel}"));
    format!(
        "cd {} && sha=$(GIT_TERMINAL_PROMPT=0 git ls-remote {url} {head} | cut -f1) && [ -n \"$sha\" ] && \
         if git merge-base --is-ancestor \"$sha\" HEAD 2>/dev/null; then echo behind=0; else echo behind=1; fi",
        shell_quote(dir)
    )
}

fn odev_version_cmd(slug: &str, channel: &str) -> String {
    let url = format!("https://raw.githubusercontent.com/{slug}/{channel}/odev/_version.py");
    format!("curl -fsSL -m 3 {}", shell_quote(&url))
}

/// Second step for odev, once its checkout is known.
fn odev_upd(current: Option<String>, repo: &Out) -> Upd {
    let info = key_values(&repo.text);
    let slug = info.get("url").and_then(|u| github_slug(u));
    let (Some(dir), Some(slug)) = (info.get("dir").filter(|d| !d.is_empty()), slug) else {
        return Upd {
            current,
            ..Upd::default()
        };
    };
    let channel = odev_channel();
    let on_channel = info.get("branch") == Some(&channel.as_str());
    let outs = run_parallel(&[
        odev_version_cmd(&slug, &channel),
        odev_remote_cmd(dir, &slug, &channel),
    ]);
    let latest = outs[0]
        .ok()
        .then(|| python_version(&outs[0].text))
        .flatten();
    let behind =
        on_channel && outs[1].ok() && key_values(&outs[1].text).get("behind") == Some(&"1");
    // Off the channel branch (a development checkout), `odev update` only pulls that
    // branch and reports odev up to date: offering the channel's release there leads
    // to a button that does nothing.
    Upd {
        update_available: on_channel && (behind || is_newer(latest.as_deref(), current.as_deref())),
        current,
        latest,
        restart: None,
    }
}

fn claude_upd(current: &Out, latest: &Out) -> Upd {
    let current = current.ok().then(|| version_of(&current.text)).flatten();
    let latest = latest.ok().then(|| version_line(latest)).flatten();
    Upd {
        update_available: is_newer(latest.as_deref(), current.as_deref()),
        current,
        latest,
        restart: None,
    }
}

fn json_upd(current: &Out, latest: &Out) -> Upd {
    let current = current.ok().then(|| version_of(&current.text)).flatten();
    let latest = latest.ok().then(|| json_version(&latest.text)).flatten();
    Upd {
        update_available: is_newer(latest.as_deref(), current.as_deref()),
        current,
        latest,
        restart: None,
    }
}

/// `0.14.2` from dnf, `0.14.2-53` from apt (its Debian revision dropped); apt's `(none)` is none.
pub(crate) fn package_version(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).rfind(|l| !l.is_empty())?;
    let ver = line.split_once('-').map_or(line, |(v, _)| v);
    parse_version(ver).map(|_| ver.to_string())
}

/// `installed`: the version put on the disk since this Odesk started, if any.
fn odesk_upd(released: Option<String>, packaged: &Out, installed: Option<String>) -> Upd {
    let current = Some(env!("CARGO_PKG_VERSION").to_string());
    let latest = released.or_else(|| {
        packaged
            .ok()
            .then(|| package_version(&packaged.text))
            .flatten()
    });
    let have = installed.as_deref().or(current.as_deref());
    let update_available = is_newer(latest.as_deref(), have);
    Upd {
        update_available,
        current,
        latest,
        // Something newer still: it is installed first, for a single restart.
        restart: installed.filter(|_| !update_available),
    }
}

/// Odesk is left out: a build not installed from the packages never has a latest version.
fn all_latest_known(s: &UpdateStatus) -> bool {
    [&s.odev, &s.claude, &s.copilot, &s.agy]
        .iter()
        .all(|u| u.current.is_none() || u.latest.is_some())
}

fn compute_updates(app: &AppHandle, force: bool) -> UpdateStatus {
    let cached = CACHE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some((at, status)) = cached.filter(|_| !force) {
        let ttl = if all_latest_known(&status) {
            TTL
        } else {
            OFFLINE_TTL
        };
        if at.elapsed() < ttl {
            return status;
        }
    }
    let copilot_latest =
        format!("command -v copilot >/dev/null 2>&1 && curl -fsSL -m 3 {COPILOT_LATEST}");
    let agy_latest = format!(
        "command -v agy >/dev/null 2>&1 && curl -fsSL -m 3 {}",
        agy_manifest_url()
    );
    let (released, installed, outs) = thread::scope(|s| {
        let released = s.spawn(|| crate::self_update::latest_version(app));
        let installed = s.spawn(crate::self_update::waiting_for_restart);
        let outs = run_parallel(&[
            "odev version".into(),
            ODEV_REPO_SCRIPT.into(),
            "claude --version".into(),
            claude_latest_cmd(),
            "copilot --version".into(),
            copilot_latest,
            "agy --version".into(),
            agy_latest,
            if cfg!(target_os = "linux") {
                ODESK_LATEST.into()
            } else {
                "false".into()
            },
        ]);
        (
            released.join().ok().flatten(),
            installed.join().ok().flatten(),
            outs,
        )
    });
    let odev_current = outs[0]
        .ok()
        .then(|| odev_line(&outs[0]).and_then(|l| version_of(&l)))
        .flatten();
    let status = UpdateStatus {
        odev: odev_upd(odev_current, &outs[1]),
        claude: claude_upd(&outs[2], &outs[3]),
        copilot: json_upd(&outs[4], &outs[5]),
        agy: json_upd(&outs[6], &outs[7]),
        odesk: odesk_upd(released, &outs[8], installed),
    };
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), status.clone()));
    status
}

/// Installed and latest versions of odev, Claude Code, Copilot CLI and Antigravity CLI,
/// cached for an hour; `force` asks again.
#[tauri::command]
pub async fn update_status(app: AppHandle, force: Option<bool>) -> UpdateStatus {
    tauri::async_runtime::spawn_blocking(move || compute_updates(&app, force.unwrap_or(false)))
        .await
        .unwrap_or_default()
}

/// The command updating each tool of `keys` (`odev`, `claude`, `copilot`, `agy`, `odesk`, or
/// `all` for odev and Claude Code), one after the other, for a task terminal. Odesk's new
/// release is downloaded and checked first; on macOS it is not in the line (`odesk_install`).
#[tauri::command]
pub async fn update_command(app: AppHandle, keys: Vec<String>) -> Result<String, String> {
    let odesk = if !keys.iter().any(|k| k == "odesk") || cfg!(target_os = "macos") {
        None
    } else {
        Some(
            crate::self_update::install_line(&app)
                .await?
                .unwrap_or_else(|| ODESK_UPGRADE.to_string()),
        )
    };
    let line = update_line(&keys, odesk.as_deref()).ok_or("Nothing to update.")?;
    Ok(crate::trust::issue(line))
}

/// `odesk`: the line installing Odesk's new version, none to leave it out.
fn update_line(keys: &[String], odesk: Option<&str>) -> Option<String> {
    let mut tools: Vec<&str> = Vec::new();
    for key in keys {
        let names: &[&str] = match key.as_str() {
            "odev" => &["odev"],
            "claude" => &["claude"],
            "copilot" => &["copilot"],
            "agy" => &["agy"],
            "odesk" if odesk.is_some() => &["odesk"],
            "all" => &["odev", "claude"],
            _ => &[],
        };
        for name in names {
            if !tools.contains(name) {
                tools.push(name);
            }
        }
    }
    let parts: Vec<String> = tools
        .iter()
        .map(|t| match *t {
            "odesk" => odesk.unwrap_or_default().to_string(),
            t => format!("{t} update"),
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join(" && "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_lines_chain_known_tools_once() {
        let keys = |k: &[&str]| k.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            update_line(&keys(&["all", "claude"]), None).as_deref(),
            Some("odev update && claude update")
        );
        assert_eq!(
            update_line(&keys(&["agy", "rm -rf"]), None).as_deref(),
            Some("agy update")
        );
        assert_eq!(update_line(&keys(&["x"]), None), None);
        assert_eq!(update_line(&keys(&["odesk"]), None), None);
        assert_eq!(
            update_line(&keys(&["odev", "odesk"]), Some(ODESK_UPGRADE)).as_deref(),
            Some(format!("odev update && {ODESK_UPGRADE}").as_str())
        );
    }

    #[test]
    fn package_versions_lose_their_revision() {
        assert_eq!(package_version("0.14.2\n").as_deref(), Some("0.14.2"));
        assert_eq!(package_version("0.15.0-53").as_deref(), Some("0.15.0"));
        assert_eq!(package_version("(none)"), None);
        assert_eq!(package_version(""), None);
    }

    #[test]
    fn an_installed_odesk_asks_for_a_restart_only() {
        let none = Out {
            code: Some(1),
            text: String::new(),
        };
        let v = |s: &str| Some(s.to_string());
        let upd = |latest, installed| odesk_upd(latest, &none, installed);
        let new = upd(v("999.0.0"), None);
        assert!(new.update_available && new.restart.is_none());
        let installed = upd(v("999.0.0"), v("999.0.0"));
        assert!(!installed.update_available);
        assert_eq!(installed.restart, v("999.0.0"));
        // Offline.
        assert_eq!(upd(None, v("999.0.0")).restart, v("999.0.0"));
        let newer_still = upd(v("999.0.1"), v("999.0.0"));
        assert!(newer_still.update_available && newer_still.restart.is_none());
    }

    #[test]
    fn compares_versions() {
        assert_eq!(compare_versions("2.1.10", "2.1.9"), Some(Ordering::Greater));
        assert_eq!(compare_versions("4.35", "4.35.0"), Some(Ordering::Equal));
        assert_eq!(
            compare_versions("1.0.0-beta", "1.0.0"),
            Some(Ordering::Less)
        );
        assert_eq!(compare_versions("v1.2.0", "1.10.0"), Some(Ordering::Less));
        assert_eq!(compare_versions("x", "1.0"), None);
        assert!(is_newer(Some("2.1.332"), Some("2.1.326")));
        assert!(!is_newer(None, Some("1.0")));
        assert!(!is_newer(Some("1.0"), None));
    }

    #[test]
    fn reads_versions() {
        assert_eq!(
            python_version("# x\n__version__ = \"4.35.0\"\n").as_deref(),
            Some("4.35.0")
        );
        let out = Out {
            code: Some(0),
            text: "motd\n2.1.332\n".into(),
        };
        assert_eq!(version_line(&out).as_deref(), Some("2.1.332"));
        let html = Out {
            code: Some(0),
            text: "<html>".into(),
        };
        assert_eq!(version_line(&html), None);
        assert_eq!(
            json_version(r#"{"version":"1.5.24","url":"https://example.com"}"#).as_deref(),
            Some("1.5.24")
        );
        assert_eq!(
            json_version(r#"{"version":"1.0.120"}"#).as_deref(),
            Some("1.0.120")
        );
        assert_eq!(json_version(r#"{"version":"nope"}"#), None);
        assert_eq!(json_version("<html>"), None);
    }

    #[test]
    fn github_slugs() {
        for url in [
            "git@github.com:odoo-odev/odev.git",
            "https://github.com/odoo-odev/odev",
            "ssh://git@github.com/odoo-odev/odev.git",
        ] {
            assert_eq!(github_slug(url).as_deref(), Some("odoo-odev/odev"));
        }
        assert_eq!(github_slug("git@gitlab.com:a/b.git"), None);
    }
}
