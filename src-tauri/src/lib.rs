mod agents;
mod agents_dir;
mod agy_subagents;
mod ai_options;
mod allow;
mod attachments;
mod audit;
mod bookmarklet;
mod browsers;
mod chat;
mod chat_mods;
mod clip;
mod config;
mod copilot_subagents;
mod demo;
mod elsewhere;
mod favicon;
mod feeder;
mod files;
mod folders;
mod gates;
mod gdrive;
mod git;
mod github;
mod instructions;
mod marks;
mod mcp;
mod netguard;
mod odev;
mod profiles;
mod projects;
mod pty;
mod quota;
mod recap;
mod search;
mod secrets;
mod self_update;
mod sessions;
mod setup;
mod skills;
mod subagents;
mod system;
mod targets;
mod task_copy;
mod tokens;
mod transcript;
mod trust;
mod updates;
mod voice;
mod watch;
mod windows;
mod wkhtmltopdf;
mod workdir;
mod wsl;

/// Command-line options that do their work and exit instead of opening the app.
pub fn command_line() -> bool {
    #[cfg(target_os = "linux")]
    git::net::handle_cli();
    gates::handle_cli()
}

/// `dir` put in front of the PATH `path`, unless it is already one of its entries.
fn path_with(path: &str, dir: &str) -> Option<String> {
    if path.split(':').any(|p| p == dir) {
        return None;
    }
    Some(if path.is_empty() {
        dir.to_string()
    } else {
        format!("{dir}:{path}")
    })
}

/// Put `~/.local/bin` (where Claude Code, uv and pipx install their commands) on the PATH
/// the app passes to every shell it starts. A GUI app launched from the macOS Dock gets
/// launchd's bare PATH, and `zsh -lc` reads `~/.zprofile` but not `~/.zshrc`, where the
/// installers tell people to add it: without this, `claude` is installed but not found.
fn add_local_bin_to_path() {
    let Some(dir) = dirs::home_dir().map(|h| h.join(".local/bin")) else {
        return;
    };
    let path = std::env::var("PATH").unwrap_or_default();
    if let Some(new) = path_with(&path, &dir.display().to_string()) {
        // Called first thing in `run`, before any other thread exists.
        std::env::set_var("PATH", new);
    }
}

/// Ask `shell` (with `flag`, e.g. `-lic` or `-lc`) for its `PATH`. `printenv PATH` outputs
/// a colon-separated line in every shell (zsh, bash, fish, sh). `None` on timeout or error.
#[cfg(target_os = "macos")]
fn query_shell_path(shell: &str, flag: &str) -> Option<String> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    const MARK: &str = "__ODESK_PATH__=";
    let mut child = Command::new(shell)
        .args([flag, &format!("printf '\\n{MARK}'; printenv PATH")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while child.try_wait().ok()?.is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = child.wait_with_output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .find_map(|l| l.strip_prefix(MARK))
        .map(str::to_string)
        .filter(|p| !p.is_empty())
}

/// The PATH of the user's shell, read once at startup: tries an interactive login shell
/// (`-lic`) first so entries from `~/.zshrc` (pyenv, nvm, odev, brew…) are picked up too,
/// falling back to `-lc` if the interactive rc is slow or fails.
#[cfg(target_os = "macos")]
fn login_shell_path() -> Option<String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    query_shell_path(&shell, "-lic").or_else(|| query_shell_path(&shell, "-lc"))
}

/// `first` then the entries of `rest` it lacks, in order, without duplicates.
#[cfg(any(target_os = "macos", test))]
fn merge_paths(first: &str, rest: &str) -> String {
    let mut seen = Vec::new();
    for dir in first.split(':').chain(rest.split(':')) {
        if !dir.is_empty() && !seen.contains(&dir) {
            seen.push(dir);
        }
    }
    seen.join(":")
}

/// Put Homebrew's folders ahead of `/usr/bin` when `/opt/homebrew/bin` exists on disk and
/// the shell did not already list it, so Homebrew's `python3` or `git` beats Apple's.
#[cfg(any(target_os = "macos", test))]
fn with_homebrew_path(path: &str, has_opt_homebrew: bool) -> String {
    let mut out = path.to_string();
    if has_opt_homebrew && !out.split(':').any(|p| p == "/opt/homebrew/bin") {
        out = merge_paths("/opt/homebrew/bin:/opt/homebrew/sbin", &out);
    }
    merge_paths(&out, "/opt/homebrew/bin:/opt/homebrew/sbin:/usr/local/bin")
}

/// Whether `shell` accepts POSIX `export PATH=...` syntax.
#[cfg(any(target_os = "macos", test))]
fn is_posix_shell(shell: &str) -> bool {
    let name = std::path::Path::new(shell)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    matches!(name, "sh" | "bash" | "zsh" | "dash" | "ksh")
}

/// Prefix `script` so that on macOS `/etc/zprofile`'s `path_helper` cannot demote
/// `~/.local/bin`, `/opt/homebrew/bin` or `~/.zshrc` entries behind `/usr/bin`.
#[cfg(any(target_os = "macos", test))]
fn preserve_path_script(shell: &str, path: &str, script: &str) -> String {
    if path.is_empty() || !is_posix_shell(shell) {
        return script.to_string();
    }
    format!("export PATH={}:\"$PATH\"\n{script}", pty::shell_quote(path))
}

/// Script to pass to `$SHELL -lc`: unchanged on Linux; on macOS restores Odesk's resolved
/// `PATH` in front of whatever `/etc/zprofile` (`path_helper`) reordered.
pub(crate) fn login_shell_script(shell: &str, script: &str) -> String {
    #[cfg(target_os = "macos")]
    {
        let path = std::env::var("PATH").unwrap_or_default();
        preserve_path_script(shell, &path, script)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = shell;
        script.to_string()
    }
}

/// A Finder or Dock launch on macOS has launchd's bare environment: take the interactive
/// login shell's PATH (plus Homebrew's folders), and a UTF-8 locale for the terminals when
/// none is set, as Terminal.app does, or accented characters are mangled in zsh's line editor.
#[cfg(target_os = "macos")]
fn complete_macos_env() {
    let mut path = std::env::var("PATH").unwrap_or_default();
    if let Some(login) = login_shell_path() {
        path = merge_paths(&login, &path);
    }
    let has_opt_homebrew = std::path::Path::new("/opt/homebrew/bin").is_dir();
    path = with_homebrew_path(&path, has_opt_homebrew);
    // Called first thing in `run`, before any other thread exists.
    std::env::set_var("PATH", path);
    if std::env::var_os("LANG").is_none() && std::env::var_os("LC_ALL").is_none() {
        std::env::set_var("LANG", "en_US.UTF-8");
    }
}

/// WebKitGTK's DMA-BUF renderer gives a blank or white window with NVIDIA's proprietary
/// driver (worse with a transparent window): use its fallback there, unless the user chose.
#[cfg(target_os = "linux")]
fn avoid_nvidia_blank_window() {
    let nvidia = std::path::Path::new("/sys/module/nvidia").exists();
    if nvidia && std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        // Called first thing in `run`, before any other thread exists.
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
}

pub fn run() {
    #[cfg(target_os = "linux")]
    avoid_nvidia_blank_window();
    #[cfg(target_os = "macos")]
    complete_macos_env();
    add_local_bin_to_path();
    wsl::set_display_scale();
    tauri::Builder::default()
        // First, as its docs ask: a second launch (an odesk:// link included) only brings the
        // running Odesk forward, and hands it the link.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            bookmarklet::bring_forward(app)
        }))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_dialog::init())
        // Only the microphone, and only for Odesk's own page, which opens it on a click on its
        // button (voice.rs).
        .plugin(voice::plugin())
        .on_permission_request(|webview, kind| {
            use tauri::webview::{PermissionKind, PermissionResponse};
            let own = webview.url().is_ok_and(|url| windows::is_own_page(&url));
            match kind {
                PermissionKind::Microphone if own => PermissionResponse::Allow,
                PermissionKind::Microphone => PermissionResponse::Deny,
                _ => PermissionResponse::Default,
            }
        })
        .plugin(windows::stay_home())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        // Window size, position and maximised state, restored at the next launch.
        .plugin(tauri_plugin_window_state::Builder::default().build())
        // The plugin only writes the state on a clean exit, which a killed app (or `tauri dev`
        // stopped with Ctrl+C) never has: keep it written as the window changes too.
        .on_window_event(|window, event| {
            use tauri::Manager;
            use tauri_plugin_window_state::{AppHandleExt, StateFlags};
            if let tauri::WindowEvent::Destroyed = event {
                pty::kill_owned_by(&window.state::<pty::PtyState>(), window.label());
            }
            if matches!(
                event,
                tauri::WindowEvent::Resized(_) | tauri::WindowEvent::CloseRequested { .. }
            ) {
                let _ = window.app_handle().save_window_state(StateFlags::all());
            }
        })
        .manage(pty::PtyState::default())
        .manage(watch::GitWatch::default())
        .setup(|app| {
            // Before the page reads the conversations' folders: they stop naming what is deleted.
            attachments::prune();
            mcp::protect_file();
            watch::start(app.handle());
            netguard::start(app.handle());
            bookmarklet::setup_links(app);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            sessions::list_sessions,
            sessions::sessions_by_id,
            sessions::session_cwd,
            watch::git_watch_repos,
            sessions::rename_session,
            sessions::delete_session,
            sessions::restore_session,
            recap::session_recap,
            search::search_sessions,
            search::export_session,
            search::save_markdown,
            pty::pty_spawn,
            chat::chat_spawn,
            voice::voice_status,
            voice::voice_fetch_model,
            voice::voice_transcribe,
            chat::chat_spawn_template,
            quota::agent_quota,
            chat::chat_send,
            chat::chat_cwd,
            chat::chat_kill,
            chat::chat_history,
            subagents::session_agents,
            subagents::agent_history,
            elsewhere::chat_live,
            pty::pty_spawn_shell,
            pty::pty_spawn_template,
            pty::odev_command,
            pty::pty_write,
            pty::pty_resize,
            pty::pty_kill,
            pty::pty_owner,
            windows::open_project_window,
            windows::open_profile_window,
            windows::focus_window,
            windows::set_ui_zoom,
            pty::pty_cwd,
            pty::pty_idle_cwd,
            pty::pty_listening_ports,
            favicon::service_icon,
            git::git_info,
            git::git_repos_in,
            git::git_refused,
            git::git_status,
            agents::agent_documents,
            agents::installed_agents,
            gates::yolo_authorized,
            gates::bookmarklet_authorized,
            mcp::read_project_mcp,
            mcp::inherited_mcp,
            mcp::save_project_mcp,
            github::github_cli_available,
            github::github_token_command_available,
            github::github_token_status,
            github::github_token_check,
            github::github_token_save,
            github::github_token_remove,
            git::git_diff,
            git::git_commit_diff,
            git::git_stage,
            git::git_unstage,
            git::git_discard,
            git::git_commit,
            git::git_push,
            git::git_fetch,
            git::branches::git_branches,
            git::branches::git_switch,
            git::git_script,
            git::pr_script,
            git::git_remote,
            git::git_worktrees,
            git::worktree_holding,
            git::git_clean_worktrees,
            git::pr::git_pr_info,
            git::pr::git_branch_prs,
            git::pr::git_pr_checks,
            git::pr::git_pr_commits,
            git::pr::git_pr_suggest,
            git::hooks::git_hooks_status,
            git::hooks::git_hooks_install,
            system::open_url,
            system::open_mail,
            system::locate_path,
            browsers::installed_browsers,
            bookmarklet::open_bookmarklet_page,
            system::copy_text,
            system::paste_text,
            system::pasted_files,
            system::clip_image_file,
            clip::clip_folder,
            clip::clip_image,
            clip::clip_stage,
            task_copy::task_copy,
            git::conversation_worktrees,
            git::generate_commit_message,
            config::get_conv_settings,
            config::set_conv_settings,
            profiles::list_profiles,
            profiles::save_profiles,
            profiles::resolve_profile,
            projects::get_projects_config,
            projects::save_projects_config,
            projects::spaces_from_groups,
            config::read_odev_cfg,
            config::set_odev_cfg,
            config::agents_md_status,
            agents_dir::list_agents_files,
            agents_dir::read_agents_file,
            agents_dir::save_agents_file,
            agents_dir::create_agents_file,
            agents_dir::delete_agents_file,
            agents_dir::agents_file_history,
            agents_dir::read_agents_file_version,
            skills::list_skills,
            skills::set_skill_enabled,
            skills::set_skills_branch,
            skills::read_skill,
            skills::propose_skill_pr,
            setup::setup_plan,
            system::check_system,
            system::debug_info,
            system::open_detached,
            system::reveal_path,
            updates::update_status,
            updates::update_command,
            self_update::odesk_install,
            self_update::odesk_restart,
            feeder::feeder_command,
            demo::demo_status,
            demo::demo_prepare,
            demo::demo_voice_command,
            targets::list_odoo_targets,
            folders::usable_folders,
            folders::find_folders,
            folders::missing_folders,
            workdir::check_workdir,
            workdir::default_projects_dir,
            workdir::create_conv_folder,
            instructions::instructions_overview,
            instructions::save_folder_instructions,
            instructions::save_instruction_file,
            files::add_file,
            files::undo_add_file,
            files::file_in_place,
            files::find_files,
            files::inline_image,
            files::list_workspace_files,
            files::read_file_preview,
            files::open_workspace_file,
            files::delete_workspace_file,
            marks::folder_marks,
            gdrive::gdrive_status,
            gdrive::gdrive_connect,
            gdrive::gdrive_connect_cancel,
            gdrive::gdrive_list_folders,
            gdrive::gdrive_project_folders,
            gdrive::gdrive_link_workspace,
            gdrive::gdrive_get_link,
            gdrive::gdrive_unlink,
            gdrive::gdrive_sync,
            gdrive::gdrive_fetch,
            gdrive::gdrive_conflict_diff,
            gdrive::gdrive_resolve,
            odev::task_commands,
            odev::hosted_db_info,
            odev::odev_release_notes,
            files::write_file,
            files::write_git_log,
            attachments::attachments_dir,
            wsl::is_wsl,
            tokens::session_usage,
            tokens::get_prices,
            tokens::set_prices,
            audit::audit_add,
            audit::audit_log,
            secrets::secrets_scan,
            allow::net_allow_list,
            allow::net_allow_defaults,
            allow::net_allow_sync,
            allow::net_allow_shared_remove,
            allow::net_allow_shared_add,
            allow::net_deny_list,
            allow::net_deny_shared_add,
            allow::net_deny_shared_remove,
            allow::net_allow_add,
            allow::net_allow_remove,
            ai_options::ai_options,
            ai_options::ai_servers,
            ai_options::ai_server_check,
            ai_options::ai_server_add,
            ai_options::ai_server_remove,
            ai_options::ai_server_default,
            allow::net_filter_get,
            allow::net_filter_option,
            allow::net_filter_set,
            netguard::net_answer,
            netguard::net_grant,
            netguard::net_grant_others,
            netguard::net_revoke,
            windows::notify_tab,
            windows::clear_notif,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Odesk");
}

#[cfg(test)]
mod tests {
    use super::{merge_paths, path_with, preserve_path_script, with_homebrew_path};

    #[test]
    fn paths_merge_in_order_without_duplicates() {
        assert_eq!(merge_paths("/a:/b", "/b:/c::/a"), "/a:/b:/c");
        assert_eq!(merge_paths("", "/c"), "/c");
    }

    #[test]
    fn homebrew_prepended_when_installed_but_missing_from_shell_path() {
        assert_eq!(
            with_homebrew_path("/usr/bin:/bin", true),
            "/opt/homebrew/bin:/opt/homebrew/sbin:/usr/bin:/bin:/usr/local/bin"
        );
        // Existing order is kept when the user already configured Homebrew.
        assert_eq!(
            with_homebrew_path("/custom:/opt/homebrew/bin:/usr/bin", true),
            "/custom:/opt/homebrew/bin:/usr/bin:/opt/homebrew/sbin:/usr/local/bin"
        );
        assert_eq!(
            with_homebrew_path("/usr/bin:/bin", false),
            "/usr/bin:/bin:/opt/homebrew/bin:/opt/homebrew/sbin:/usr/local/bin"
        );
    }

    #[test]
    fn preserve_path_wraps_posix_shells_only() {
        assert_eq!(
            preserve_path_script(
                "/bin/zsh",
                "/opt/homebrew/bin:/usr/bin",
                "python3 --version"
            ),
            "export PATH=/opt/homebrew/bin:/usr/bin:\"$PATH\"\npython3 --version"
        );
        assert_eq!(
            preserve_path_script(
                "/opt/homebrew/bin/fish",
                "/opt/homebrew/bin",
                "odev version"
            ),
            "odev version"
        );
        assert_eq!(
            preserve_path_script("/bin/zsh", "", "odev version"),
            "odev version"
        );
    }

    #[test]
    fn local_bin_prepended_once() {
        let d = "/Users/t/.local/bin";
        assert_eq!(
            path_with("/usr/bin:/bin", d).as_deref(),
            Some("/Users/t/.local/bin:/usr/bin:/bin")
        );
        assert_eq!(path_with("/usr/bin:/Users/t/.local/bin", d), None);
        assert_eq!(
            path_with("/Users/t/.local/bin2", d).as_deref(),
            Some("/Users/t/.local/bin:/Users/t/.local/bin2")
        );
        assert_eq!(path_with("", d).as_deref(), Some(d));
    }
}
