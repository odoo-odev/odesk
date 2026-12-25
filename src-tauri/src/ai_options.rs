//! What the installed odev AI plugin can do, read from its source, and the Claude settings
//! files it can pass to Claude (`odev ai --settings`; `ai.claude_settings` in odev's config is the
//! default one): the way to use another inference server, such as Odoo's own. Those offered are
//! `~/.claude/settings-<name>.json`, where a file the user adds is copied.
//!
//! The page never gets the files' tokens: only the servers' names, addresses and models.

use crate::audit;
use crate::config::{cfg_get, home, set_odev_cfg, write_private};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The plugin file that declares the options of `odev ai`.
const OPTIONS_FILE: &str = ".config/odev/plugins/odev_plugin_ai/common/mixins.py";
/// The plugin file where each agent names the JSON lines it speaks with `--structured`.
const HANDLERS_FILE: &str = ".config/odev/plugins/odev_plugin_ai/common/handlers/base.py";
/// The plugin file that applies what each MCP server may do (its `access`).
const MCP_ACCESS_FILE: &str = ".config/odev/plugins/odev_plugin_ai/common/mcp_proxy.py";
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
    /// A connected tool can be read only: an older plugin would ignore the choice.
    mcp_access: bool,
    /// `--remote-control`: an agent started with its own remote control on, to follow the
    /// conversation from another device.
    remote_control: bool,
}

fn options_in(src: &str, handlers: &str) -> AiOptions {
    let structured = src.contains("\"--structured\"");
    AiOptions {
        structured,
        settings: src.contains("\"--settings\""),
        structured_agents: structured && handlers.contains("structured_protocol"),
        structured_prompt: structured && src.contains("\"odev_prompt\""),
        mcp_access: false,
        remote_control: src.contains("\"--remote-control\""),
    }
}

/// The options of the installed plugin; none when it cannot be read.
#[tauri::command]
pub fn ai_options() -> AiOptions {
    let read = |file: &str| std::fs::read_to_string(home().join(file)).unwrap_or_default();
    AiOptions {
        mcp_access: home().join(MCP_ACCESS_FILE).is_file(),
        ..options_in(&read(OPTIONS_FILE), &read(HANDLERS_FILE))
    }
}

/// Whether the installed plugin takes a Claude settings file.
pub(crate) fn takes_settings() -> bool {
    ai_options().settings
}

/// A server Claude can use instead of Anthropic's: a settings file, without its secrets.
#[derive(Serialize, Default, Debug, PartialEq)]
pub struct AiServer {
    path: String,
    /// `Odoo` for `settings-odoo.json`.
    name: String,
    /// The host of its `env.ANTHROPIC_BASE_URL`.
    server: Option<String>,
    /// The model it answers with, when it has only one.
    model: Option<String>,
    /// The one of new conversations (`ai.claude_settings`).
    default: bool,
    /// In `~/.claude`, where Odesk puts the ones it adds: can be removed from there.
    own: bool,
    /// The default one's file is gone or broken: odev could not start with it.
    missing: bool,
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

const PREFIX: &str = "settings-";

fn servers_dir() -> PathBuf {
    home().join(".claude")
}

/// The one model of a server: what every model Claude may ask for is mapped to.
fn model_of(settings: &Value) -> Option<String> {
    let env = settings["env"].as_object()?;
    let named = |key: &str| {
        env.get(key)
            .and_then(Value::as_str)
            .filter(|m| !m.is_empty())
    };
    let model = named("ANTHROPIC_MODEL")?;
    ["OPUS", "SONNET", "HAIKU"]
        .iter()
        .all(|family| named(&format!("ANTHROPIC_DEFAULT_{family}_MODEL")) == Some(model))
        .then(|| model.to_string())
}

/// `My team` for `settings-my-team.json`, and for any other file its name without extension.
fn name_of(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let words = stem.strip_prefix(PREFIX).unwrap_or(&stem).replace('-', " ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => stem.into_owned(),
    }
}

/// The file name of a server called `name`: letters and digits, the rest as single dashes.
fn file_name(name: &str) -> Option<String> {
    let lower = name.trim().to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let slug = words.join("-");
    (!slug.is_empty() && slug.chars().count() <= 40).then(|| format!("{PREFIX}{slug}.json"))
}

/// The name proposed for a server: `Odoo` for `llm.odoo.com`, the whole address without a domain.
fn suggested_name(server: &str) -> String {
    let host = server.split(':').next().unwrap_or(server);
    let labels: Vec<&str> = host.split('.').collect();
    let numeric = host.chars().all(|c| c.is_ascii_digit() || c == '.');
    let word = match labels.len() {
        n if n >= 2 && !numeric => labels[n - 2],
        _ => host,
    };
    name_of(Path::new(&format!("{}.json", word.replace('.', "-"))))
}

fn describe(path: &Path, settings: &Value, default: bool, own: bool) -> AiServer {
    AiServer {
        path: path.to_string_lossy().into_owned(),
        name: name_of(path),
        server: server_of(settings),
        model: model_of(settings),
        default,
        own,
        missing: false,
    }
}

/// The servers of `dir`, by name, and the `default` file wherever it is, even unusable.
fn servers_in(dir: &Path, default: Option<&Path>) -> Vec<AiServer> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_own(dir, p))
        .collect();
    paths.sort();
    let mut out: Vec<AiServer> = paths
        .iter()
        .filter_map(|p| Some((p, checked(p).ok()?)))
        .filter(|(_, settings)| server_of(settings).is_some())
        .map(|(p, settings)| describe(p, &settings, default == Some(p.as_path()), true))
        .collect();
    if let Some(path) = default.filter(|_| !out.iter().any(|s| s.default)) {
        let own = is_own(dir, path);
        out.push(match checked(path) {
            Ok(settings) => describe(path, &settings, true, own),
            Err(_) => AiServer {
                missing: true,
                ..describe(path, &Value::Null, true, false)
            },
        });
    }
    out
}

/// Whether `path` is a `settings-<name>.json` directly in `dir`.
fn is_own(dir: &Path, path: &Path) -> bool {
    path.parent() == Some(dir)
        && path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_prefix(PREFIX)?.strip_suffix(".json"))
            .is_some_and(|name| !name.is_empty())
}

fn default_file() -> Option<PathBuf> {
    let path = cfg_get(SECTION, SETTINGS_KEY)?;
    let path = path.trim();
    (!path.is_empty()).then(|| expand(path))
}

/// Where Odesk writes [`without_tools`].
const NO_TOOLS_FILE: &str = "claude-no-tools.json";

/// `settings` with no tool left to Claude, whatever else says it may use one, and no command run
/// by a hook of the folder it starts in: it can only answer.
fn without_tools(mut settings: Value) -> Value {
    settings["permissions"] = json!({"deny": ["*"]});
    settings["disableAllHooks"] = Value::Bool(true);
    settings
}

/// The Claude settings file of a question that needs no tool: the user's default server's (its
/// address and token are in it), without any tool.
pub(crate) fn no_tools_file() -> Result<PathBuf, String> {
    let settings = match default_file() {
        Some(path) => checked(&path).map_err(|_| {
            format!(
                "The file of Claude's server cannot be read: {}. Choose another server in Settings.",
                path.display()
            )
        })?,
        None => json!({}),
    };
    let text = serde_json::to_string_pretty(&without_tools(settings)).map_err(|e| e.to_string())?;
    let file = crate::config::desk_dir().join(NO_TOOLS_FILE);
    write_private(&file, &text)?;
    Ok(file)
}

/// The servers Claude can use besides Anthropic's.
#[tauri::command]
pub fn ai_servers() -> Vec<AiServer> {
    servers_in(&servers_dir(), default_file().as_deref())
}

/// The file of a server to add, checked: it must name its server (`no_server`).
fn checked_server(path: &str) -> Result<(PathBuf, Value, String), String> {
    let path = expand(path.trim());
    if !path.is_absolute() {
        return Err("invalid".into());
    }
    let settings = checked(&path)?;
    let server = server_of(&settings).ok_or("no_server")?;
    Ok((path, settings, server))
}

/// The server of a file the user picked, with the name to propose for it.
#[tauri::command]
pub fn ai_server_check(path: String) -> Result<AiServer, String> {
    let (path, settings, server) = checked_server(&path)?;
    Ok(AiServer {
        name: suggested_name(&server),
        ..describe(&path, &settings, false, false)
    })
}

/// Copy `source` to `dir` as the server `name`, for the user's eyes only: it holds a token.
/// `exists` when the name is taken, unless `replace`.
fn add_to(dir: &Path, source: &str, name: &str, replace: bool) -> Result<AiServer, String> {
    let (source, settings, _) = checked_server(source)?;
    let target = dir.join(file_name(name).ok_or("name")?);
    let same = target.canonicalize().ok() == source.canonicalize().ok();
    if target.symlink_metadata().is_ok() && !same && !replace {
        return Err("exists".into());
    }
    if !same {
        let text = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())?;
        write_private(&target, &text)?;
    }
    Ok(describe(&target, &settings, false, true))
}

/// Add the server of a file the user picked, journaled: conversations can then be sent there.
#[tauri::command]
pub fn ai_server_add(path: String, name: String, replace: bool) -> Result<AiServer, String> {
    let added = add_to(&servers_dir(), &path, &name, replace)?;
    audit::record(
        "ai.server_add",
        json!({"path": added.path, "server": added.server}),
    );
    Ok(added)
}

/// Remove a server: its file when it is one of `~/.claude`, and the default when it was that one.
#[tauri::command]
pub fn ai_server_remove(path: String) -> Result<(), String> {
    let file = expand(path.trim());
    let was_default = default_file().as_deref() == Some(file.as_path());
    let own = is_own(&servers_dir(), &file);
    if !own && !was_default {
        return Err("invalid".into());
    }
    if own && file.symlink_metadata().is_ok() {
        std::fs::remove_file(&file).map_err(|e| e.to_string())?;
    }
    if was_default {
        set_odev_cfg(SECTION.into(), SETTINGS_KEY.into(), String::new())?;
    }
    audit::record("ai.server_remove", json!({"path": path}));
    Ok(())
}

/// Make `path` the server of new conversations (Anthropic's with ""), journaled: it decides
/// where they go, `odev ai` in a terminal included.
#[tauri::command]
pub fn ai_server_default(path: String) -> Result<(), String> {
    let before = default_file().map(|p| p.to_string_lossy().into_owned());
    let path = path.trim();
    let mut server = None;
    if !path.is_empty() {
        let (_, _, host) = checked_server(path)?;
        server = Some(host);
    }
    set_odev_cfg(SECTION.into(), SETTINGS_KEY.into(), path.into())?;
    audit::record(
        "ai.claude_settings",
        json!({"path": path, "server": server, "before": before}),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_read_from_the_plugin_source() {
        let src = r#"aliases=["--structured"], ... aliases=["--settings"], STRUCTURED_PROMPT_TYPE = "odev_prompt", aliases=["--remote-control"]"#;
        let all = AiOptions {
            structured: true,
            settings: true,
            structured_agents: true,
            structured_prompt: true,
            mcp_access: false,
            remote_control: true,
        };
        assert_eq!(
            options_in(src, "structured_protocol: str | None = None"),
            all
        );
        assert!(!options_in(src, "").structured_agents);
        assert!(!options_in(r#"aliases=["--structured"]"#, "").structured_prompt);
        assert!(!options_in(r#"aliases=["--structured"]"#, "").remote_control);
        assert_eq!(
            options_in("--structured-ish", "structured_protocol"),
            AiOptions::default()
        );
    }

    #[test]
    fn no_tool_is_left_whatever_the_server_file_allows() {
        let server = json!({
            "env": {"ANTHROPIC_BASE_URL": "https://llm.odoo.com"},
            "permissions": {"allow": ["Bash"], "defaultMode": "bypassPermissions"},
            "hooks": {"SessionStart": []},
        });
        let settings = without_tools(server);
        assert_eq!(settings["permissions"], json!({"deny": ["*"]}));
        assert_eq!(settings["disableAllHooks"], true);
        assert_eq!(server_of(&settings).as_deref(), Some("llm.odoo.com"));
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

    #[test]
    fn the_model_is_told_when_the_server_has_only_one() {
        let env = |opus: &str| {
            json!({"env": {"ANTHROPIC_MODEL": "m", "ANTHROPIC_DEFAULT_OPUS_MODEL": opus,
                "ANTHROPIC_DEFAULT_SONNET_MODEL": "m", "ANTHROPIC_DEFAULT_HAIKU_MODEL": "m"}})
        };
        assert_eq!(model_of(&env("m")).as_deref(), Some("m"));
        assert_eq!(model_of(&env("big")), None);
        assert_eq!(model_of(&json!({"env": {"ANTHROPIC_MODEL": "m"}})), None);
    }

    #[test]
    fn names_and_files_match() {
        assert_eq!(
            file_name(" My team! ").as_deref(),
            Some("settings-my-team.json")
        );
        assert_eq!(file_name("../../x").as_deref(), Some("settings-x.json"));
        assert_eq!(file_name("…"), None);
        assert_eq!(name_of(Path::new("/a/settings-my-team.json")), "My team");
        assert_eq!(suggested_name("llm.odoo.com:8443"), "Odoo");
        assert_eq!(suggested_name("localhost:1234"), "Localhost");
        assert_eq!(suggested_name("10.0.0.1"), "10 0 0 1");
    }

    #[test]
    fn servers_are_added_listed_and_kept_private() {
        let root = std::env::temp_dir().join(format!("odesk-ai-servers-{}", std::process::id()));
        let dir = root.join("claude");
        std::fs::create_dir_all(&dir).unwrap();
        let picked = root.join("download.json");
        let settings = r#"{"env": {"ANTHROPIC_BASE_URL": "https://llm.odoo.com", "ANTHROPIC_AUTH_TOKEN": "s3cret"}}"#;
        std::fs::write(&picked, settings).unwrap();
        std::fs::write(dir.join("settings.json"), settings).unwrap();
        std::fs::write(dir.join("settings-hooks.json"), "{}").unwrap();
        let source = picked.to_string_lossy();

        let added = add_to(&dir, &source, "Odoo", false).unwrap();
        assert_eq!(add_to(&dir, &source, "odoo", false), Err("exists".into()));
        assert!(add_to(&dir, &source, "odoo", true).is_ok());
        assert_eq!(add_to(&dir, &added.path, "Odoo", false).unwrap(), added);

        // Neither Claude's own settings nor a file without a server.
        let listed = servers_in(&dir, None);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "Odoo");
        assert!(!serde_json::to_string(&listed).unwrap().contains("s3cret"));

        // A default file elsewhere is listed too, and said to be missing once gone.
        let elsewhere = servers_in(&dir, Some(&picked));
        assert!(elsewhere[1].default && !elsewhere[1].own && !elsewhere[1].missing);
        assert!(servers_in(&dir, Some(&root.join("gone.json")))[1].missing);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&added.path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
