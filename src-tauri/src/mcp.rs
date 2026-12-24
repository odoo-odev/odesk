//! A folder's MCP servers, kept with odev's settings in `~/.config/odev/ai-mcp.json`:
//! `{"<folder>": {"mcpServers": {name: {...}}}}`, each server in the format Claude Code and
//! VS Code share, plus odev's own `access` (`read` or `write`): what the server may do.
//! odev hands them to whichever agent CLI runs in that folder or under it.
//!
//! Never a repository's own `.mcp.json`: what the agent may start or reach is the
//! developer's choice, not that of a repository someone else wrote.

use crate::audit;
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn servers_file() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_default()
        .join(".config")
        .join("odev")
        .join("ai-mcp.json")
}

/// Close to the other users of the computer a file written before Odesk did so by itself.
pub fn protect_file() {
    use std::os::unix::fs::PermissionsExt;
    let file = servers_file();
    if fs::metadata(&file).is_ok_and(|m| m.permissions().mode() & 0o077 != 0) {
        let _ = fs::set_permissions(&file, fs::Permissions::from_mode(0o600));
    }
}

/// Check the shape odev reads: an object whose `mcpServers` maps a name to a server
/// having a `command` (started locally) or a `url` (reached over HTTP).
fn validate(config: &Value) -> Result<(), String> {
    let servers = config
        .get("mcpServers")
        .and_then(Value::as_object)
        .ok_or("\"mcpServers\" must be an object")?;
    for (name, server) in servers {
        if name.trim().is_empty() {
            return Err("A server has no name".into());
        }
        let has = |key: &str| {
            server
                .get(key)
                .and_then(Value::as_str)
                .is_some_and(|v| !v.trim().is_empty())
        };
        if !has("command") && !has("url") {
            return Err(format!(
                "The server \"{name}\" has neither a command nor a URL"
            ));
        }
        if !matches!(
            server.get("access").map(Value::as_str),
            None | Some(Some("read" | "write"))
        ) {
            return Err(format!("Unknown access for the server \"{name}\""));
        }
    }
    Ok(())
}

fn read_all(file: &Path) -> Result<Map<String, Value>, String> {
    if !file.exists() {
        return Ok(Map::new());
    }
    let text =
        fs::read_to_string(file).map_err(|e| format!("Could not read {}: {e}", file.display()))?;
    match serde_json::from_str(&text) {
        Ok(Value::Object(all)) => Ok(all),
        Ok(_) => Err(format!("{} does not list folders", file.display())),
        Err(e) => Err(format!("{} is not valid JSON: {e}", file.display())),
    }
}

fn read_in(file: &Path, dir: &str) -> Result<Value, String> {
    Ok(read_all(file)?
        .remove(dir)
        .unwrap_or_else(|| json!({ "mcpServers": {} })))
}

fn save_in(file: &Path, dir: &str, config: Value) -> Result<(), String> {
    validate(&config)?;
    let mut all = read_all(file)?;
    if config["mcpServers"]
        .as_object()
        .is_some_and(|s| s.is_empty())
    {
        if all.remove(dir).is_none() {
            return Ok(());
        }
    } else {
        all.insert(dir.to_string(), config);
    }
    let text = serde_json::to_string_pretty(&Value::Object(all)).map_err(|e| e.to_string())? + "\n";
    // The servers' keys are in it.
    crate::config::write_private(file, &text)
}

/// The servers configured for `dir` itself (not those it inherits from a parent folder).
#[tauri::command]
pub fn read_project_mcp(dir: String) -> Result<Value, String> {
    read_in(&servers_file(), dir.trim_end_matches('/'))
}

/// A server `dir` gets from a folder above it: nothing of its address nor its key.
#[derive(Serialize, Debug, PartialEq)]
pub struct Inherited {
    name: String,
    /// The folder it is set in.
    from: String,
    /// `read` or `write`; none in a server older than this choice.
    access: Option<String>,
}

/// As odev merges them: on a name two folders have, the deeper one's.
fn inherited_in(file: &Path, dir: &str) -> Result<Vec<Inherited>, String> {
    let mut parents: Vec<(String, Value)> = read_all(file)?
        .into_iter()
        .filter(|(parent, _)| {
            let parent = parent.trim_end_matches('/');
            dir.strip_prefix(parent)
                .is_some_and(|rest| rest.starts_with('/'))
        })
        .collect();
    parents.sort_by_key(|(parent, _)| parent.len());
    let mut found = BTreeMap::new();
    for (from, config) in parents {
        for (name, server) in config["mcpServers"].as_object().into_iter().flatten() {
            let access = server["access"].as_str().map(str::to_string);
            found.insert(name.clone(), (from.clone(), access));
        }
    }
    let list = found.into_iter();
    Ok(list
        .map(|(name, (from, access))| Inherited { name, from, access })
        .collect())
}

/// The servers `dir` gets from the folders above it.
#[tauri::command]
pub fn inherited_mcp(dir: String) -> Result<Vec<Inherited>, String> {
    inherited_in(&servers_file(), dir.trim_end_matches('/'))
}

/// Set the servers of `dir`; an empty list removes the folder from the file.
#[tauri::command]
pub fn save_project_mcp(dir: String, config: Value) -> Result<(), String> {
    let access: Map<String, Value> = config["mcpServers"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, server)| (name.clone(), server["access"].clone()))
        .collect();
    let dir = dir.trim_end_matches('/');
    let before = read_in(&servers_file(), dir)?;
    if before == config {
        return Ok(());
    }
    save_in(&servers_file(), dir, config)?;
    audit::record("mcp.servers", json!({"dir": dir, "access": access}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_local_and_remote_servers() {
        let config = json!({ "mcpServers": {
            "odoo": { "command": "uvx", "args": ["odoo-mcp"] },
            "docs": { "type": "http", "url": "https://example.com/mcp", "access": "read" },
        }});
        assert!(validate(&config).is_ok());
    }

    #[test]
    fn refuses_a_server_without_command_or_url() {
        assert!(validate(&json!({ "mcpServers": { "x": { "args": [] } } })).is_err());
        for access in [json!("all"), json!(true)] {
            let server = json!({ "url": "https://x", "access": access });
            assert!(validate(&json!({ "mcpServers": { "x": server } })).is_err());
        }
        assert!(validate(&json!({ "servers": {} })).is_err());
    }

    #[test]
    fn keeps_each_folder_apart() {
        let dir = std::env::temp_dir().join(format!("odev-desk-mcp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let file = dir.join("ai-mcp.json");
        assert_eq!(read_in(&file, "/a").unwrap(), json!({ "mcpServers": {} }));
        save_in(&file, "/a", json!({ "mcpServers": {} })).unwrap();
        assert!(!file.exists());
        let a = json!({ "mcpServers": { "a": { "command": "a-mcp" } } });
        let b = json!({ "mcpServers": { "b": { "url": "https://b" } } });
        save_in(&file, "/a", a.clone()).unwrap();
        save_in(&file, "/b", b.clone()).unwrap();
        assert_eq!(read_in(&file, "/a").unwrap(), a);
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        save_in(&file, "/a", json!({ "mcpServers": {} })).unwrap();
        assert_eq!(read_in(&file, "/a").unwrap(), json!({ "mcpServers": {} }));
        assert_eq!(read_in(&file, "/b").unwrap(), b);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn inherits_from_the_folders_above_only() {
        let dir = std::env::temp_dir().join(format!("odev-desk-mcp-up-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("ai-mcp.json");
        let server = |access: &str| json!({ "url": "https://x", "access": access });
        let all = json!({
            "/a/b": { "mcpServers": { "odoo": server("write") } },
            "/a": { "mcpServers": { "odoo": server("read"), "old": { "url": "https://o" } } },
            "/a/b/c": { "mcpServers": { "own": server("read") } },
            "/a/b/c-other": { "mcpServers": { "other": server("read") } },
        });
        fs::write(&file, all.to_string()).unwrap();
        let of = |name: &str, from: &str, access: Option<&str>| Inherited {
            name: name.into(),
            from: from.into(),
            access: access.map(str::to_string),
        };
        assert_eq!(
            inherited_in(&file, "/a/b/c").unwrap(),
            [of("odoo", "/a/b", Some("write")), of("old", "/a", None)]
        );
        assert!(inherited_in(&file, "/a").unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
