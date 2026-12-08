mod agents;
mod agents_dir;
mod allow;
mod attachments;
mod audit;
mod config;
mod feeder;
mod files;
mod git;
mod github;
mod instructions;
mod mcp;
mod netguard;
mod odev;
mod profiles;
mod projects;
mod pty;
mod search;
mod secrets;
mod sessions;
mod setup;
mod skills;
mod system;
mod targets;
mod task_copy;
mod tokens;
mod transcript;
mod trust;
mod updates;
mod watch;
mod windows;
mod wkhtmltopdf;
mod workdir;
mod wsl;
mod yolo;

/// Command-line options that do their work and exit instead of opening the app.
pub fn command_line() -> bool {
    yolo::handle_cli()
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

/// The PATH of the user's login shell, read once at startup: Homebrew's `/opt/homebrew/bin`
/// and the like are set in `~/.zprofile`, which a Finder or Dock launch never reads, so
/// `gh`, `git`, `pre-commit` or `psql` from Homebrew would not be found by the commands the
/// app starts directly. `None` when the shell does not answer within a few seconds.
#[cfg(target_os = "macos")]
fn login_shell_path() -> Option<String> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    const MARK: &str = "__ODESK_PATH__=";
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let mut child = Command::new(shell)
        .args(["-lc", &format!("printf '\\n{MARK}%s\\n' \"$PATH\"")])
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

/// A Finder or Dock launch on macOS has launchd's bare environment: take the login shell's
/// PATH (plus Homebrew's folders), and a UTF-8 locale for the terminals when none is set,
/// as Terminal.app does, or accented characters are mangled in zsh's line editor.
#[cfg(target_os = "macos")]
fn complete_macos_env() {
    let mut path = std::env::var("PATH").unwrap_or_default();
    if let Some(login) = login_shell_path() {
        path = merge_paths(&login, &path);
    }
    path = merge_paths(&path, "/opt/homebrew/bin:/opt/homebrew/sbin:/usr/local/bin");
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
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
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
            watch::start(app.handle());
            netguard::start(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            sessions::list_sessions,
            watch::git_watch_repos,
            sessions::rename_session,
            search::search_sessions,
            search::export_session,
            search::save_markdown,
            pty::pty_spawn,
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
            pty::pty_listening_ports,
            git::git_info,
            git::git_repos_in,
            git::git_refused,
            git::git_status,
            agents::installed_agents,
            yolo::yolo_authorized,
            mcp::read_project_mcp,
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
            git::pr::git_pr_info,
            git::pr::git_branch_prs,
            git::pr::git_pr_checks,
            git::pr::git_pr_commits,
            git::pr::git_pr_suggest,
            git::hooks::git_hooks_status,
            git::hooks::git_hooks_install,
            system::open_url,
            system::copy_text,
            system::paste_text,
            system::clip_image_file,
            task_copy::task_copy,
            git::conversation_worktrees,
            git::generate_commit_message,
            config::get_conv_settings,
            config::set_conv_settings,
            profiles::list_profiles,
            profiles::get_profile,
            profiles::save_profile,
            profiles::save_profiles,
            profiles::delete_profile,
            profiles::resolve_profile,
            projects::get_projects_config,
            projects::save_projects_config,
            projects::audit_folders,
            projects::remove_audited_folder,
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
            config::ghostty_settings,
            config::ghostty_themes,
            config::ghostty_theme,
            skills::list_skills,
            skills::set_skill_enabled,
            skills::set_skills_branch,
            skills::read_skill,
            skills::propose_skill_pr,
            setup::setup_plan,
            system::check_system,
            system::debug_info,
            system::status_info,
            system::open_detached,
            system::reveal_path,
            updates::update_status,
            updates::update_command,
            feeder::feeder_command,
            targets::list_odoo_targets,
            workdir::check_workdir,
            instructions::instructions_overview,
            instructions::save_folder_instructions,
            instructions::save_instruction_file,
            files::add_file,
            odev::task_commands,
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
            audit::audit_path,
            secrets::secrets_scan,
            allow::net_allow_list,
            allow::net_allow_defaults,
            allow::net_allow_sync,
            allow::net_allow_shared_remove,
            allow::net_allow_shared_add,
            allow::net_allow_add,
            allow::net_allow_remove,
            netguard::net_answer,
            netguard::net_grant,
            netguard::net_revoke,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Odesk");
}

#[cfg(test)]
mod tests {
    use super::{merge_paths, path_with};

    #[test]
    fn paths_merge_in_order_without_duplicates() {
        assert_eq!(merge_paths("/a:/b", "/b:/c::/a"), "/a:/b:/c");
        assert_eq!(merge_paths("", "/c"), "/c");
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
