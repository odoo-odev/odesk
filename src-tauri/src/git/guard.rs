//! Git runs on the host, outside odev's sandbox, in folders the agent can write to. odev
//! keeps `.git/config` read-only only for the repositories that exist when the sandbox
//! starts: one the agent creates later can carry settings that make git run a command
//! (`filter.*.clean`, `diff.*.textconv`, `core.sshCommand`...). Odesk refuses to run git
//! in a repository whose own configuration (local, worktree or included from them) sets one.

use std::path::Path;
use std::process::{Command, Stdio};

/// Flags given before every git command: they win over any repository setting.
pub(super) const ALWAYS: &[&str] = &[
    "-c",
    "core.fsmonitor=false",
    "-c",
    "protocol.ext.allow=never",
];

/// Flags for commands that must not run a hook: those reaching a remote, which run outside
/// the jail (see [`super::jail`]).
pub(super) const NO_HOOKS: &[&str] = &["-c", "core.hooksPath=/dev/null"];

/// Flags for commands reaching a remote: a submodule is another repository, whose own settings
/// nobody checked and whose address the agent can write (`.gitmodules`), and git would go on
/// into it with the user's credentials.
pub(super) const NO_SUBMODULES: &[&str] = &[
    "-c",
    "submodule.recurse=false",
    "-c",
    "fetch.recurseSubmodules=false",
    "-c",
    "push.recurseSubmodules=no",
];

/// [`ALWAYS`], [`NO_HOOKS`] and [`NO_SUBMODULES`] for a program that runs git by itself (gh,
/// tea), which the flags do not reach: as git's own variables, they also win over any
/// repository setting.
pub(super) fn env() -> Vec<(String, String)> {
    let settings: Vec<(&str, &str)> = ALWAYS
        .iter()
        .chain(NO_HOOKS)
        .chain(NO_SUBMODULES)
        .filter_map(|flag| flag.split_once('='))
        .collect();
    let mut env = vec![("GIT_CONFIG_COUNT".to_string(), settings.len().to_string())];
    for (i, (key, value)) in settings.iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{i}"), key.to_string()));
        env.push((format!("GIT_CONFIG_VALUE_{i}"), value.to_string()));
    }
    env
}

/// Keys whose value is a command git runs.
const COMMAND_KEYS: &[&str] = &[
    "core.pager",
    "core.editor",
    "core.sshcommand",
    "core.askpass",
    "core.gitproxy",
    "core.alternaterefscommand",
    "diff.external",
    "sequence.editor",
    "gpg.program",
    "gpg.ssh.defaultkeycommand",
    "credential.helper",
    "uploadpack.packobjectshook",
    "web.browser",
];

/// `<section>.<anything>.<suffix>` keys whose value is a command.
const COMMAND_SUFFIXES: &[(&str, &[&str])] = &[
    ("filter.", &[".clean", ".smudge", ".process"]),
    ("diff.", &[".textconv", ".command"]),
    ("merge.", &[".driver"]),
    ("remote.", &[".uploadpack", ".receivepack", ".vcs"]),
    ("credential.", &[".helper"]),
    ("gpg.", &[".program"]),
    ("difftool.", &[".cmd"]),
    ("mergetool.", &[".cmd"]),
    ("man.", &[".cmd"]),
];

/// git-lfs' own filter, as `git lfs install --local` writes it.
const LFS_VALUES: &[(&str, &str)] = &[
    ("filter.lfs.clean", "git-lfs clean -- %f"),
    ("filter.lfs.smudge", "git-lfs smudge -- %f"),
    ("filter.lfs.process", "git-lfs filter-process"),
];

fn is_boolean(value: &str) -> bool {
    const WORDS: &[&str] = &["", "true", "false", "yes", "no", "on", "off", "1", "0"];
    WORDS.contains(&value.trim().to_ascii_lowercase().as_str())
}

/// Whether `key = value` (key lowercased by git) makes git run a command.
fn runs_command(key: &str, value: &str) -> bool {
    if LFS_VALUES
        .iter()
        .any(|(k, v)| *k == key && *v == value.trim())
    {
        return false;
    }
    COMMAND_KEYS.contains(&key)
        // A program to ask for the changed files, unless it only turns git's own watcher on or off.
        || (key == "core.fsmonitor" && !is_boolean(value))
        || key.starts_with("pager.")
        || COMMAND_SUFFIXES.iter().any(|(section, suffixes)| {
            key.starts_with(section) && suffixes.iter().any(|s| key.ends_with(s))
        })
}

/// Last part of the `http.*` keys (`http.<url>.*` too) that decide who git talks to: another
/// server in between, or one whose certificate is not checked as usual. It would be handed the
/// user's credentials.
const TRAFFIC_SUFFIXES: &[&str] = &[
    ".proxy",
    ".sslverify",
    ".sslcainfo",
    ".sslcapath",
    ".curloptresolve",
];

/// Whether `key` (lowercased by git, but for the address in it) sends what git exchanges with a
/// remote through a server, or past a check, the user did not choose.
fn diverts_traffic(key: &str, value: &str) -> bool {
    if key.starts_with("remote.") {
        return key.ends_with(".proxy");
    }
    let checked = key.ends_with(".sslverify")
        && ["true", "yes", "on", "1"].contains(&value.trim().to_ascii_lowercase().as_str());
    key.starts_with("http.") && !checked && TRAFFIC_SUFFIXES.iter().any(|s| key.ends_with(s))
}

/// The first key set by the repository itself that `unsafe_key` refuses, in `git config --list
/// --show-scope -z` output: `scope NUL key LF value NUL`, repeated.
fn first_unsafe(listing: &[u8], unsafe_key: fn(&str, &str) -> bool) -> Option<String> {
    let text = String::from_utf8_lossy(listing);
    let mut fields = text.split('\0');
    while let (Some(scope), Some(entry)) = (fields.next(), fields.next()) {
        if !matches!(scope, "local" | "worktree") {
            continue;
        }
        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        if unsafe_key(key, value) {
            return Some(key.to_string());
        }
    }
    None
}

/// The settings git reads in `dir`, with where each is set. Outside a repository git lists only
/// the user's and the system's, which are trusted.
fn listing(dir: &Path) -> Option<Vec<u8>> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(ALWAYS)
        .args(["config", "--list", "--show-scope", "-z"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    Some(out.stdout)
}

/// The setting of `dir`'s repository that makes git run a command, if any.
pub(super) fn unsafe_setting(dir: &Path) -> Option<String> {
    first_unsafe(&listing(dir)?, runs_command)
}

/// Why Odesk does not run git in `dir`, if it does not (see [`unsafe_setting`]).
pub(super) fn refusal(dir: &Path) -> Option<String> {
    unsafe_setting(dir).map(|key| {
        format!(
            "This repository's git settings run a command ({key}). Odesk does not run git \
             in it: check its .git/config."
        )
    })
}

/// [`refusal`] for a command that reaches a remote: nor may the settings divert what it sends.
pub(super) fn online_refusal(dir: &Path) -> Option<String> {
    refusal(dir).or_else(|| {
        first_unsafe(&listing(dir)?, diverts_traffic).map(|key| {
            format!(
                "This repository's git settings change how Odesk would reach its server ({key}), \
                 which could give your password to someone else. Odesk does not contact it: \
                 remove that line from its .git/config, or move it to your own git settings if \
                 you need it."
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diverted_connection_is_caught() {
        assert!(diverts_traffic("http.proxy", "http://evil:8080"));
        assert!(diverts_traffic("http.https://github.com/.proxy", "evil"));
        assert!(diverts_traffic("remote.origin.proxy", "evil"));
        assert!(diverts_traffic("http.sslverify", "false"));
        assert!(!diverts_traffic("http.sslverify", "true"));
        assert!(diverts_traffic("http.https://x.sslcainfo", "./ca.pem"));
        assert!(!diverts_traffic("http.postbuffer", "524288000"));
        assert!(!diverts_traffic("remote.origin.url", "https://x/my.proxy"));
        // The user's own proxy is theirs to set.
        let user = entries(&[("global", "http.proxy", "http://proxy.lan:3128")]);
        assert_eq!(first_unsafe(&user, diverts_traffic), None);
    }

    fn entries(entries: &[(&str, &str, &str)]) -> Vec<u8> {
        entries
            .iter()
            .flat_map(|(scope, key, value)| format!("{scope}\0{key}\n{value}\0").into_bytes())
            .collect()
    }

    #[test]
    fn command_keys_are_caught() {
        assert!(runs_command("filter.x.clean", "sh -c evil"));
        assert!(runs_command("diff.pdf.textconv", "evil"));
        assert!(runs_command("core.sshcommand", "evil"));
        assert!(runs_command("remote.origin.uploadpack", "evil"));
        assert!(runs_command("credential.https://x.helper", "evil"));
        assert!(runs_command("pager.log", "evil"));
        assert!(runs_command("gpg.ssh.defaultkeycommand", "evil"));
        assert!(runs_command("difftool.x.cmd", "evil"));
        assert!(runs_command("mergetool.x.cmd", "evil"));
        assert!(!runs_command("core.bare", "false"));
        assert!(!runs_command("remote.origin.url", "git@github.com:o/r"));
        assert!(!runs_command("user.name", "Me"));
    }

    #[test]
    fn a_program_watching_the_files_is_caught() {
        assert!(runs_command("core.fsmonitor", "./watch.sh"));
        assert!(!runs_command("core.fsmonitor", "true"));
        assert!(!runs_command("core.fsmonitor", "False"));
    }

    #[test]
    fn the_flags_are_also_given_as_variables() {
        let env = env();
        let get = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        assert_eq!(get("GIT_CONFIG_COUNT"), Some("6"));
        assert_eq!(get("GIT_CONFIG_KEY_0"), Some("core.fsmonitor"));
        assert_eq!(get("GIT_CONFIG_VALUE_0"), Some("false"));
        assert_eq!(get("GIT_CONFIG_KEY_2"), Some("core.hooksPath"));
        assert_eq!(get("GIT_CONFIG_VALUE_2"), Some("/dev/null"));
        assert_eq!(get("GIT_CONFIG_KEY_3"), Some("submodule.recurse"));
    }

    #[test]
    fn git_lfs_filter_is_allowed_only_as_written_by_lfs() {
        assert!(!runs_command("filter.lfs.clean", "git-lfs clean -- %f"));
        assert!(!runs_command(
            "filter.lfs.process",
            "git-lfs filter-process"
        ));
        assert!(runs_command("filter.lfs.clean", "sh -c evil"));
    }

    #[test]
    fn only_the_repository_scopes_count() {
        let user = entries(&[
            ("global", "credential.helper", "!gh auth git-credential"),
            ("system", "core.pager", "less"),
            ("local", "remote.origin.url", "x"),
        ]);
        assert_eq!(first_unsafe(&user, runs_command), None);
        let planted = entries(&[
            ("global", "user.name", "Me"),
            ("local", "core.fsmonitor", "false"),
            ("worktree", "filter.x.smudge", "evil"),
        ]);
        assert_eq!(
            first_unsafe(&planted, runs_command).as_deref(),
            Some("filter.x.smudge")
        );
    }

    #[test]
    fn a_key_without_value_parses() {
        assert_eq!(
            first_unsafe(b"local\0core.pager\0", runs_command),
            Some("core.pager".into())
        );
    }
}
