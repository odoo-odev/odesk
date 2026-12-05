//! Hosts the sandbox of a profile reaches without asking: odev's `ai.net_allow_<profile>` keys in
//! `odev.cfg`, listed with the shared `ai.net_allow` (read-only here: it holds odev's defaults
//! when unset, and rewriting it from a partial view could drop them). Adding and removing a host
//! of a profile is journaled. odev has no expiry for these entries, so there is none here either.

use crate::audit;
use crate::config::{cfg_get, odev_cfg_path, parse_cfg, set_odev_cfg};
use crate::profiles::load_profiles;
use serde::Serialize;
use serde_json::json;
use std::fs;

const SECTION: &str = "ai";
const SHARED_KEY: &str = "net_allow";
const PROFILE_PREFIX: &str = "net_allow_";

#[derive(Serialize, Debug, PartialEq)]
pub struct ProfileHosts {
    /// `None` for the list shared by every profile.
    profile: Option<String>,
    hosts: Vec<String>,
}

fn split(list: &str) -> Vec<String> {
    list.split(',')
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty())
        .collect()
}

/// A host or `*.host` pattern: letters, digits, dots and dashes, nothing a comma-separated
/// config value or a shell could take for something else.
fn valid_host(host: &str) -> bool {
    let name = host.strip_prefix("*.").unwrap_or(host);
    !name.is_empty()
        && name.len() <= 253
        && name.contains('.')
        && !name.starts_with(['.', '-'])
        && !name.ends_with(['.', '-'])
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

fn valid_profile(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The shared list, then one entry per profile of Odesk and per `net_allow_<profile>` key of odev.
fn lists() -> Vec<ProfileHosts> {
    let text = fs::read_to_string(odev_cfg_path()).unwrap_or_default();
    let entries = parse_cfg(&text)
        .into_iter()
        .find(|s| s.name == SECTION)
        .map(|s| s.entries)
        .unwrap_or_default();
    let mut out = vec![ProfileHosts {
        profile: None,
        hosts: entries
            .iter()
            .find(|(k, _)| k == SHARED_KEY)
            .map(|(_, v)| split(v))
            .unwrap_or_default(),
    }];
    let mut ids: Vec<String> = load_profiles().into_iter().map(|p| p.id).collect();
    for (key, _) in &entries {
        if let Some(id) = key.strip_prefix(PROFILE_PREFIX) {
            if !ids.iter().any(|i| i == id) {
                ids.push(id.to_string());
            }
        }
    }
    for id in ids.into_iter().filter(|i| valid_profile(i)) {
        let hosts = entries
            .iter()
            .find(|(k, _)| *k == format!("{PROFILE_PREFIX}{id}"))
            .map(|(_, v)| split(v))
            .unwrap_or_default();
        out.push(ProfileHosts {
            profile: Some(id),
            hosts,
        });
    }
    out
}

#[tauri::command]
pub fn net_allow_list() -> Vec<ProfileHosts> {
    lists()
}

fn write(profile: &str, hosts: &[String]) -> Result<(), String> {
    set_odev_cfg(
        SECTION.into(),
        format!("{PROFILE_PREFIX}{profile}"),
        hosts.join(","),
    )
}

fn current(profile: &str) -> Vec<String> {
    cfg_get(SECTION, &format!("{PROFILE_PREFIX}{profile}"))
        .map(|v| split(&v))
        .unwrap_or_default()
}

/// Allow `host` for good in the sandboxes of `profile`.
#[tauri::command]
pub fn net_allow_add(profile: String, host: String) -> Result<(), String> {
    let host = host.trim().to_lowercase();
    if !valid_profile(&profile) {
        return Err(format!("Invalid profile: {profile}"));
    }
    if !valid_host(&host) {
        return Err(format!("Invalid host: {host}"));
    }
    let mut hosts = current(&profile);
    if hosts.iter().any(|h| h.eq_ignore_ascii_case(&host)) {
        return Ok(());
    }
    hosts.push(host.clone());
    write(&profile, &hosts)?;
    audit::record("net.allow_add", json!({"host": host, "profile": profile}));
    Ok(())
}

/// Stop allowing `host` for `profile`.
#[tauri::command]
pub fn net_allow_remove(profile: String, host: String) -> Result<(), String> {
    if !valid_profile(&profile) {
        return Err(format!("Invalid profile: {profile}"));
    }
    let hosts = current(&profile);
    let kept: Vec<String> = hosts
        .iter()
        .filter(|h| !h.eq_ignore_ascii_case(host.trim()))
        .cloned()
        .collect();
    if kept.len() == hosts.len() {
        return Ok(());
    }
    write(&profile, &kept)?;
    audit::record(
        "net.allow_remove",
        json!({"host": host.trim(), "profile": profile}),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_hosts_and_patterns_only() {
        assert!(valid_host("api.example.com"));
        assert!(valid_host("*.odoo.com"));
        assert!(!valid_host("localhost"));
        assert!(!valid_host("a.com,b.com"));
        assert!(!valid_host("a b.com"));
        assert!(!valid_host("*.*.com"));
        assert!(!valid_host("https://a.com"));
        assert!(!valid_host("-a.com"));
        assert!(valid_profile("odoo-ps_2"));
        assert!(!valid_profile("a=b"));
    }

    #[test]
    fn splits_a_list() {
        assert_eq!(split(" a.com, ,b.com "), ["a.com", "b.com"]);
    }
}
