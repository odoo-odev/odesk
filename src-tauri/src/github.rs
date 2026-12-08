//! GitHub tokens of the `odev ai` sandbox, one per organisation.
//!
//! The tokens live in odev's encrypted secret store: Odesk never keeps one. It hands the token to
//! `odev ai-token set <org>` on stdin (never in the arguments, where `ps` would show it) and asks
//! `odev ai-token status|remove` for the rest. Only offered when `gh` is installed.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use crate::system::run_with;

const TIMEOUT: Duration = Duration::from_secs(30);

/// What GitHub accepts as an organisation or user name: it also keeps the shell safe.
fn valid_org(org: &str) -> bool {
    let mut chars = org.chars();
    org.len() <= 39
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn checked_org(org: &str) -> Result<String, String> {
    let org = org.trim().to_lowercase();
    if valid_org(&org) {
        Ok(org)
    } else {
        Err("This is not a GitHub organisation name.".into())
    }
}

/// Send `token` to `odev ai-token set <org>` on its stdin.
fn set_token(org: &str, token: &str) -> Result<(), String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let script = crate::login_shell_script(&shell, &format!("odev ai-token set {org}"));
    let mut child = Command::new(shell)
        .args(["-lc", &script])
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not start odev: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(token.as_bytes())
            .map_err(|e| format!("Could not give the token to odev: {e}"))?;
    }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    let out = rx
        .recv_timeout(TIMEOUT)
        .map_err(|_| "odev did not answer in time.".to_string())?
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
    Err(text
        .trim()
        .lines()
        .last()
        .unwrap_or("odev failed.")
        .to_string())
}

/// Whether `gh` is installed: the tokens are only useful then.
#[tauri::command]
pub async fn github_cli_available() -> bool {
    tauri::async_runtime::spawn_blocking(move || -> bool {
        run_with("command -v gh", Duration::from_secs(5)).ok()
    })
    .await
    .unwrap_or_default()
}

/// Whether the installed odev has `odev ai-token` (odev-plugin-ai-netproxy), read from odev's
/// own command index: without it nothing can be stored.
#[tauri::command]
pub async fn github_token_command_available() -> bool {
    tauri::async_runtime::spawn_blocking(move || -> bool {
        let index = dirs::home_dir()
            .unwrap_or_default()
            .join(".config/odev/odev-commands.json");
        std::fs::read_to_string(index)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .is_some_and(|v| v["commands"].get("ai-token").is_some())
    })
    .await
    .unwrap_or_default()
}

/// `true` when a token is stored for `org`.
#[tauri::command]
pub async fn github_token_status(org: String) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<bool, String> {
        let org = checked_org(&org)?;
        let out = run_with(&format!("odev ai-token status {org}"), TIMEOUT);
        if !out.ok() {
            return Err(out.text);
        }
        Ok(out.text.lines().any(|l| l.trim() == "stored"))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Warning codes for a token wider than the agent needs (`odev ai-token check`), empty when fine.
#[tauri::command]
pub async fn github_token_check(org: String) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<Vec<String>, String> {
        let org = checked_org(&org)?;
        let out = run_with(&format!("odev ai-token check {org}"), TIMEOUT);
        if !out.ok() {
            return Err(out.text);
        }
        Ok(out
            .text
            .lines()
            .map(str::trim)
            .filter(|l| is_warning_code(l))
            .map(str::to_string)
            .collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// A warning code (`many_repositories:84`), not odev's log lines nor `ok`. `write_code` is left
/// out: odev reads it from the permissions of the user on each repository, which a fine-grained
/// token does not narrow, so it fires for a token whose Contents access is read-only.
fn is_warning_code(line: &str) -> bool {
    let name = line.split(':').next().unwrap_or("");
    !name.is_empty()
        && name != "ok"
        && name != "write_code"
        && name.chars().all(|c| c.is_ascii_lowercase() || c == '_')
}

/// Store the token of `org` in odev's secret store.
#[tauri::command]
pub async fn github_token_save(org: String, token: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        set_token(&checked_org(&org)?, token.trim())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Forget the token of `org`.
#[tauri::command]
pub async fn github_token_remove(org: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let org = checked_org(&org)?;
        let out = run_with(&format!("odev ai-token remove {org}"), TIMEOUT);
        if out.ok() {
            Ok(())
        } else {
            Err(out.text)
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_the_warning_codes() {
        let kept: Vec<_> = [
            "[i] Loading commands",
            "ok",
            "write_code",
            "many_repositories:84",
            "classic",
        ]
        .into_iter()
        .filter(|l| is_warning_code(l))
        .collect();
        assert_eq!(kept, ["many_repositories:84", "classic"]);
    }

    #[test]
    fn accepts_organisation_names_only() {
        assert_eq!(checked_org(" Odoo-Odev ").as_deref(), Ok("odoo-odev"));
        for bad in [
            "",
            "-odoo",
            "a b",
            "a;rm -rf ~",
            "../x",
            "$(id)",
            &"a".repeat(40),
        ] {
            assert!(checked_org(bad).is_err(), "{bad:?}");
        }
    }
}
