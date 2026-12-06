mod agents;
mod agents_dir;
mod allow;
mod audit;
mod config;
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
mod tokens;
mod transcript;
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

pub fn run() {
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
        .setup(|app| {
            watch::start(app.handle());
            netguard::start(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            sessions::list_sessions,
            sessions::rename_session,
            search::search_sessions,
            search::export_session,
            search::write_text_file,
            pty::pty_spawn,
            pty::pty_spawn_shell,
            pty::pty_write,
            pty::pty_resize,
            pty::pty_kill,
            pty::pty_owner,
            windows::open_project_window,
            windows::open_profile_window,
            windows::focus_window,
            pty::pty_cwd,
            pty::pty_listening_ports,
            git::git_info,
            git::git_repos_in,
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
            git::git_commit,
            git::git_push,
            git::git_fetch,
            git::git_remote,
            git::git_worktrees,
            git::pr::git_pr_info,
            git::pr::git_pr_commits,
            git::pr::git_pr_suggest,
            git::hooks::git_hooks_status,
            git::hooks::git_hooks_install,
            system::open_url,
            system::copy_text,
            system::paste_text,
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
            targets::list_odoo_targets,
            workdir::check_workdir,
            instructions::instructions_overview,
            instructions::save_folder_instructions,
            files::add_file,
            odev::task_commands,
            odev::odev_release_notes,
            files::write_file,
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
    use super::path_with;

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
