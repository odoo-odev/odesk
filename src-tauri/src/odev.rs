//! What the app asks odev itself: the plugins it loads, and a commit message written
//! by `odev ai --headless`.

use crate::system::{run_in, run_with, Out};
use serde::Serialize;
use std::path::Path;
use std::time::Duration;

const PLUGINS_TIMEOUT: Duration = Duration::from_secs(15);
const AI_TIMEOUT: Duration = Duration::from_secs(240);
/// Bytes of raw AI output sent back with a suggestion.
const OUTPUT_CAP: usize = 100 * 1024;

// ---------------------------------------------------------------- plugins

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct OdevPlugin {
    /// GitHub repository, e.g. `odoo-odev/odev-plugin-ai`.
    name: String,
    version: Option<String>,
    /// Branch it is checked out on.
    branch: Option<String>,
}

impl OdevPlugin {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }
}

/// Plugins odev reports as loaded. odev is the reference: plugins linked by hand into
/// ~/.config/odev/plugins (a development setup) are loaded while `[plugins] enabled`
/// stays empty. `None` when odev could not answer.
pub(crate) fn probe_plugins() -> Option<String> {
    let out = run_with(
        "ODEV_NON_INTERACTIVE=1 odev version --show-plugins",
        PLUGINS_TIMEOUT,
    );
    out.ok().then_some(out.text)
}

/// Plugin lines of `odev version --show-plugins`:
/// `    • 'odoo-odev/odev-plugin-ai' version 1.3.0 (fix/sandbox)`.
pub(crate) fn parse_plugins(text: &str) -> Vec<OdevPlugin> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix('•'))
        .filter_map(|l| {
            let rest = l.trim().strip_prefix('\'')?;
            let (name, rest) = rest.split_once('\'')?;
            let rest = rest.trim();
            let (version, rest) = match rest.strip_prefix("version") {
                Some(r) => {
                    let r = r.trim_start();
                    let end = r.find(char::is_whitespace).unwrap_or(r.len());
                    (Some(r[..end].to_string()), r[end..].trim())
                }
                None => (None, rest),
            };
            let branch = rest
                .strip_prefix('(')
                .and_then(|r| r.strip_suffix(')'))
                .map(str::trim)
                .filter(|b| !b.is_empty())
                .map(str::to_string);
            Some(OdevPlugin {
                name: name.trim().to_string(),
                version: version.filter(|v| !v.is_empty()),
                branch,
            })
        })
        .filter(|p| !p.name.is_empty())
        .collect()
}

// ---------------------------------------------------------------- commit message

#[derive(Serialize, Debug)]
pub struct CommitSuggestion {
    /// The commit message, cleaned of odev's output.
    message: String,
    /// Full output, without ANSI escapes, capped to 100 KB.
    output: String,
    /// Shell command that was run.
    command: String,
}

const COMMIT_PROMPT: &str = "Use the odoo_commit_message_guidelines skill. Read the staged changes with `git diff --cached` (and `git diff --cached --stat`) and write the commit message for them, following the skill and the style of `git log -10 --oneline` in this repository. Reply with the commit message only: no preamble, no code fence, no explanation.";
const GENERIC_COMMIT_PROMPT: &str = "Read the staged changes with `git diff --cached` (and `git diff --cached --stat`) and write a clear, concise commit message following the Conventional Commits style (or the style of `git log -10 --oneline` in this repository). Reply with the commit message only: no preamble, no code fence, no explanation.";

/// `s` as one single-quoted shell word.
pub(crate) fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

pub(crate) fn commit_prompt_for(profile: Option<&crate::profiles::Profile>) -> &str {
    if let Some(custom) = profile.and_then(|p| p.commit_prompt.as_deref()) {
        return custom;
    }
    if profile.is_some_and(|p| !p.odoo_features) {
        return GENERIC_COMMIT_PROMPT;
    }
    COMMIT_PROMPT
}

pub(crate) fn commit_command_with(prompt: &str) -> String {
    format!(
        "ODEV_NON_INTERACTIVE=1 odev ai --headless {}",
        shell_quote(prompt)
    )
}

#[cfg(test)]
pub(crate) fn commit_command() -> String {
    commit_command_with(COMMIT_PROMPT)
}

/// A line logged by odev: `[i] …`, `[!] …`, `[-] …`…
fn is_log_line(line: &str) -> bool {
    let t = line.trim_start();
    ["[i]", "[!]", "[*]", "[?]", "[#]", "[-]", "[~]"]
        .iter()
        .any(|p| t.starts_with(p))
}

/// A horizontal rule (rich's `console.rule`), possibly with a title in it.
fn is_rule(line: &str) -> bool {
    let t = line.trim();
    t.starts_with(['─', '━', '═']) || t.ends_with(['─', '━', '═'])
}

/// A line of the sandbox banner after its title rule.
fn is_banner_line(line: &str) -> bool {
    let t = line.trim();
    t.is_empty()
        || is_rule(t)
        || t.starts_with('•')
        || t.starts_with("WARNING:")
        || t.starts_with("NOTE:")
        || t.starts_with("The agent ")
        || t.starts_with("Do you want to proceed")
        // Section titles: `PRIMARY WORKSPACES (Read-Write Access):`, `DATABASE ACCESS:`…
        || (t.ends_with(':')
            && t.split('(').next().is_some_and(|head| {
                head.chars().any(char::is_alphabetic)
                    && !head.chars().any(char::is_lowercase)
            }))
}

/// The commit message in the output of `odev ai --headless`: ANSI escapes, odev's log
/// lines, the sandbox banner, blank edges and a wrapping code fence removed.
pub(crate) fn clean_commit_message(raw: &str) -> String {
    let text = crate::system::strip_ansi(raw);
    let mut lines: Vec<&str> = Vec::new();
    let mut in_banner = false;
    for line in text.lines() {
        if line.contains("AI SANDBOX SECURITY WARNING") {
            in_banner = true;
            continue;
        }
        if in_banner {
            if is_banner_line(line) {
                continue;
            }
            in_banner = false;
        }
        if is_log_line(line) {
            continue;
        }
        lines.push(line.trim_end());
    }
    while lines.first().is_some_and(|l| l.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    if lines.len() >= 2
        && lines[0].trim_start().starts_with("```")
        && lines[lines.len() - 1].trim() == "```"
    {
        lines.remove(0);
        lines.pop();
    }
    lines.join("\n").trim_matches('\n').to_string()
}

/// The agent's error when `message` is one (Claude Code prints these on stdout and exits 0).
fn agent_error(message: &str) -> Option<&str> {
    const MARKERS: [&str; 8] = [
        "hit your",
        "usage limit",
        "rate limit",
        "api error",
        "invalid api key",
        "please run /login",
        "credit balance is too low",
        "not logged in",
    ];
    let first = message.lines().next()?.trim();
    let lower = first.to_lowercase();
    // A commit message starts with its [TAG]; the agent's errors are a short plain sentence.
    let short = !first.starts_with('[') && message.lines().count() <= 3;
    (short && MARKERS.iter().any(|m| lower.contains(m))).then_some(first)
}

/// The last `n` lines of `text`.
fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// The end of `text`, at most `cap` bytes, cut on a character boundary.
fn capped(text: &str, cap: usize) -> String {
    if text.len() <= cap {
        return text.to_string();
    }
    let mut start = text.len() - cap;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("… (output truncated)\n{}", &text[start..])
}

/// Ask `odev ai` for the message of the changes staged in the repository `root`.
pub(crate) fn suggest_commit(root: &Path) -> Result<CommitSuggestion, String> {
    let profiles = crate::profiles::load_profiles();
    let profile = crate::profiles::resolve_profile_in(&profiles, &root.to_string_lossy());
    let command = commit_command_with(commit_prompt_for(profile.as_ref()));
    let out: Out = run_in(&command, AI_TIMEOUT, Some(root));
    if out.code.is_none() && out.text.starts_with("timed out") {
        return Err(format!(
            "odev ai did not answer within {} s.",
            AI_TIMEOUT.as_secs()
        ));
    }
    let message = if out.ok() {
        clean_commit_message(&out.text)
    } else {
        String::new()
    };
    // The agent's own failures (usage limit, login…) end with code 0 too: never a message.
    if let Some(error) = agent_error(&message) {
        return Err(format!("odev ai could not write the message: {error}"));
    }
    if message.is_empty() {
        let last = tail(&out.text, 20);
        return Err(match (out.ok(), last.is_empty()) {
            (true, true) => "odev ai returned no commit message.".into(),
            (true, false) => format!("odev ai returned no commit message:\n{last}"),
            (false, true) => format!("odev ai failed (code {}).", out.code.unwrap_or(-1)),
            (false, false) => format!("odev ai failed:\n{last}"),
        });
    }
    Ok(CommitSuggestion {
        message,
        output: capped(&out.text, OUTPUT_CAP),
        command,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plugin_lines() {
        let out = "[i] odev version 4.32.0\n[i] Plugins:\n\
                   \x20   • 'odoo-odev/odev-plugin-ai' version 1.3.0 (fix/sandbox-ephemeral-home)\n\
                   \x20   • 'odoo-odev/odev-plugin-project' version 0.2.1 (main)\n\
                   \x20   • 'me/odev-plugin-x'\n\
                   \x20   • 'me/odev-plugin-y' version 2.0\n\
                   \x20   • not a plugin\n";
        assert_eq!(
            parse_plugins(out),
            vec![
                OdevPlugin {
                    name: "odoo-odev/odev-plugin-ai".into(),
                    version: Some("1.3.0".into()),
                    branch: Some("fix/sandbox-ephemeral-home".into()),
                },
                OdevPlugin {
                    name: "odoo-odev/odev-plugin-project".into(),
                    version: Some("0.2.1".into()),
                    branch: Some("main".into()),
                },
                OdevPlugin {
                    name: "me/odev-plugin-x".into(),
                    version: None,
                    branch: None,
                },
                OdevPlugin {
                    name: "me/odev-plugin-y".into(),
                    version: Some("2.0".into()),
                    branch: None,
                },
            ]
        );
        assert!(parse_plugins("").is_empty());
    }

    #[test]
    fn quotes_the_prompt() {
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        let cmd = commit_command();
        assert!(cmd.starts_with("ODEV_NON_INTERACTIVE=1 odev ai --headless 'Use the "));
        assert!(cmd.ends_with("no explanation.'"));
    }

    #[test]
    fn cleans_the_commit_message() {
        let raw = "\x1b[1;34m[i]\x1b[0m Checking for updates of odev\n\
                   [i] Using agent claude (model: auto)\n\
                   [!] Plugin odev-plugin-ai-scaffold is outdated\n\
                   \x1b[31m────────────── AI SANDBOX SECURITY WARNING ──────────────\x1b[0m\n\
                   \n\
                   WARNING: You are running an AI agent in a sandboxed environment.\n\
                   The agent can read/write files and access the database within this sandbox.\n\
                   NOTE: Network access is not restricted.\n\
                   \n\
                   PRIMARY WORKSPACES (Read-Write Access):\n\
                   \x20• ~/odoo/repositories/odoo-ps/psbe-cimedentaire\n\
                   \n\
                   DATABASE ACCESS:\n\
                   \x20• Isolating (Empty ephemeral cluster, no database copied)\n\
                   \n\
                   INFRASTRUCTURE & REFERENCE (System/Source/Config):\n\
                   \x20• ~/.claude (RW)\n\
                   \x20• /usr (RO)\n\
                   \n\
                   [*] Starting the ephemeral PostgreSQL cluster\n\
                   \n\
                   ```\n\
                   [FIX] cimedentaire_merge_branches: keep the analytic accounts\r\n\
                   \n\
                   The merge dropped the analytic distribution of the moved lines:\n\
                   - copy it on each line before reassigning the company\n\
                   ```\n\
                   \n\
                   [i] Stopping the ephemeral PostgreSQL cluster\n";
        assert_eq!(
            clean_commit_message(raw),
            "[FIX] cimedentaire_merge_branches: keep the analytic accounts\n\
             \n\
             The merge dropped the analytic distribution of the moved lines:\n\
             - copy it on each line before reassigning the company"
        );
        assert_eq!(clean_commit_message("[i] nothing\n\n"), "");
        assert_eq!(
            agent_error("You've hit your 5-hour limit · resets 7:30pm (UTC)"),
            Some("You've hit your 5-hour limit · resets 7:30pm (UTC)")
        );
        assert_eq!(agent_error("[FIX] web: handle the rate limit header"), None);
        assert_eq!(
            agent_error("[IMP] api: retry\n\nOn API errors.\nMore.\nMore."),
            None
        );
        assert_eq!(
            clean_commit_message("[IMP] web: faster\n\nBody: kept."),
            "[IMP] web: faster\n\nBody: kept."
        );
    }

    #[test]
    fn keeps_the_end_of_long_output() {
        assert_eq!(capped("abc", 10), "abc");
        let long = "é".repeat(10);
        let c = capped(&long, 5);
        assert!(c.starts_with("… (output truncated)\n"));
        assert!(c.ends_with("éé"));
        assert_eq!(tail("a\nb\nc", 2), "b\nc");
    }
}

// ---------------------------------------------------------------- task commands

#[derive(Serialize, Default)]
pub struct TaskCommands {
    /// The command analysing a pasted task: `analysis` (odev-plugin-ai's alias since
    /// November 2026), else `analyze` (the older scaffold plugin), `None` when neither.
    analyze: Option<&'static str>,
    /// Whether that command takes a Ps-Tools task id (`--task`, odev-plugin-ai-ps-tools):
    /// the analysis is then delivered to that task, and the session may write to it.
    analyze_task: bool,
    scaffold: bool,
}

/// Whether the installed odev has `analysis` (or `analyze`) / `scaffold` taking a pasted
/// task (`--paste`).
/// Read from odev's own command index (`~/.config/odev/odev-commands.json`) and the
/// source files it points at: the paste flag is not in the index.
#[tauri::command]
pub fn task_commands() -> TaskCommands {
    let index = dirs::home_dir()
        .unwrap_or_default()
        .join(".config/odev/odev-commands.json");
    let Some(commands) = std::fs::read_to_string(index)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("commands").cloned())
    else {
        return TaskCommands::default();
    };
    // Whether a source of `name` (or the shared module next to it) declares `flag`.
    let declares = |name: &str, flag: &str| {
        commands[name]["sources"].as_array().is_some_and(|sources| {
            sources.iter().any(|s| {
                let Some(path) = s["path"].as_str() else {
                    return false;
                };
                let path = Path::new(path);
                // The flag is declared in a shared module next to the command (common/paste.py).
                let root = path.parent().and_then(Path::parent);
                [
                    Some(path.to_path_buf()),
                    root.map(|r| r.join("common/paste.py")),
                ]
                .into_iter()
                .flatten()
                .any(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains(flag)))
            })
        })
    };
    let analyze = ["analysis", "analyze"]
        .into_iter()
        .find(|name| declares(name, "--paste"));
    TaskCommands {
        analyze,
        analyze_task: analyze.is_some_and(|name| declares(name, "\"--task\"")),
        scaffold: declares("scaffold", "--paste"),
    }
}
