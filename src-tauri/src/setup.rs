//! First-run setup: the ordered steps bringing a machine from nothing to odev with its
//! AI plugin, each with its state and the command doing it.
//!
//! Built from one pass of the system checks plus a read of `odev.cfg`.

use crate::config::{desk_dir, odev_cfg_path, parse_cfg};
use crate::odev::{parse_plugins, probe_plugins};
use crate::system::{combined_fix, probe_system, run_with, Item, Probed, ODEV_INSTALL};
use serde::Serialize;
use std::path::Path;
use std::time::Duration;

#[derive(Serialize, Debug)]
pub struct SetupStep {
    id: &'static str,
    label: &'static str,
    done: bool,
    detail: String,
    command: Option<String>,
    interactive: bool,
}

#[derive(Serialize, Debug)]
pub struct SetupPlan {
    needed: bool,
    steps: Vec<SetupStep>,
}

/// Checks fixed by installing distribution packages.
const PACKAGE_ITEMS: &[&str] = &[
    "git",
    "curl",
    "gitleaks",
    "python3",
    "venv",
    "virtualenv",
    "cc",
    "python_headers",
    "libpq",
    "libxml2",
    "libxslt",
    "ldap",
    "sasl",
    "libjpeg",
    "psql",
    "pg_server",
];

/// Steps whose absence means the first-run setup is still to do.
const FIRST_RUN: &[&str] = &["odev", "odev_setup", "odev_ai"];

/// What a step function sees.
struct Input<'a> {
    probed: &'a Probed,
    /// Content of `odev.cfg`, `None` when missing.
    cfg: Option<String>,
    /// SSH access to GitHub, probed in parallel with the system checks.
    ssh: SshAccess,
    /// `odev version --show-plugins` output, `None` when odev could not answer.
    plugins: Option<String>,
    /// Whether the user asked for the Odoo documentation sources as well.
    docs: bool,
    /// Whether Odesk saw `odev setup` succeed (its marker file exists).
    setup_ran: bool,
}

impl Input<'_> {
    fn items(&self, ids: &[&str]) -> Vec<&Item> {
        ids.iter().filter_map(|id| self.probed.item(id)).collect()
    }
}

/// `(done, detail, command)` of a step; the command is dropped when done.
type Step = fn(&Input) -> (bool, String, Option<String>);

/// Detail of failing items: their labels, or their details.
fn missing(items: &[&Item], with_detail: bool) -> String {
    let parts: Vec<String> = items
        .iter()
        .map(|it| match with_detail {
            true => format!("{}: {}", it.label, it.detail),
            false => it.label.to_string(),
        })
        .collect();
    format!("missing: {}", parts.join(", "))
}

fn packages_step(i: &Input) -> (bool, String, Option<String>) {
    // The server's own step starts it; here it only matters whether it is installed.
    let todo: Vec<&Item> = i
        .items(PACKAGE_ITEMS)
        .into_iter()
        .filter(|it| !it.pkgs.is_empty() || (!it.ok && it.id != "pg_server"))
        .collect();
    if todo.is_empty() {
        return (true, "all installed".into(), None);
    }
    let command = combined_fix(
        &i.probed.pm,
        todo.iter().flat_map(|it| it.pkgs.iter().copied()),
        todo.iter()
            .filter(|it| it.id != "pg_server")
            .flat_map(|it| it.extra.iter()),
    );
    (false, missing(&todo, false), command)
}

/// Step done when its single check is ok, fixed by the check's fix.
fn check_step(i: &Input, id: &str) -> (bool, String, Option<String>) {
    match i.probed.item(id) {
        Some(it) => (it.ok, it.detail.clone(), it.fix(&i.probed.pm)),
        None => (false, "not checked".into(), None),
    }
}

fn wkhtmltopdf_step(i: &Input) -> (bool, String, Option<String>) {
    check_step(i, "wkhtmltopdf")
}

fn claude_step(i: &Input) -> (bool, String, Option<String>) {
    check_step(i, "claude")
}

fn postgres_step(i: &Input) -> (bool, String, Option<String>) {
    let items = i.items(&["pg_server", "pg_role", "pgvector"]);
    let todo: Vec<&Item> = items.iter().copied().filter(|it| !it.ok).collect();
    if todo.is_empty() {
        let detail = i
            .probed
            .item("pg_role")
            .map(|it| it.detail.clone())
            .unwrap_or_default();
        return (true, detail, None);
    }
    // The server and role steps only start and connect; pgvector is the one package here.
    let command = combined_fix(
        &i.probed.pm,
        todo.iter().flat_map(|it| it.pkgs.iter().copied()),
        todo.iter().flat_map(|it| it.extra.iter()),
    );
    (false, missing(&todo, true), command)
}

fn odev_step(i: &Input) -> (bool, String, Option<String>) {
    if !i.probed.probe_ok("odev_path") {
        return (
            false,
            "odev not found in PATH".into(),
            Some(ODEV_INSTALL.into()),
        );
    }
    let detail = i
        .probed
        .item("odev")
        .map(|it| it.detail.clone())
        .unwrap_or_default();
    (true, detail, None)
}

/// Value of `key` in `[section]` of an odev.cfg text.
fn cfg_value(text: &str, section: &str, key: &str) -> Option<String> {
    parse_cfg(text)
        .into_iter()
        .filter(|s| s.name == section)
        .flat_map(|s| s.entries)
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
        .filter(|v| !v.is_empty())
}

/// Whether odev.cfg names the AI plugin among the enabled ones.
fn ai_enabled(text: &str) -> bool {
    cfg_value(text, "plugins", "enabled").is_some_and(|v| {
        v.split(',')
            .map(|p| p.trim().rsplit('/').next().unwrap_or_default())
            .any(|name| name == "odev-plugin-ai")
    })
}

/// Written once `odev setup` succeeds: any odev command creates `odev.cfg` with every default
/// filled in, `[paths] repositories` included, so the file alone cannot tell that setup ran.
const SETUP_MARKER: &str = "odev-setup.done";

fn setup_marker() -> std::path::PathBuf {
    desk_dir().join(SETUP_MARKER)
}

/// `odev setup`, then the marker saying it went through.
pub(crate) fn odev_setup_command() -> String {
    format!(
        "sh -c 'odev setup && mkdir -p \"$HOME/.config/odev-desk\" && touch \"$HOME/.config/odev-desk/{SETUP_MARKER}\"'"
    )
}

/// Repositories folder once `odev setup` has run: seen by Odesk, or evident from a machine set
/// up before the marker existed (Odoo already cloned, or the AI plugin already enabled).
fn configured_root(i: &Input) -> Option<String> {
    root_after_setup(i.cfg.as_deref()?, i.setup_ran, odev_ai_step(i).0)
}

fn root_after_setup(cfg: &str, setup_ran: bool, ai_on: bool) -> Option<String> {
    let root = cfg_value(cfg, "paths", "repositories")?;
    (setup_ran || ai_on || cloned(&root, "odoo/odoo")).then_some(root)
}

fn odev_setup_step(i: &Input) -> (bool, String, Option<String>) {
    let command = Some(odev_setup_command());
    if i.cfg.is_none() {
        let detail = format!("{} not found", odev_cfg_path().display());
        return (false, detail, command);
    }
    match configured_root(i) {
        Some(path) => (true, format!("repositories in {path}"), None),
        None => (false, "odev setup not run yet".into(), command),
    }
}

/// Whether odev's plugin list names the AI plugin itself (not odev-plugin-ai-scaffold…).
fn ai_loaded(plugins: &str) -> bool {
    parse_plugins(plugins)
        .iter()
        .any(|p| p.name() == "odoo-odev/odev-plugin-ai")
}

fn odev_ai_step(i: &Input) -> (bool, String, Option<String>) {
    let enabled = match &i.plugins {
        Some(list) => ai_loaded(list),
        None => i.cfg.as_deref().is_some_and(ai_enabled),
    };
    match enabled {
        true => (true, "enabled".into(), None),
        false => (
            false,
            "not enabled".into(),
            Some("odev plugin --enable odoo-odev/odev-plugin-ai".into()),
        ),
    }
}

// ---------------------------------------------------------------- GitHub SSH access

/// What odev needs to clone Odoo: an SSH key GitHub accepts for odoo/odoo and odoo/enterprise.
#[derive(Debug, Default, Clone, PartialEq)]
struct SshAccess {
    has_key: bool,
    odoo: bool,
    enterprise: bool,
}

/// Both repositories probed at once, without any prompt (BatchMode) and with short timeouts.
/// A protocol-v2 handshake (`git-upload-pack` over ssh, stdin closed) answers "version 2" when
/// the key can read the repository and "Repository not found" otherwise, in about a second:
/// `git ls-remote` lists every ref first, which takes minutes on odoo/odoo and odoo/enterprise.
/// The key is the one ssh would use for github.com (`ssh -G`), or any key loaded in the agent.
/// `sh -c` so that it runs the same whatever the login shell (fish, zsh…).
const SSH_PROBE: &str = r#"sh -c 'for f in $(ssh -G github.com 2>/dev/null | sed -n "s/^identityfile //p"); do f=$(eval echo "$f"); [ -f "$f" ] && { echo key:ok; break; }; done; ssh-add -l >/dev/null 2>&1 && echo key:ok; g() { GIT_PROTOCOL=version=2 ssh -o SendEnv=GIT_PROTOCOL -o BatchMode=yes -o StrictHostKeyChecking=accept-new -o ConnectTimeout=6 git@github.com "git-upload-pack odoo/$1.git" </dev/null 2>&1 | head -c 64 | grep -q "version 2" && echo "$1:ok"; }; g odoo & g enterprise & wait'"#;

/// Creates a key if there is none, shows it (and copies it when a clipboard tool exists), opens
/// GitHub's "new SSH key" page, waits for the user, then checks the access again.
const SSH_FIX: &str = r#"bash -c 'k="$HOME/.ssh/id_ed25519"; mkdir -p "$HOME/.ssh" && chmod 700 "$HOME/.ssh"; pub=""; for f in $(ssh -G github.com 2>/dev/null | sed -n "s/^identityfile //p"); do f=$(eval echo "$f"); [ -f "$f.pub" ] && { pub="$f.pub"; break; }; done; if [ -z "$pub" ]; then [ -f "$k.pub" ] || ssh-keygen -t ed25519 -N "" -C "$USER@$(hostname)" -f "$k" || exit 1; pub="$k.pub"; fi; echo; echo "Your public SSH key ($pub):"; echo; cat "$pub"; echo; (wl-copy < "$pub" || xclip -selection clipboard < "$pub" || pbcopy < "$pub") 2>/dev/null && echo "(copied to the clipboard)"; echo; echo "1. Add it on GitHub: https://github.com/settings/ssh/new"; echo "2. odoo/enterprise also needs your GitHub account on your employee form (filled by the sysadmins): a cron on odoo.com then gives it access."; (xdg-open https://github.com/settings/ssh/new || open https://github.com/settings/ssh/new) >/dev/null 2>&1; echo; printf "Press Enter once the key is added on GitHub... "; read -r _; for r in odoo enterprise; do if GIT_PROTOCOL=version=2 ssh -o SendEnv=GIT_PROTOCOL -o StrictHostKeyChecking=accept-new git@github.com "git-upload-pack odoo/$r.git" </dev/null 2>&1 | head -c 64 | grep -q "version 2"; then echo "OK: access to odoo/$r"; else echo "NO access to odoo/$r yet"; [ "$r" = enterprise ] && echo "   Access to odoo/enterprise is added by a cron on odoo.com, only if your GitHub account is on your employee form: ask the sysadmins to fill it."; fi; done'"#;

fn parse_ssh(text: &str) -> SshAccess {
    let has = |tag: &str| text.lines().any(|l| l.trim() == tag);
    SshAccess {
        has_key: has("key:ok"),
        odoo: has("odoo:ok"),
        enterprise: has("enterprise:ok"),
    }
}

fn probe_ssh() -> SshAccess {
    parse_ssh(&run_with(SSH_PROBE, Duration::from_secs(10)).text)
}

fn ssh_step(i: &Input) -> (bool, String, Option<String>) {
    let a = &i.ssh;
    let detail = match (a.has_key, a.odoo, a.enterprise) {
        (_, true, true) => "access to odoo/odoo and odoo/enterprise".to_string(),
        (false, _, _) => "no SSH key".to_string(),
        (true, true, false) => {
            "no access to odoo/enterprise: it is granted by a cron on odoo.com, only once the sysadmins \
             have filled your GitHub account on your employee form; ask them"
                .to_string()
        }
        (true, _, _) => {
            "the SSH key is not accepted by GitHub (not added to your account?)".to_string()
        }
    };
    let done = a.odoo && a.enterprise;
    (done, detail, Some(SSH_FIX.to_string()))
}

// ---------------------------------------------------------------- Odoo sources

/// Where odev keeps a GitHub repository: `<paths.repositories>/<owner>/<name>`.
fn cloned(repositories: &str, repo: &str) -> bool {
    Path::new(repositories).join(repo).join(".git").exists()
}

/// Odoo repositories odev should have: the code and its themes, plus the documentation when
/// the user ticked "Download the Odoo documentation".
fn repos_for(docs: bool) -> Vec<&'static str> {
    let mut repos = vec!["odoo/odoo", "odoo/enterprise", "odoo/design-themes"];
    if docs {
        repos.push("odoo/documentation");
    }
    repos
}

fn sources_step(i: &Input) -> (bool, String, Option<String>) {
    let Some(root) = configured_root(i) else {
        return (false, "odev is not configured yet".into(), None);
    };
    let missing: Vec<&str> = repos_for(i.docs)
        .into_iter()
        .filter(|r| !cloned(&root, r))
        .collect();
    if missing.is_empty() {
        return (true, format!("cloned in {root}"), None);
    }
    // odev's own clone: right folders, over SSH, with its usual remotes.
    let command = missing
        .iter()
        .map(|r| format!("odev clone {r}"))
        .collect::<Vec<_>>()
        .join(" && ");
    (
        false,
        format!("missing: {}", missing.join(", ")),
        Some(command),
    )
}

/// Steps in order: id, label, interactive (asks for a password or answers), state.
#[rustfmt::skip]
const STEPS: &[(&str, &str, bool, Step)] = &[
    ("packages",    "System packages",                true,  packages_step),
    ("wkhtmltopdf", "wkhtmltopdf (patched qt)",       true,  wkhtmltopdf_step),
    ("postgres",    "PostgreSQL server, role and pgvector", true, postgres_step),
    ("odev",        "Install odev",                   true,  odev_step),
    ("odev_setup",  "Configure odev (odev setup)",    true,  odev_setup_step),
    ("ssh",         "GitHub SSH access (odoo/odoo, odoo/enterprise)", true, ssh_step),
    ("sources",     "Odoo sources (odoo, enterprise, design-themes)", true, sources_step),
    ("odev_ai",     "Enable the odev AI plugin",      true,  odev_ai_step),
    ("claude",      "Install Claude Code",            false, claude_step),
];

fn plan(input: &Input) -> SetupPlan {
    let steps: Vec<SetupStep> = STEPS
        .iter()
        .map(|&(id, label, interactive, step)| {
            let (done, detail, command) = step(input);
            SetupStep {
                id,
                label,
                done,
                detail,
                command: command.filter(|_| !done).map(crate::trust::issue),
                interactive,
            }
        })
        .collect();
    let needed = steps.iter().any(|s| FIRST_RUN.contains(&s.id) && !s.done);
    SetupPlan { needed, steps }
}

fn compute_plan(docs: bool) -> SetupPlan {
    // The network probe of GitHub runs while the local checks do.
    let (probed, ssh, plugins) = std::thread::scope(|s| {
        let ssh = s.spawn(probe_ssh);
        let plugins = s.spawn(probe_plugins);
        (
            probe_system(),
            ssh.join().unwrap_or_default(),
            plugins.join().ok().flatten(),
        )
    });
    let cfg = std::fs::read_to_string(odev_cfg_path()).ok();
    plan(&Input {
        probed: &probed,
        cfg,
        ssh,
        plugins,
        docs,
        setup_ran: setup_marker().exists(),
    })
}

/// Ordered first-run steps with their state and commands; `needed` when odev is
/// missing, not configured or without its AI plugin.
#[tauri::command]
pub async fn setup_plan(docs: Option<bool>) -> SetupPlan {
    let docs = docs.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || compute_plan(docs))
        .await
        .expect("setup_plan")
}

#[cfg(test)]
mod tests {
    use super::*;

    const CFG: &str = "[paths]\n\
        dumps = /home/u/odoo/dumps\n\
        repositories = /home/u/odoo/repositories\n\
        \n\
        [plugins]\n\
        enabled = odoo-odev/odev-plugin-ai-scaffold,odoo-odev/odev-plugin-ai\n";

    #[test]
    fn repositories_detection() {
        assert_eq!(
            cfg_value(CFG, "paths", "repositories").as_deref(),
            Some("/home/u/odoo/repositories")
        );
        assert_eq!(
            cfg_value("[paths]\nrepositories =\n", "paths", "repositories"),
            None
        );
        assert_eq!(
            cfg_value("[other]\nrepositories = /x\n", "paths", "repositories"),
            None
        );
        assert_eq!(cfg_value("", "paths", "repositories"), None);
    }

    #[test]
    fn ssh_probe_parsing() {
        assert_eq!(
            parse_ssh("key:ok\nenterprise:ok\nodoo:ok\n"),
            SshAccess {
                has_key: true,
                odoo: true,
                enterprise: true
            }
        );
        assert_eq!(
            parse_ssh("key:ok\nodoo:ok\n"),
            SshAccess {
                has_key: true,
                odoo: true,
                enterprise: false
            }
        );
        assert_eq!(parse_ssh(""), SshAccess::default());
    }

    #[test]
    fn documentation_on_request() {
        assert_eq!(
            repos_for(false),
            ["odoo/odoo", "odoo/enterprise", "odoo/design-themes"]
        );
        assert!(repos_for(true).contains(&"odoo/documentation"));
    }

    #[test]
    fn sources_detection() {
        let root = std::env::temp_dir().join(format!("odev-desk-src-{}", std::process::id()));
        std::fs::create_dir_all(root.join("odoo/odoo/.git")).unwrap();
        let root_s = root.to_string_lossy().to_string();
        assert!(cloned(&root_s, "odoo/odoo"));
        assert!(!cloned(&root_s, "odoo/enterprise"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn setup_not_taken_from_default_cfg() {
        // What any odev command writes on its first run, before `odev setup`.
        let fresh = "[paths]\nrepositories = /nonexistent/odoo/repositories\n";
        assert_eq!(root_after_setup(fresh, false, false), None);
        assert!(root_after_setup(fresh, true, false).is_some());
        assert!(root_after_setup(fresh, false, true).is_some());
        assert_eq!(root_after_setup("[paths]\n", true, true), None);
        let root = std::env::temp_dir().join(format!("odev-desk-setup-{}", std::process::id()));
        std::fs::create_dir_all(root.join("odoo/odoo/.git")).unwrap();
        let cfg = format!("[paths]\nrepositories = {}\n", root.display());
        assert!(root_after_setup(&cfg, false, false).is_some());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn ai_plugin_from_odev() {
        let out = "[i] Plugins:\n    • 'odoo-odev/odev-plugin-ai' version 1.3.0 (main)\n    • 'odoo-odev/odev-plugin-ai-scaffold' version 0.5.0 (main)\n";
        assert!(ai_loaded(out));
        assert!(!ai_loaded(
            "    • 'odoo-odev/odev-plugin-ai-scaffold' version 0.5.0 (main)\n"
        ));
    }

    #[test]
    fn ai_plugin_detection() {
        assert!(ai_enabled(CFG));
        assert!(ai_enabled("[plugins]\nenabled = odev-plugin-ai\n"));
        assert!(!ai_enabled(
            "[plugins]\nenabled = odoo-odev/odev-plugin-ai-scaffold,odoo-odev/odev-plugin-project\n"
        ));
        assert!(!ai_enabled("[plugins]\nenabled =\n"));
        assert!(!ai_enabled("[paths]\nenabled = odoo-odev/odev-plugin-ai\n"));
    }
}
