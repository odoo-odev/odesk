//! What the installed odev AI plugin can do, read from its source, and the Claude settings
//! file it passes to Claude (`odev ai --settings`, `ai.claude_settings` in odev's config): the
//! way to use another inference server, such as Odoo's own.
//!
//! Odesk never reads the file's token: only the server's address, to show which one is used.

use crate::audit;
use crate::config::{cfg_get, home, set_odev_cfg};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The plugin file that declares the options of `odev ai`.
const OPTIONS_FILE: &str = ".config/odev/plugins/odev_plugin_ai/common/mixins.py";
/// The plugin file where each agent names the JSON lines it speaks with `--structured`.
const HANDLERS_FILE: &str = ".config/odev/plugins/odev_plugin_ai/common/handlers/base.py";
const SECTION: &str = "ai";
const SETTINGS_KEY: &str = "claude_settings";

#[derive(Serialize, Default, Debug, PartialEq)]
pub struct AiOptions {
    /// `--structured`: Claude talks in JSON lines, what the chat view needs.
    structured: bool,
    /// `--settings`: a Claude settings file, e.g. another inference server.
    settings: bool,
    /// `--structured` for the other agents too (Antigravity, Copilot, OpenCode).
    structured_agents: bool,
    /// With `--structured`, the prompt odev composed comes first as an `odev_prompt` line: an
    /// analysis or a scaffold can then be shown as a chat.
    structured_prompt: bool,
}

fn options_in(src: &str, handlers: &str) -> AiOptions {
    let structured = src.contains("\"--structured\"");
    AiOptions {
        structured,
        settings: src.contains("\"--settings\""),
        structured_agents: structured && handlers.contains("structured_protocol"),
        structured_prompt: structured && src.contains("\"odev_prompt\""),
    }
}

/// The options of the installed plugin; none when it cannot be read.
#[tauri::command]
pub fn ai_options() -> AiOptions {
    let read = |file: &str| std::fs::read_to_string(home().join(file)).unwrap_or_default();
    options_in(&read(OPTIONS_FILE), &read(HANDLERS_FILE))
}

#[derive(Serialize, Default)]
pub struct ClaudeSettings {
    /// The file odev passes to Claude, "" when none.
    pub(crate) path: String,
    /// The host of its `env.ANTHROPIC_BASE_URL`, when it names one.
    server: Option<String>,
}

/// The host an `ANTHROPIC_BASE_URL` points at, without scheme, path or credentials.
fn server_of(settings: &Value) -> Option<String> {
    let url = settings["env"]["ANTHROPIC_BASE_URL"].as_str()?.trim();
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    (!host.is_empty()).then(|| host.to_string())
}

/// Maximum size of a Claude settings JSON file we will read into memory (1 MiB).
const MAX_SETTINGS_BYTES: u64 = 1 << 20;

/// A settings file Odesk accepts: an existing JSON object, outside Odesk's own folder. The error
/// is a code the page words (`desk`, `unreadable`, `invalid`).
fn checked(path: &Path) -> Result<Value, String> {
    if crate::workdir::is_desk_config_path(&path.to_string_lossy()) {
        return Err("desk".into());
    }
    let meta = std::fs::metadata(path).map_err(|_| "unreadable".to_string())?;
    if !meta.is_file() || meta.len() > MAX_SETTINGS_BYTES {
        return Err("invalid".into());
    }
    let text = std::fs::read_to_string(path).map_err(|_| "unreadable".to_string())?;
    serde_json::from_str::<Value>(&text)
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| "invalid".into())
}

fn expand(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => home().join(rest),
        None => PathBuf::from(path),
    }
}

#[tauri::command]
pub fn claude_settings_get() -> ClaudeSettings {
    let path = cfg_get(SECTION, SETTINGS_KEY)
        .unwrap_or_default()
        .trim()
        .to_string();
    let server = (!path.is_empty())
        .then(|| checked(&expand(&path)).ok())
        .flatten()
        .and_then(|v| server_of(&v));
    ClaudeSettings { path, server }
}

/// Set the file (or clear it with ""), journaled: it decides where the conversations go. Errors
/// are codes, as [`checked`]'s, or `relative`.
#[tauri::command]
pub fn claude_settings_set(path: String) -> Result<ClaudeSettings, String> {
    let before = claude_settings_get();
    let path = path.trim();
    let stored = if path.is_empty() {
        String::new()
    } else {
        let full = expand(path);
        if !full.is_absolute() {
            return Err("relative".into());
        }
        checked(&full)?;
        full.to_string_lossy().into_owned()
    };
    set_odev_cfg(SECTION.into(), SETTINGS_KEY.into(), stored.clone())?;
    let after = claude_settings_get();
    audit::record(
        "ai.claude_settings",
        json!({"path": stored, "server": after.server, "before": before.path}),
    );
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_read_from_the_plugin_source() {
        let src = r#"aliases=["--structured"], ... aliases=["--settings"], STRUCTURED_PROMPT_TYPE = "odev_prompt""#;
        let all = AiOptions {
            structured: true,
            settings: true,
            structured_agents: true,
            structured_prompt: true,
        };
        assert_eq!(
            options_in(src, "structured_protocol: str | None = None"),
            all
        );
        assert!(!options_in(src, "").structured_agents);
        assert!(!options_in(r#"aliases=["--structured"]"#, "").structured_prompt);
        assert_eq!(
            options_in("--structured-ish", "structured_protocol"),
            AiOptions::default()
        );
    }

    #[test]
    fn the_server_is_the_host_of_the_base_url() {
        let server = |url: &str| server_of(&json!({"env": {"ANTHROPIC_BASE_URL": url}}));
        assert_eq!(
            server("https://llm.odoo.com").as_deref(),
            Some("llm.odoo.com")
        );
        assert_eq!(
            server("https://user:pw@llm.odoo.com:8443/v1?x=1").as_deref(),
            Some("llm.odoo.com:8443")
        );
        assert_eq!(server(""), None);
        assert_eq!(server_of(&json!({"env": {}})), None);
    }

    #[test]
    fn only_a_json_object_is_accepted() {
        let dir =
            std::env::temp_dir().join(format!("odesk-claude-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, text: &str| {
            let p = dir.join(name);
            std::fs::write(&p, text).unwrap();
            p
        };
        assert!(checked(&file("ok.json", r#"{"env": {}}"#)).is_ok());
        assert!(checked(&file("list.json", "[]")).is_err());
        assert!(checked(&file("bad.json", "nope")).is_err());
        assert!(checked(&dir.join("missing.json")).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
