//! Hosts the sandbox of a profile reaches without asking: odev's `ai.net_allow_<profile>` keys in
//! `odev.cfg`, listed with the shared `ai.net_allow`. odev writes its default hosts to the shared
//! key on its first run, so defaults added to odev-plugin-ai later never reach that config: they
//! are read from the plugin's `net_allow_defaults.txt` to be shown and restored (Sync). Every
//! change is journaled. odev has no expiry for these entries, so there is none here either.

use crate::audit;
use crate::config::{cfg_get, odev_cfg_path, parse_cfg, set_odev_cfg};
use crate::profiles::load_profiles;
use serde::Serialize;
use serde_json::json;
use std::fs;

const SECTION: &str = "ai";
const SHARED_KEY: &str = "net_allow";
const PROFILE_PREFIX: &str = "net_allow_";
/// Where odev installs a plugin (the repository name with underscores) and its list of defaults.
const DEFAULTS_FILE: &str = ".config/odev/plugins/odev_plugin_ai/net_allow_defaults.txt";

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

/// A host or `*.host` pattern, with a port when odev asked about one (`host:8443`): letters,
/// digits, dots and dashes, nothing a comma-separated config value or a shell could take for
/// something else.
fn valid_host(host: &str) -> bool {
    let host = match host.rsplit_once(':') {
        Some((name, port))
            if !name.starts_with("*.") && port.parse::<u16>().is_ok_and(|p| p > 0) =>
        {
            name
        }
        Some(_) => return false,
        None => host,
    };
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

fn parse_defaults(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && valid_host(l))
        .map(str::to_lowercase)
        .collect()
}

/// The hosts odev-plugin-ai allows by default; empty when the plugin is missing or too old.
#[tauri::command]
pub fn net_allow_defaults() -> Vec<String> {
    let path = dirs::home_dir().unwrap_or_default().join(DEFAULTS_FILE);
    parse_defaults(&fs::read_to_string(path).unwrap_or_default())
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

/// The shared list as odev reads it: unset, it is the defaults.
fn shared() -> Vec<String> {
    cfg_get(SECTION, SHARED_KEY)
        .map(|v| split(&v))
        .unwrap_or_else(net_allow_defaults)
}

/// The hosts the sandbox of `profile` reaches without asking: the shared ones and its own.
#[cfg(target_os = "linux")]
pub(crate) fn hosts_of(profile: &str) -> Vec<String> {
    let mut hosts = shared();
    if valid_profile(profile) {
        hosts.extend(current(profile));
    }
    hosts
}

fn write_shared(hosts: &[String]) -> Result<(), String> {
    set_odev_cfg(SECTION.into(), SHARED_KEY.into(), hosts.join(","))
}

fn missing_defaults(hosts: &[String], defaults: Vec<String>) -> Vec<String> {
    defaults
        .into_iter()
        .filter(|d| !hosts.iter().any(|h| h.eq_ignore_ascii_case(d)))
        .collect()
}

/// Add the default hosts missing from the shared list; returns how many were added.
#[tauri::command]
pub fn net_allow_sync() -> Result<usize, String> {
    let mut hosts = shared();
    let added = missing_defaults(&hosts, net_allow_defaults());
    if added.is_empty() {
        return Ok(0);
    }
    hosts.extend(added.iter().cloned());
    write_shared(&hosts)?;
    audit::record("net.allow_sync", json!({"hosts": added}));
    Ok(added.len())
}

/// Allow `host` for good in the sandboxes of every profile: the network question's "Always,
/// everywhere".
#[tauri::command]
pub fn net_allow_shared_add(host: String) -> Result<(), String> {
    let host = host.trim().to_lowercase();
    if !valid_host(&host) {
        return Err(format!("Invalid host: {host}"));
    }
    let mut hosts = shared();
    if !hosts.iter().any(|h| h.eq_ignore_ascii_case(&host)) {
        hosts.push(host.clone());
        write_shared(&hosts)?;
        audit::record("net.allow_add", json!({"host": host, "profile": null}));
    }
    net_deny_shared_remove(host)
}

/// Stop allowing `host` in every profile (a default comes back with Sync).
#[tauri::command]
pub fn net_allow_shared_remove(host: String) -> Result<(), String> {
    let hosts = shared();
    let kept: Vec<String> = hosts
        .iter()
        .filter(|h| !h.eq_ignore_ascii_case(host.trim()))
        .cloned()
        .collect();
    if kept.len() == hosts.len() {
        return Ok(());
    }
    write_shared(&kept)?;
    audit::record("net.allow_remove", json!({"host": host.trim()}));
    Ok(())
}

/// odev's `ai.net_deny`: hosts refused in every profile, checked before any allowed one.
const DENY_KEY: &str = "net_deny";

/// The shared blocked list (odev has no default for it).
#[tauri::command]
pub fn net_deny_list() -> Vec<String> {
    cfg_get(SECTION, DENY_KEY)
        .map(|v| split(&v))
        .unwrap_or_default()
}

/// Refuse `host` for good in the sandboxes of every profile: "Block" in Internet
/// access. It leaves the shared allowed list too, so the two lists never disagree.
#[tauri::command]
pub fn net_deny_shared_add(host: String) -> Result<(), String> {
    let host = host.trim().to_lowercase();
    if !valid_host(&host) {
        return Err(format!("Invalid host: {host}"));
    }
    let mut hosts = net_deny_list();
    if !hosts.iter().any(|h| h.eq_ignore_ascii_case(&host)) {
        hosts.push(host.clone());
        set_odev_cfg(SECTION.into(), DENY_KEY.into(), hosts.join(","))?;
        audit::record("net.deny_add", json!({"host": host}));
    }
    net_allow_shared_remove(host)
}

/// Stop blocking `host`: the agent asks about it again.
#[tauri::command]
pub fn net_deny_shared_remove(host: String) -> Result<(), String> {
    let hosts = net_deny_list();
    let kept = without(&hosts, &host);
    if kept.len() == hosts.len() {
        return Ok(());
    }
    set_odev_cfg(SECTION.into(), DENY_KEY.into(), kept.join(","))?;
    audit::record("net.deny_remove", json!({"host": host.trim()}));
    Ok(())
}

fn without(hosts: &[String], host: &str) -> Vec<String> {
    hosts
        .iter()
        .filter(|h| !h.eq_ignore_ascii_case(host.trim()))
        .cloned()
        .collect()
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

/// odev's `ai.net_filter`: whether the sandbox reaches the internet only through odev's proxy.
const FILTER_KEY: &str = "net_filter";
const FILTER_MODES: &[&str] = &["off", "audit", "on"];

/// The current mode, `on` when unset (odev's default) or unknown.
#[tauri::command]
pub fn net_filter_get() -> String {
    cfg_get(SECTION, FILTER_KEY)
        .map(|v| v.trim().to_lowercase())
        .filter(|v| FILTER_MODES.contains(&v.as_str()))
        .unwrap_or_else(|| "on".into())
}

/// The plugin file that declares `--net-filter`, the filter of one conversation.
const NET_FILTER_OPTION_FILE: &str = ".config/odev/plugins/odev_plugin_ai/common/mixins.py";

/// Whether the installed plugin can set the filter of one conversation (`--net-filter`): only
/// then is the choice offered when a conversation is created. Linux only, as the filter.
#[tauri::command]
pub fn net_filter_option() -> bool {
    cfg!(target_os = "linux")
        && fs::read_to_string(crate::config::home().join(NET_FILTER_OPTION_FILE))
            .is_ok_and(|src| src.contains("\"--net-filter\""))
}

/// Set the mode, journaled: it decides what the sandbox may reach.
#[tauri::command]
pub fn net_filter_set(mode: String) -> Result<(), String> {
    if !FILTER_MODES.contains(&mode.as_str()) {
        return Err(format!("Unknown network filter mode: {mode}"));
    }
    let before = net_filter_get();
    set_odev_cfg(SECTION.into(), FILTER_KEY.into(), mode.clone())?;
    audit::record("net.filter", json!({"mode": mode, "before": before}));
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
        assert!(valid_host("db.example.com:5432"));
        assert!(!valid_host("*.example.com:5432"));
        assert!(!valid_host("a.com:"));
        assert!(!valid_host("a.com:0"));
        assert!(!valid_host("a.com:99999"));
        assert!(valid_profile("odoo-ps_2"));
        assert!(!valid_profile("a=b"));
    }

    #[test]
    fn reads_defaults_and_finds_the_missing_ones() {
        let defaults = parse_defaults("# comment\n\nA.com\n*.b.com\nnot a host\n");
        assert_eq!(defaults, ["a.com", "*.b.com"]);
        assert_eq!(missing_defaults(&["a.com".into()], defaults), ["*.b.com"]);
    }

    #[test]
    fn splits_a_list() {
        assert_eq!(split(" a.com, ,b.com "), ["a.com", "b.com"]);
    }
}
