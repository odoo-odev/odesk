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
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use tauri::{AppHandle, Emitter, State, Window};

struct Pty {
    master: Box<dyn MasterPty + Send>,
    /// Bytes for the terminal, written in order by its own thread: a large paste into a
    /// program that is not reading would otherwise block the main thread.
    input: mpsc::Sender<Vec<u8>>,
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

/// The terminal whose process runs `pid`, itself or as one of its ancestors: a network session of
/// odev's then belongs to that tab only, even when several conversations share the same folder.
pub(crate) fn pty_of(app: &AppHandle, pid: u32) -> Option<String> {
    use tauri::Manager;
    let state = app.try_state::<PtyState>()?;
    let roots: Vec<(String, u32)> = lock(&state)
        .iter()
        .filter_map(|(id, pty)| Some((id.clone(), pty.child.process_id()?)))
        .collect();
    if roots.is_empty() {
        return None;
    }
    crate::chat::owner(pid, &roots, &process_table())
}

/// The terminals, even after a panic while they were locked: one failed command must not
/// leave every terminal unusable until the app restarts.
fn lock(state: &PtyState) -> MutexGuard<'_, HashMap<String, Pty>> {
    state.0.lock().unwrap_or_else(|e| e.into_inner())
}

/// `arg` as one word of a shell line, quoted when it needs to be.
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

/// `pending` followed by `chunk` as text, keeping in `pending` a character the chunk cut
/// in the middle (it ends in the next one). Invalid bytes become U+FFFD.
fn utf8_text(pending: &mut Vec<u8>, chunk: &[u8]) -> String {
    pending.extend_from_slice(chunk);
    let mut text = String::with_capacity(pending.len());
    let mut rest: &[u8] = pending;
    loop {
        match std::str::from_utf8(rest) {
            Ok(valid) => {
                text.push_str(valid);
                rest = &[];
                break;
            }
            Err(e) => {
                let (valid, after) = rest.split_at(e.valid_up_to());
                text.push_str(std::str::from_utf8(valid).unwrap_or_default());
                match e.error_len() {
                    Some(bad) => {
                        text.push('\u{FFFD}');
                        rest = &after[bad..];
                    }
                    None => {
                        rest = after;
                        break;
                    }
                }
            }
        }
    }
    *pending = rest.to_vec();
    text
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
    if let Some(old) = lock(state).remove(&id) {
        stop(old);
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
    let wrapped = crate::login_shell_script(&shell, script);
    let mut cmd = CommandBuilder::new(shell);
    cmd.args(["-lc", &wrapped]);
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
    let mut writer = pair.master.take_writer().map_err(|e| e.to_string())?;
    let (input, keys) = mpsc::channel::<Vec<u8>>();
    // Ends when the terminal is dropped (its sender with it) or its process is gone.
    std::thread::spawn(move || {
        for bytes in keys {
            if writer.write_all(&bytes).is_err() {
                break;
            }
        }
    });

    let (data_ev, exit_ev) = (format!("pty-data-{id}"), format!("pty-exit-{id}"));
    let replaced = Arc::new(AtomicBool::new(false));
    let silent = Arc::clone(&replaced);
    // Only the window showing the terminal gets its output, as text: a byte array would be
    // serialized as JSON numbers, three to four times its size, on the app's busiest path.
    let target = owner.label().to_string();
    std::thread::spawn(move || {
        let mut buf = [0u8; 16 * 1024];
        let mut pending = Vec::new();
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) if silent.load(Ordering::SeqCst) => break,
                Ok(n) => {
                    let text = utf8_text(&mut pending, &buf[..n]);
                    if !text.is_empty() {
                        let _ = app.emit_to(target.as_str(), &data_ev, text);
                    }
                }
            }
        }
        if !silent.load(Ordering::SeqCst) {
            let _ = app.emit_to(target.as_str(), &exit_ev, ());
        }
    });

    lock(state).insert(
        id,
        Pty {
            master: pair.master,
            input,
            child,
            owner: owner.label().to_string(),
            replaced,
        },
    );
    Ok(dir.unwrap_or_default())
}

/// An odev command started without asking before each action: `-y`/`--yolo`, or `-H`/`--headless`
/// (odev ai then runs in yolo mode too), alone or among grouped short flags (`-fy`), for any
/// command. The page only ever writes `ai … -y`; anything else it sends is checked as well.
fn asks_yolo(args: &[String]) -> bool {
    args.iter().take_while(|a| *a != "--").any(|a| {
        let long = |name: &str| {
            a.strip_prefix(name)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('='))
        };
        let short = a
            .strip_prefix('-')
            .filter(|f| !f.starts_with('-') && f.chars().all(|c| c.is_ascii_alphabetic()))
            .is_some_and(|f| f.contains(['y', 'H']));
        long("--yolo") || long("--headless") || short
    })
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
    scanned_dirs: Option<Vec<String>>,
) -> Result<String, String> {
    let line = odev_line(&args)?;
    let prefix = match scanned_dirs.filter(|d| !d.is_empty()) {
        Some(dirs) => format!("ODEV_SCANNED_DIRS={} ", shell_quote(&dirs.join(":"))),
        None => String::new(),
    };
    let dir = spawn(
        app,
        &state,
        &window,
        id,
        &format!("{prefix}exec {line}"),
        cwd,
        cols,
        #[allow(clippy::too_many_arguments)]
        rows,
    )?;
    Ok(format!("{dir} $ {line}"))
}

/// The quoted `odev <args>` line, refusing yolo where it is not authorized.
fn odev_line(args: &[String]) -> Result<String, String> {
    if asks_yolo(args) && !crate::gates::yolo_authorized() {
        return Err("Yolo mode is not authorized on this computer (odesk --yolo on).".into());
    }
    Ok(std::iter::once("odev".to_string())
        .chain(args.iter().map(|a| shell_quote(a)))
        .collect::<Vec<_>>()
        .join(" "))
}

/// `odev <args>`, quoted, for a task terminal ([`pty_spawn_shell`]): an analysis, a scaffold,
/// `odev history`, `odev pre-commit`.
#[tauri::command]
pub fn odev_command(args: Vec<String>) -> Result<String, String> {
    odev_line(&args)
        .map(|line| format!("{}{line}", paste_env(&args)))
        .map(crate::trust::issue)
}

/// `exec odev <args>`, quoted, for a conversation shown as a chat (chat.rs): the variable
/// [`paste_env`] sets goes before `exec`, which would otherwise take it for the program to run.
pub(crate) fn odev_exec(args: &[String]) -> Result<String, String> {
    odev_line(args).map(|line| format!("{}exec {line}", paste_env(args)))
}

/// With `--paste`, tells odev that the task on the clipboard was copied for this run: the user
/// copied it, then started the analysis or scaffold in Odesk. odev then reads it without asking.
fn paste_env(args: &[String]) -> &'static str {
    if args.iter().any(|a| a == "--paste") {
        "ODESK_PASTE=1 "
    } else {
        ""
    }
}

/// `line`, then the escape sequence carrying its exit status, which the UI reads. With
/// `keep_shell`, an interactive shell takes over once it ends, to run it again or another one:
/// Ctrl+C then stops the command only (`trap :`, reset in the command itself), not this script.
fn reporting_exit(line: &str, keep_shell: bool) -> String {
    let report = "printf '\\033]7770;%s\\007' \"$?\"";
    let wrapped = if keep_shell {
        format!("trap : INT\n{line}\n{report}\ntrap - INT\nexec \"${{SHELL:-/bin/sh}}\" -i")
    } else {
        format!("{line}\n{report}")
    };
    format!("exec /bin/sh -c {}", shell_quote(&wrapped))
}

/// Run a command line Odesk wrote (a fix, an update, a git script: see [`crate::trust`]) in a
/// new terminal named `id`, with the same events as [`pty_spawn`]; with `report_exit`, its
/// exit status is written at the end, and with `keep_shell` a shell stays open after it.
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
    report_exit: Option<bool>,
    keep_shell: Option<bool>,
) -> Result<String, String> {
    crate::trust::prepared(&command)?;
    let keep = keep_shell.unwrap_or_default();
    let line = if keep || report_exit.unwrap_or_default() {
        reporting_exit(&command, keep)
    } else {
        command.clone()
    };
    let dir = spawn(app, &state, &window, id, &line, cwd, cols, rows)?;
    Ok(format!("{dir} $ {command}"))
}

/// Start the user's own launcher of a folder (Settings → Advanced): its template, allowed once
/// by the user, filled with the conversation's values, shell-quoted.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn pty_spawn_template(
    app: AppHandle,
    window: Window,
    state: State<'_, PtyState>,
    id: String,
    template: String,
    vals: HashMap<String, String>,
    lang: Option<String>,
    cwd: Option<String>,
    cols: u16,
    rows: u16,
) -> Result<String, String> {
    let yolo = vals.get("yolo").is_some_and(|v| !v.is_empty());
    if yolo && !crate::gates::yolo_authorized() {
        return Err("Yolo mode is not authorized on this computer (odesk --yolo on).".into());
    }
    let line = crate::trust::approved_async(app.clone(), "launcher", template, vals, lang).await?;
    let dir = spawn(app, &state, &window, id, &line, cwd, cols, rows)?;
    Ok(format!("{dir} $ {line}"))
}

#[tauri::command]
pub fn pty_write(state: State<PtyState>, id: String, data: String) -> Result<(), String> {
    let map = lock(&state);
    let pty = map.get(&id).ok_or("terminal closed")?;
    pty.input
        .send(data.into_bytes())
        .map_err(|_| "terminal closed".to_string())
}

#[tauri::command]
pub fn pty_resize(state: State<PtyState>, id: String, cols: u16, rows: u16) -> Result<(), String> {
    let map = lock(&state);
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
    let mut map = lock(&state);
    let pty = map.get_mut(&id)?;
    matches!(pty.child.try_wait(), Ok(None)).then(|| pty.owner.clone())
}

/// Kill a terminal's process, silencing its reader, and reap it once it is gone: a killed
/// child that is never waited for stays a zombie until the app exits.
/// How long the programs of a closed terminal have to stop before they are killed.
const STOP_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// Stop a terminal and every program started in it: closing it must not leave a server or a
/// job running unseen. They are found while the shell still lives (once it is gone they belong
/// to no one), asked to stop, then killed if still there. Off the calling thread: it runs `ps`.
fn stop(mut pty: Pty) -> std::thread::JoinHandle<()> {
    pty.replaced.store(true, Ordering::SeqCst);
    let root = pty.child.process_id();
    std::thread::spawn(move || {
        let started: Vec<u32> = root
            .map(|r| descendants(r, &process_table()).split_off(1))
            .unwrap_or_default();
        signal_all(&started, libc::SIGTERM);
        let _ = pty.child.kill();
        let _ = pty.child.wait();
        if started.is_empty() {
            return;
        }
        std::thread::sleep(STOP_GRACE);
        // Only those still there: two seconds are too short for a freed pid to be given again.
        let alive = process_table();
        let left: Vec<u32> = started
            .into_iter()
            .filter(|p| alive.iter().any(|(pid, _, _)| pid == p))
            .collect();
        signal_all(&left, libc::SIGKILL);
    })
}

fn signal_all(pids: &[u32], signal: libc::c_int) {
    for pid in pids {
        if let Ok(pid) = libc::pid_t::try_from(*pid) {
            unsafe { libc::kill(pid, signal) };
        }
    }
}

/// Stop the terminals of a window that was closed: nothing would show them any more.
pub fn kill_owned_by(state: &PtyState, label: &str) {
    let mut map = lock(state);
    let owned: Vec<String> = map
        .iter()
        .filter(|(_, pty)| pty.owner == label)
        .map(|(id, _)| id.clone())
        .collect();
    for id in owned {
        if let Some(pty) = map.remove(&id) {
            stop(pty);
        }
    }
}

/// Stop every terminal, silently, before Odesk restarts: one handle each, done once it is gone.
pub fn stop_all(state: &PtyState) -> Vec<std::thread::JoinHandle<()>> {
    let all: Vec<Pty> = lock(state).drain().map(|(_, pty)| pty).collect();
    all.into_iter().map(stop).collect()
}

/// Stop terminal `id`, silently: the UI asks for it only to drop the terminal or to start it
/// again under the same name (Restart). Its `pty-exit-<id>`, sent once the process is gone,
/// would otherwise reach the new terminal and end it there: keys typed in it went nowhere.
#[tauri::command]
pub fn pty_kill(state: State<PtyState>, id: String) {
    if let Some(pty) = lock(&state).remove(&id) {
        stop(pty);
    }
}

/// `(pid, parent pid, command name)` of every process, from `ps` (Linux and macOS alike).
pub(crate) fn process_table() -> Vec<(u32, u32, String)> {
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

/// `root` and its descendants in `table`, breadth-first: the deepest last.
fn descendants(root: u32, table: &[(u32, u32, String)]) -> Vec<u32> {
    let mut order = vec![root];
    let mut i = 0;
    while i < order.len() {
        let parent = order[i];
        order.extend(
            table
                .iter()
                .filter(|(p, pp, _)| *pp == parent && !order.contains(p))
                .map(|(p, _, _)| *p)
                .collect::<Vec<_>>(),
        );
        i += 1;
    }
    order
}

/// Process id of terminal `id`'s shell, while it runs.
fn root_pid(state: &PtyState, id: &str) -> Option<u32> {
    lock(state).get(id)?.child.process_id()
}

/// Process id of the AI agent running under `root`, if one has started yet.
///
/// Matches only known agent binaries (shallowest first), so setup helpers like
/// ephemeral `postgres` (whose cwd is `/tmp/odev-ai-pgdata-*`) or child processes
/// are never mistaken for the agent before it starts.
fn agent_pid(root: u32, table: &[(u32, u32, String)]) -> Option<u32> {
    let order = descendants(root, table);
    let name = |pid: u32| {
        table
            .iter()
            .find(|(p, _, _)| *p == pid)
            .map(|(_, _, c)| c.to_lowercase())
            .unwrap_or_default()
    };
    const AGENTS: &[&str] = &[
        "claude",
        "copilot",
        "gemini",
        "antigravity",
        "agy",
        "opencode",
        "node",
    ];
    order
        .into_iter()
        .find(|p| *p != root && AGENTS.iter().any(|a| name(*p).contains(a)))
}

/// Working folder of the agent running under `root`: the folder odev ai actually gave
/// it, which may differ from the one the conversation was first recorded in (odev falls
/// back to its playground for a home or personal folder).
pub(crate) fn agent_cwd(root: u32) -> Option<String> {
    let table = process_table();
    agent_pid(root, &table)
        .and_then(process_cwd)
        .filter(|d| std::path::Path::new(d).is_dir())
}

/// Working folder of the agent running in terminal `id` (see [`agent_cwd`]), `None` when
/// no agent runs. Off the main thread: it starts `ps` (and `lsof` on macOS).
#[tauri::command]
pub async fn pty_cwd(state: State<'_, PtyState>, id: String) -> Result<Option<String>, String> {
    let Some(root) = root_pid(&state, &id) else {
        return Ok(None);
    };
    tauri::async_runtime::spawn_blocking(move || agent_cwd(root))
        .await
        .map_err(|e| e.to_string())
}

/// Folder of the shell in terminal `id` when it waits at its prompt, `None` while a command
/// runs there (the program in front of the terminal is then not the shell): text typed into a
/// busy terminal would go to that command instead.
#[tauri::command]
pub fn pty_idle_cwd(state: State<PtyState>, id: String) -> Option<String> {
    let map = lock(&state);
    let pty = map.get(&id)?;
    let shell = pty.child.process_id()?;
    let front = pty.master.process_group_leader()?;
    drop(map);
    idle_cwd(front, shell)
}

/// `shell`'s folder when it is the program in front of its terminal (`front`).
fn idle_cwd(front: i32, shell: u32) -> Option<String> {
    (u32::try_from(front).ok()? == shell)
        .then(|| process_cwd(shell))
        .flatten()
}

#[derive(serde::Serialize, Clone, Debug, PartialEq, Eq)]
pub struct ListeningService {
    pub port: u16,
    pub pid: u32,
    pub name: String,
    /// The database an Odoo server was started on, when its command names one.
    pub database: Option<String>,
    /// Listens on the loopback of odev's sandbox: `port` is the one inside, which odev publishes
    /// on this computer under the same number or another (netguard.rs).
    pub sandboxed: bool,
}

/// Ports above this are Linux's ephemeral range (internal IPC sockets, not web services).
const EPHEMERAL_PORT_START: u16 = 32768;
/// Port used by odev's in-sandbox HTTP proxy relay (`common.netrelay`).
const NETRELAY_PORT: u16 = 3128;

/// Whether `args` run an Odoo server, by the name of the program: "odoo" is also in the path of
/// many a folder.
fn runs_odoo(args: &[String]) -> bool {
    args.iter()
        .take(4)
        .any(|a| matches!(a.rsplit('/').next(), Some("odoo-bin" | "odoo")))
}

/// The value of Odoo's `-d` / `--database` in `args`.
fn odoo_database(args: &[String]) -> Option<String> {
    let mut args = args.iter();
    let mut found = None;
    while let Some(arg) = args.next() {
        if arg == "-d" || arg == "--database" {
            found = args.next().cloned();
        } else if let Some(name) = arg.strip_prefix("--database=") {
            found = Some(name.to_string());
        }
    }
    found.filter(|name| !name.is_empty())
}

/// What a listening process is called in the list of services, and its database if it is an Odoo.
fn describe_service(args: &[String], comm: &str) -> (String, Option<String>) {
    if runs_odoo(args) {
        return ("odoo".to_string(), odoo_database(args));
    }
    (infer_service_name(&args.join(" "), comm), None)
}

fn infer_service_name(cmdline: &str, comm: &str) -> String {
    let lower = cmdline.to_ascii_lowercase();
    for (needle, label) in [
        ("personalos", "personalos"),
        ("vite", "vite"),
        ("next-server", "next"),
        ("uvicorn", "uvicorn"),
        ("gunicorn", "gunicorn"),
        ("flask", "flask"),
        ("manage.py", "django"),
        ("postgres", "postgres"),
    ] {
        if lower.contains(needle) {
            return label.to_string();
        }
    }
    let clean = comm.trim();
    if !clean.is_empty() {
        clean.to_string()
    } else {
        "service".to_string()
    }
}

#[cfg(target_os = "linux")]
fn process_args(pid: u32) -> Vec<String> {
    std::fs::read(format!("/proc/{pid}/cmdline"))
        .map(|b| {
            b.split(|c| *c == 0)
                .map(|part| String::from_utf8_lossy(part).into_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(not(target_os = "linux"))]
fn process_args(pid: u32) -> Vec<String> {
    std::process::Command::new("ps")
        .args(["-ww", "-o", "args=", "-p", &pid.to_string()])
        .output()
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .split_whitespace()
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn parse_proc_net_tcp(text: &str) -> Vec<(u16, u64)> {
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 10 || cols[3] != "0A" {
            continue;
        }
        let Some((_, hex_port)) = cols[1].rsplit_once(':') else {
            continue;
        };
        let (Ok(port), Ok(inode)) = (u16::from_str_radix(hex_port, 16), cols[9].parse::<u64>())
        else {
            continue;
        };
        if port > 0 && inode > 0 {
            out.push((port, inode));
        }
    }
    out
}

/// The process holding each socket open, by the socket's inode (unique across network namespaces).
#[cfg(target_os = "linux")]
fn socket_owners(pids: &[u32]) -> HashMap<u64, u32> {
    let mut owners = HashMap::new();
    for &pid in pids {
        let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
            continue;
        };
        for entry in fds.flatten() {
            let Ok(target) = std::fs::read_link(entry.path()) else {
                continue;
            };
            let inode = target
                .to_string_lossy()
                .strip_prefix("socket:[")
                .and_then(|x| x.strip_suffix(']'))
                .and_then(|x| x.parse::<u64>().ok());
            if let Some(inode) = inode {
                owners.entry(inode).or_insert(pid);
            }
        }
    }
    owners
}

/// The network tables to read for `pids`: this computer's, then one per sandbox with a network of
/// its own, through a process that is in it. With whether it is a sandbox's.
#[cfg(target_os = "linux")]
fn network_tables(pids: &[u32]) -> Vec<(String, bool)> {
    let namespace = |who: &str| std::fs::read_link(format!("/proc/{who}/ns/net")).ok();
    let mut seen = vec![namespace("self")];
    let mut tables = vec![("/proc/self/net".to_string(), false)];
    for pid in pids {
        let ns = namespace(&pid.to_string());
        if ns.is_some() && !seen.contains(&ns) {
            seen.push(ns);
            tables.push((format!("/proc/{pid}/net"), true));
        }
    }
    tables
}

#[cfg(target_os = "linux")]
fn listening_for_pids(pids: &[u32], comm_by_pid: &HashMap<u32, String>) -> Vec<ListeningService> {
    let owners = socket_owners(pids);
    if owners.is_empty() {
        return Vec::new();
    }
    let mut found: HashMap<(bool, u16), ListeningService> = HashMap::new();
    for (table, sandboxed) in network_tables(pids) {
        for file in ["tcp", "tcp6"] {
            let text = std::fs::read_to_string(format!("{table}/{file}")).unwrap_or_default();
            for (port, inode) in parse_proc_net_tcp(&text) {
                if port >= EPHEMERAL_PORT_START || port == NETRELAY_PORT {
                    continue;
                }
                let Some(&pid) = owners.get(&inode) else {
                    continue;
                };
                found.entry((sandboxed, port)).or_insert_with(|| {
                    let comm = comm_by_pid.get(&pid).map(String::as_str).unwrap_or("");
                    let (name, database) = describe_service(&process_args(pid), comm);
                    ListeningService {
                        port,
                        pid,
                        name,
                        database,
                        sandboxed,
                    }
                });
            }
        }
    }
    let mut services: Vec<ListeningService> = found.into_values().collect();
    services.sort_by_key(|s| (s.sandboxed, s.port));
    services
}

#[cfg(not(target_os = "linux"))]
fn listening_for_pids(pids: &[u32], comm_by_pid: &HashMap<u32, String>) -> Vec<ListeningService> {
    if pids.is_empty() {
        return Vec::new();
    }
    let pid_arg = pids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let Ok(out) = std::process::Command::new("lsof")
        .args(["-nP", "-a", "-p", &pid_arg, "-iTCP", "-sTCP:LISTEN", "-Fpn"])
        .output()
    else {
        return Vec::new();
    };
    let mut by_port: HashMap<u16, ListeningService> = HashMap::new();
    let mut cur_pid: u32 = 0;
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Some(p) = line.strip_prefix('p') {
            cur_pid = p.parse().unwrap_or(0);
        } else if let Some(n) = line.strip_prefix('n') {
            let Some((_, port_str)) = n.rsplit_once(':') else {
                continue;
            };
            let Ok(port) = port_str.parse::<u16>() else {
                continue;
            };
            if port == 0 || port >= EPHEMERAL_PORT_START || port == NETRELAY_PORT {
                continue;
            }
            let comm = comm_by_pid.get(&cur_pid).map(String::as_str).unwrap_or("");
            by_port.entry(port).or_insert_with(|| {
                let (name, database) = describe_service(&process_args(cur_pid), comm);
                ListeningService {
                    port,
                    pid: cur_pid,
                    name,
                    database,
                    sandboxed: false,
                }
            });
        }
    }
    let mut services: Vec<ListeningService> = by_port.into_values().collect();
    services.sort_by_key(|s| s.port);
    services
}

/// A service listening in the process tree of one terminal or chat.
#[derive(serde::Serialize, Clone, Debug)]
pub struct TerminalService {
    /// The terminal (conversation or task) or chat whose processes listen.
    pub id: String,
    #[serde(flatten)]
    pub service: ListeningService,
}

/// TCP services currently listening inside the process tree of every open terminal and chat, so that a
/// server started in one conversation stays reachable from the others. Off the main thread:
/// polled every few seconds, it starts `ps` once and reads `/proc` (`lsof` on macOS).
#[tauri::command]
pub async fn pty_listening_ports(
    state: State<'_, PtyState>,
) -> Result<Vec<TerminalService>, String> {
    let mut roots: Vec<(String, u32)> = lock(&state)
        .iter()
        .filter_map(|(id, pty)| Some((id.clone(), pty.child.process_id()?)))
        .collect();
    roots.extend(crate::chat::roots());
    if roots.is_empty() {
        return Ok(Vec::new());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let table = process_table();
        let comm_by_pid: HashMap<u32, String> =
            table.iter().map(|(p, _, c)| (*p, c.clone())).collect();
        roots
            .into_iter()
            .flat_map(|(id, root)| {
                let order = descendants(root, &table);
                listening_for_pids(&order, &comm_by_pid)
                    .into_iter()
                    .map(move |service| TerminalService {
                        id: id.clone(),
                        service,
                    })
            })
            .collect()
    })
    .await
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn idle_cwd_only_while_the_shell_waits_at_its_prompt() {
        let pair = native_pty_system().openpty(PtySize::default()).unwrap();
        let mut cmd = CommandBuilder::new("sh");
        cmd.cwd("/");
        let mut child = pair.slave.spawn_command(cmd).unwrap();
        let shell = child.process_id().unwrap();
        let mut input = pair.master.take_writer().unwrap();
        let front = |m: &(dyn MasterPty + Send)| m.process_group_leader().unwrap_or(-1);
        let wait = || std::thread::sleep(std::time::Duration::from_millis(400));
        wait();
        assert_eq!(
            idle_cwd(front(pair.master.as_ref()), shell).as_deref(),
            Some("/")
        );
        input.write_all(b"sleep 5\n").unwrap();
        wait();
        assert_eq!(idle_cwd(front(pair.master.as_ref()), shell), None);
        let _ = child.kill();
    }

    #[test]
    fn a_character_cut_between_chunks_is_kept_whole() {
        let mut pending = Vec::new();
        let e = "é".as_bytes();
        assert_eq!(utf8_text(&mut pending, &[b'a', e[0]]), "a");
        assert_eq!(utf8_text(&mut pending, &[e[1], b'b']), "éb");
        assert!(pending.is_empty());
        assert_eq!(utf8_text(&mut pending, &[0xff, b'c']), "\u{FFFD}c");
    }

    #[test]
    fn descendants_come_breadth_first() {
        let p = |pid, ppid| (pid, ppid, String::new());
        let table = [p(1, 0), p(10, 1), p(11, 1), p(20, 10), p(30, 99)];
        assert_eq!(descendants(1, &table), vec![1, 10, 11, 20]);
        assert_eq!(descendants(30, &table), vec![30]);
    }

    #[test]
    fn agent_pid_ignores_setup_helpers_and_picks_shallowest_agent() {
        let p = |pid, ppid, comm: &str| (pid, ppid, comm.to_string());
        // While odev ai is still bootstrapping ephemeral PostgreSQL, no agent runs yet.
        let booting = [p(1, 0, "zsh"), p(10, 1, "python3"), p(20, 10, "postgres")];
        assert_eq!(agent_pid(1, &booting), None);

        // Once the agent runs, prefer it over any child node/helper process it spawns.
        let running = [
            p(1, 0, "zsh"),
            p(10, 1, "python3"),
            p(20, 10, "postgres"),
            p(21, 10, "bwrap"),
            p(30, 21, "agy"),
            p(40, 30, "node"),
        ];
        assert_eq!(agent_pid(1, &running), Some(30));
    }

    #[test]
    fn yolo_is_spotted_in_any_form() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(asks_yolo(&args(&["ai", "-f", "-y"])));
        assert!(asks_yolo(&args(&["ai", "--yolo"])));
        assert!(!asks_yolo(&args(&["ai", "-f", "--resume", "x"])));
        assert!(asks_yolo(&args(&["update", "-y"])));
        assert!(asks_yolo(&args(&["ai", "-fy"])));
        assert!(asks_yolo(&args(&["ai", "-H"])));
        assert!(asks_yolo(&args(&["ai", "--headless"])));
        assert!(asks_yolo(&args(&["analysis", "--yolo=1"])));
        assert!(!asks_yolo(&args(&["ai", "-f", "--", "-y"])));
        assert!(!asks_yolo(&args(&[
            "ai", "--model", "sonnet", "-d", "/my-yard"
        ])));
        assert!(!asks_yolo(&args(&["history"])));
    }

    #[test]
    fn a_task_paste_is_marked_as_from_odesk() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let line = odev_command(args(&["analysis", "--paste", "--cli", "claude"])).unwrap();
        assert_eq!(line, "ODESK_PASTE=1 odev analysis --paste --cli claude");
        assert_eq!(odev_command(args(&["history"])).unwrap(), "odev history");
    }

    #[test]
    fn infers_known_service_names() {
        assert_eq!(
            infer_service_name("uvicorn personalos.app:app --port 8000", "uvicorn"),
            "personalos"
        );
        assert_eq!(
            infer_service_name("node /app/node_modules/.bin/vite", "node"),
            "vite"
        );
        assert_eq!(infer_service_name("ruby server.rb", "ruby"), "ruby");
    }

    #[test]
    fn an_odoo_is_named_with_its_database() {
        let of = |cmd: &str| {
            let args: Vec<String> = cmd.split(' ').map(str::to_string).collect();
            let (name, database) = describe_service(&args, "python3");
            (name, database.unwrap_or_default())
        };
        let odoo = |db: &str| ("odoo".to_string(), db.to_string());
        assert_eq!(of("python3 /opt/odoo/odoo-bin -d shop"), odoo("shop"));
        assert_eq!(of("/usr/bin/odoo --database=shop -u sale"), odoo("shop"));
        assert_eq!(of("python3 odoo-bin --database shop"), odoo("shop"));
        assert_eq!(of("python3 odoo-bin -c odoo.conf"), odoo(""));
        // A program in a folder called odoo is no Odoo server.
        assert_eq!(of("python3 /home/me/odoo/tool.py -d x").0, "python3");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_listening_port_is_found_with_its_process() {
        // Below the ephemeral range, where the ports of services are looked for.
        let (port, _server) = (20000..20100)
            .find_map(|p| Some((p, std::net::TcpListener::bind(("127.0.0.1", p)).ok()?)))
            .unwrap();
        let me = std::process::id();
        let found = listening_for_pids(&[me], &HashMap::from([(me, "tests".to_string())]));
        let service = found.iter().find(|s| s.port == port).unwrap();
        assert_eq!((service.pid, service.sandboxed), (me, false));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn parses_proc_net_tcp_listening_sockets() {
        let sample = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1F85 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 12345 1 0000000000000000 100 0 0 10 0
   1: 0100007F:0050 0100007F:9999 01 00000000:00000000 00:00000000 00000000  1000        0 99999 1 0000000000000000 100 0 0 10 0
";
        assert_eq!(parse_proc_net_tcp(sample), vec![(8069, 12345)]);
    }
}
