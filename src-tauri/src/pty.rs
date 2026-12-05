//! Pseudo-terminals running `odev ai`, one per open conversation, or any shell command
//! (fixes, updates).
//!
//! The command goes through the user's login shell (`$SHELL -lc`), so `odev` is found
//! on the same PATH as in a terminal, which a GUI app launched from the macOS Dock
//! would not otherwise inherit.

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, State, Window};

struct Pty {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    /// Label of the window showing this terminal: a conversation runs in one window only.
    owner: String,
    /// Set when the terminal is killed or a new one takes its name (Restart): its reader
    /// thread then sends nothing more, as its last output and its `pty-exit-<id>` would
    /// otherwise reach the UI after the new terminal started, and end that one there.
    replaced: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct PtyState(Mutex<HashMap<String, Pty>>);

pub(crate) fn shell_quote(arg: &str) -> String {
    if !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./,=:@~".contains(c))
    {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

fn expand_home(path: &str) -> String {
    match (path.strip_prefix("~"), dirs::home_dir()) {
        (Some(rest), Some(home)) => format!("{}{}", home.display(), rest),
        _ => path.to_string(),
    }
}

/// Run `script` with `$SHELL -lc` in a new terminal named `id` (replacing any terminal
/// of that name); output arrives as `pty-data-<id>` events and the end of the process
/// as `pty-exit-<id>`. Returns the working directory used.
#[allow(clippy::too_many_arguments)]
fn spawn(
    app: AppHandle,
    state: &PtyState,
    owner: &Window,
    id: String,
    script: &str,
    cwd: Option<String>,
    cols: u16,
    rows: u16,
) -> Result<String, String> {
    if let Some(mut old) = state.0.lock().unwrap().remove(&id) {
        old.replaced.store(true, Ordering::SeqCst);
        let _ = old.child.kill();
    }

    let pair = native_pty_system()
        .openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|e| e.to_string())?;

    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let mut cmd = CommandBuilder::new(shell);
    cmd.args(["-lc", script]);
    let dir = cwd
        .map(|d| expand_home(&d))
        .filter(|d| std::path::Path::new(d).is_dir())
        .or_else(|| dirs::home_dir().map(|h| h.display().to_string()));
    if let Some(dir) = &dir {
        cmd.cwd(dir);
        // `odev ai` runs as the conversation's profile: its own GitHub token and allowed hosts.
        if let Ok(Some(profile)) = crate::profiles::resolve_profile(dir.clone()) {
            cmd.env("ODESK_PROFILE", &profile.id);
        }
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    // Claude Code only sends its "waiting for you" notifications to terminals it knows; as
    // Ghostty it sends OSC 777, which the UI turns into the waiting dot and desktop notification.
    cmd.env("TERM_PROGRAM", "ghostty");
    // Claude Code may pick its fullscreen renderer on its own (a server-side rollout): it then
    // draws in the alternate screen, xterm keeps no scrollback and shows no scroll bar. The
    // classic renderer, unless the user asked for one themselves.
    if std::env::var_os("CLAUDE_CODE_NO_FLICKER").is_none() {
        cmd.env("CLAUDE_CODE_NO_FLICKER", "0");
    }

    let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let writer = pair.master.take_writer().map_err(|e| e.to_string())?;

    let (data_ev, exit_ev) = (format!("pty-data-{id}"), format!("pty-exit-{id}"));
    let replaced = Arc::new(AtomicBool::new(false));
    let silent = Arc::clone(&replaced);
    std::thread::spawn(move || {
        let mut buf = [0u8; 16 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) if silent.load(Ordering::SeqCst) => break,
                Ok(n) => {
                    let _ = app.emit(&data_ev, buf[..n].to_vec());
                }
            }
        }
        if !silent.load(Ordering::SeqCst) {
            let _ = app.emit(&exit_ev, ());
        }
    });

    state.0.lock().unwrap().insert(
        id,
        Pty {
            master: pair.master,
            writer,
            child,
            owner: owner.label().to_string(),
            replaced,
        },
    );
    Ok(dir.unwrap_or_default())
}

/// Start `odev <args>` in a new terminal named `id`; output arrives as
/// `pty-data-<id>` events and the end of the process as `pty-exit-<id>`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn pty_spawn(
    app: AppHandle,
    window: Window,
    state: State<PtyState>,
    id: String,
    args: Vec<String>,
    cwd: Option<String>,
    cols: u16,
    rows: u16,
) -> Result<String, String> {
    let line = std::iter::once("odev".to_string())
        .chain(args.iter().map(|a| shell_quote(a)))
        .collect::<Vec<_>>()
        .join(" ");
    let dir = spawn(
        app,
        &state,
        &window,
        id,
        &format!("exec {line}"),
        cwd,
        cols,
        #[allow(clippy::too_many_arguments)]
        rows,
    )?;
    Ok(format!("{dir} $ {line}"))
}

/// Run any shell command line in a new terminal named `id`, with the same events as
/// [`pty_spawn`]: used for fixes (`sudo dnf install …`, the password is typed in the
/// terminal) and updates (`odev update`, `claude update`).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn pty_spawn_shell(
    app: AppHandle,
    window: Window,
    state: State<PtyState>,
    id: String,
    command: String,
    cwd: Option<String>,
    cols: u16,
    rows: u16,
) -> Result<String, String> {
    let dir = spawn(app, &state, &window, id, &command, cwd, cols, rows)?;
    Ok(format!("{dir} $ {command}"))
}

#[tauri::command]
pub fn pty_write(state: State<PtyState>, id: String, data: String) -> Result<(), String> {
    let mut map = state.0.lock().unwrap();
    let pty = map.get_mut(&id).ok_or("terminal closed")?;
    pty.writer
        .write_all(data.as_bytes())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn pty_resize(state: State<PtyState>, id: String, cols: u16, rows: u16) -> Result<(), String> {
    let map = state.0.lock().unwrap();
    if let Some(pty) = map.get(&id) {
        pty.master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Label of the window where the terminal `id` still runs, if any.
#[tauri::command]
pub fn pty_owner(state: State<PtyState>, id: String) -> Option<String> {
    let mut map = state.0.lock().unwrap();
    let pty = map.get_mut(&id)?;
    matches!(pty.child.try_wait(), Ok(None)).then(|| pty.owner.clone())
}

/// Stop the terminals of a window that was closed: nothing would show them any more.
pub fn kill_owned_by(state: &PtyState, label: &str) {
    state.0.lock().unwrap().retain(|_, pty| {
        if pty.owner != label {
            return true;
        }
        let _ = pty.child.kill();
        false
    });
}

/// Stop terminal `id`, silently: the UI asks for it only to drop the terminal or to start it
/// again under the same name (Restart). Its `pty-exit-<id>`, sent once the process is gone,
/// would otherwise reach the new terminal and end it there: keys typed in it went nowhere.
#[tauri::command]
pub fn pty_kill(state: State<PtyState>, id: String) {
    if let Some(mut pty) = state.0.lock().unwrap().remove(&id) {
        pty.replaced.store(true, Ordering::SeqCst);
        let _ = pty.child.kill();
    }
}

/// `(pid, parent pid, command name)` of every process, from `ps` (Linux and macOS alike).
fn process_table() -> Vec<(u32, u32, String)> {
    let Ok(out) = std::process::Command::new("ps")
        .args(["-A", "-o", "pid=,ppid=,comm="])
        .output()
    else {
        return vec![];
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let pid = it.next()?.parse().ok()?;
            let ppid = it.next()?.parse().ok()?;
            Some((pid, ppid, it.collect::<Vec<_>>().join(" ")))
        })
        .collect()
}

fn process_cwd(pid: u32) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/{pid}/cwd"))
            .ok()
            .map(|p| p.display().to_string())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let out = std::process::Command::new("lsof")
            .args(["-a", "-p", &pid.to_string(), "-d", "cwd", "-Fn"])
            .output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .find_map(|l| l.strip_prefix('n').map(str::to_string))
    }
}

/// Working folder of the agent running in terminal `id`: the folder odev ai actually gave
/// it, which may differ from the one the conversation was first recorded in (odev falls
/// back to its playground for a home or personal folder). `None` when no agent runs.
#[tauri::command]
pub fn pty_cwd(state: State<PtyState>, id: String) -> Option<String> {
    let root = state.0.lock().unwrap().get(&id)?.child.process_id()?;
    let table = process_table();
    // Breadth-first over the descendants, deepest last.
    let mut order = vec![root];
    let mut i = 0;
    while i < order.len() {
        let parent = order[i];
        order.extend(
            table
                .iter()
                .filter(|(_, pp, _)| *pp == parent)
                .map(|(p, _, _)| *p),
        );
        i += 1;
    }
    let name = |pid: u32| {
        table
            .iter()
            .find(|(p, _, _)| *p == pid)
            .map(|(_, _, c)| c.to_lowercase())
            .unwrap_or_default()
    };
    const AGENTS: &[&str] = &["claude", "copilot", "gemini", "antigravity", "agy", "node"];
    let agent = order
        .iter()
        .rev()
        .find(|p| AGENTS.iter().any(|a| name(**p).contains(a)));
    agent
        .or(order.last().filter(|p| **p != root))
        .and_then(|p| process_cwd(*p))
        .filter(|d| std::path::Path::new(d).is_dir())
}
