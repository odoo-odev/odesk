mod agents;
mod config;
mod files;
mod git;
mod mcp;
mod odev;
mod pty;
mod search;
mod sessions;
mod setup;
mod skills;
mod system;
mod targets;
mod transcript;
mod updates;
mod watch;
mod windows;
mod wkhtmltopdf;
mod workdir;
mod yolo;

/// Command-line options that do their work and exit instead of opening the app.
pub fn command_line() -> bool {
    yolo::handle_cli()
}

pub fn run() {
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
            windows::focus_window,
            pty::pty_cwd,
            git::git_info,
            git::git_status,
            git::git_diff_stat,
            agents::installed_agents,
            yolo::yolo_authorized,
            mcp::read_project_mcp,
            mcp::save_project_mcp,
            git::git_diff,
            git::git_stage,
            git::git_unstage,
            git::git_commit,
            git::git_push,
            git::git_fetch,
            git::git_remote,
            git::git_worktrees,
            git::pr::git_pr_info,
            git::pr::git_pr_commits,
            git::pr::git_pr_create,
            system::open_url,
            system::copy_text,
            system::paste_text,
            git::conversation_worktrees,
            git::generate_commit_message,
            config::get_conv_settings,
            config::set_conv_settings,
            config::read_odev_cfg,
            config::set_odev_cfg,
            config::read_claude_md,
            config::save_claude_md,
            config::list_claude_md_history,
            config::read_claude_md_version,
            config::ghostty_settings,
            config::ghostty_themes,
            config::ghostty_theme,
            skills::list_skills,
            skills::set_skill_enabled,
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
            files::add_file,
            odev::task_commands,
            files::write_file,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Odev Desk");
}
