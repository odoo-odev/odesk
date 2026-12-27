//! Checks of what odev and Odoo need on the machine, a debug report to paste in a
//! ticket, and the short versions shown in the status bar.
//!
//! Every probe goes through the user's login shell (`$SHELL -lc`), like the terminals,
//! with no stdin and a timeout, and the probes run in parallel threads, odev's one at a time.

use crate::config::{odev_cfg_path, parse_cfg, HIDDEN_SECTIONS};
use crate::wkhtmltopdf;
use serde::Serialize;
use std::collections::HashMap;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{mpsc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(6);
const DESK_VERSION: &str = env!("CARGO_PKG_VERSION");

// ---------------------------------------------------------------- running commands

pub(crate) struct Out {
    /// Exit code, `None` when killed after the timeout or not started.
    pub(crate) code: Option<i32>,
    /// stdout then stderr, without ANSI escapes.
    pub(crate) text: String,
}

impl Out {
    pub(crate) fn ok(&self) -> bool {
        self.code == Some(0)
    }

    /// Exit code 127: the shell did not find the command.
    fn not_found(&self) -> bool {
        self.code == Some(127)
    }

    /// Line carrying the version, else the first one: wrappers (odev's `claude`) may log
    /// something before it.
    fn version_line(&self) -> String {
        self.text
            .lines()
            .map(str::trim)
            .find(|l| version_of(l).is_some())
            .map(str::to_string)
            .unwrap_or_else(|| self.first_line())
    }

    fn first_line(&self) -> String {
        self.text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or_default()
            .to_string()
    }

    /// What went wrong, in a few words.
    fn failure(&self) -> String {
        match self.code {
            Some(127) => "not found in PATH".into(),
            _ => match self.first_line() {
                l if l.is_empty() => format!("failed (code {})", self.code.unwrap_or(-1)),
                l => l,
            },
        }
    }
}

pub(crate) fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    for c in chars.by_ref() {
                        if c == '\x07' || c == '\\' {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

fn drain(mut pipe: impl Read + Send + 'static) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = pipe.read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    rx
}

/// Run `cmd` with `$SHELL -lc`, stdin closed, killed with its whole process group
/// after [`TIMEOUT`].
fn run(cmd: &str) -> Out {
    run_with(cmd, TIMEOUT)
}

/// [`run`] with its own timeout.
pub(crate) fn run_with(cmd: &str, timeout: Duration) -> Out {
    run_in(cmd, timeout, None)
}

fn login_shell() -> String {
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())
}

/// Held while a quick odev command runs. Every odev start rewrites odev.cfg in place, so two at
/// once can break the file, or read it empty and put the defaults back over the user's settings.
static ODEV_TURN: Mutex<()> = Mutex::new(());

/// Whether `cmd` is an odev command that answers in seconds. `odev ai --headless` and the secret
/// scan last minutes: the checks do not wait for them.
fn is_quick_odev(cmd: &str) -> bool {
    let cmd = cmd.trim_start_matches("ODEV_NON_INTERACTIVE=1 ");
    ["odev version", "odev ai-token "]
        .iter()
        .any(|quick| cmd.starts_with(quick))
}

fn odev_turn(cmd: &str) -> Option<MutexGuard<'static, ()>> {
    is_quick_odev(cmd).then(|| ODEV_TURN.lock().unwrap_or_else(|e| e.into_inner()))
}

/// [`run_with`] in the folder `cwd`.
pub(crate) fn run_in(cmd: &str, timeout: Duration, cwd: Option<&Path>) -> Out {
    run_fed(cmd, timeout, cwd, None)
}

/// [`run_in`], with `input` on the command's stdin.
pub(crate) fn run_fed(
    cmd: &str,
    timeout: Duration,
    cwd: Option<&Path>,
    input: Option<String>,
) -> Out {
    // Before the deadline is set: waiting for one's turn does not count as running.
    let _turn = odev_turn(cmd);
    let shell = login_shell();
    let script = crate::login_shell_script(&shell, cmd);
    let mut command = Command::new(shell);
    command
        .args(["-lc", &script])
        .stdin(match input {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("NO_COLOR", "1")
        .process_group(0);
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    let spawned = command.spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            return Out {
                code: None,
                text: e.to_string(),
            }
        }
    };
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        thread::spawn(move || {
            use std::io::Write;
            let _ = stdin.write_all(text.as_bytes());
        });
    }
    let out = child.stdout.take().map(drain);
    let err = child.stderr.take().map(drain);

    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(15)),
            _ => {
                // SAFETY: plain syscall on the group created for this child.
                unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
                let _ = child.kill();
                let _ = child.wait();
                timed_out = true;
                break None;
            }
        }
    };

    let mut bytes = Vec::new();
    for rx in [out, err].into_iter().flatten() {
        // A grandchild that left the group may keep the pipe open: don't wait for it.
        if let Ok(b) = rx.recv_timeout(Duration::from_millis(300)) {
            bytes.extend(b);
        }
    }
    let text = strip_ansi(&String::from_utf8_lossy(&bytes))
        .trim()
        .to_string();
    if timed_out {
        return Out {
            code,
            text: format!("timed out ({} s)", timeout.as_secs()),
        };
    }
    Out { code, text }
}

/// Run every `(key, command)` at once.
fn run_all<'a>(cmds: &[(&'a str, String)]) -> HashMap<&'a str, Out> {
    thread::scope(|s| {
        let handles: Vec<_> = cmds
            .iter()
            .map(|(k, c)| (*k, s.spawn(move || run(c))))
            .collect();
        handles
            .into_iter()
            .map(|(k, h)| {
                (
                    k,
                    h.join().unwrap_or(Out {
                        code: None,
                        text: String::new(),
                    }),
                )
            })
            .collect()
    })
}

/// First version-looking token: `Python 3.13.1` → `3.13.1`, `v22.1.0` → `22.1.0`.
pub(crate) fn version_of(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|t| {
            t.trim_start_matches(['v', '('])
                .trim_end_matches([',', ')', ';', '.'])
        })
        .find(|t| t.starts_with(|c: char| c.is_ascii_digit()) && t.contains('.'))
        .map(str::to_string)
}

/// Line of `odev version` carrying the version, without the `[i]` log prefix.
pub(crate) fn odev_line(out: &Out) -> Option<String> {
    out.text
        .lines()
        .map(|l| l.trim().trim_start_matches("[i]").trim())
        .find(|l| l.contains("version"))
        .map(str::to_string)
}

/// Start `command` with `$SHELL -lc` in its own session, detached from the app: no
/// stdin or output, never waited for (a thread reaps it). In `cwd` when it is a folder.
fn spawn_detached(command: &str, cwd: Option<&str>) -> Result<(), String> {
    let shell = login_shell();
    let script = crate::login_shell_script(&shell, command);
    let mut cmd = Command::new(shell);
    cmd.args(["-lc", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(dir) = cwd.map(Path::new).filter(|d| d.is_dir()) {
        cmd.current_dir(dir);
    }
    // SAFETY: setsid is async-signal-safe; it only fails if already a group leader,
    // which a freshly forked child is not.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start {command}: {e}"))?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Start the user's command for a folder (`kind`: `editor`, `folder`), e.g. `code {dir}`, and
/// leave it running on its own: its template, allowed once by the user, filled with `vals`,
/// shell-quoted (see [`crate::trust`]). The command line run is returned.
#[tauri::command]
pub async fn open_detached(
    app: tauri::AppHandle,
    kind: String,
    template: String,
    vals: std::collections::HashMap<String, String>,
    cwd: Option<String>,
    lang: Option<String>,
) -> Result<String, String> {
    let kind = match kind.as_str() {
        "editor" => "editor",
        _ => "folder",
    };
    let command = crate::trust::approved_async(app, kind, template, vals, lang).await?;
    spawn_detached(&command, cwd.as_deref())?;
    Ok(command)
}

/// `file://` URI of an absolute path, bytes outside the unreserved set percent-encoded.
fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The deepest existing folder or file of `path` (a deleted file shows its folder).
fn existing_ancestor(path: &Path) -> Option<std::path::PathBuf> {
    path.ancestors().find(|p| p.exists()).map(Path::to_path_buf)
}

/// Show `path` in the file manager: a folder is opened, a file is selected in its folder
/// (Finder `open -R`; on Linux the FileManager1 D-Bus call Nautilus, Dolphin, Nemo… answer,
/// else the folder is opened with xdg-open).
#[tauri::command]
pub fn reveal_path(path: String) -> Result<(), String> {
    let target = existing_ancestor(Path::new(&path)).ok_or("This path does not exist.")?;
    let spawn = |prog: &str, args: &[&std::ffi::OsStr]| {
        Command::new(prog)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("{prog}: {e}"))
    };
    if cfg!(target_os = "macos") {
        // A folder is opened, unless Finder would start it: an .app (or any other bundle,
        // all named with an extension) is a folder, and one the AI wrote would run.
        let opened = target.is_dir() && target.extension().is_none();
        let flag = std::ffi::OsStr::new(if opened { "" } else { "-R" });
        let args: Vec<&std::ffi::OsStr> = [flag, target.as_os_str()]
            .into_iter()
            .filter(|a| !a.is_empty())
            .collect();
        return spawn("open", &args);
    }
    if target.is_file() {
        let item = format!("array:string:{}", file_uri(&target));
        let shown = Command::new("dbus-send")
            .args([
                "--session",
                "--dest=org.freedesktop.FileManager1",
                "--type=method_call",
                "/org/freedesktop/FileManager1",
                "org.freedesktop.FileManager1.ShowItems",
                &item,
                "string:",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if shown {
            return Ok(());
        }
    }
    let dir = if target.is_dir() {
        target.as_path()
    } else {
        target.parent().unwrap_or(&target)
    };
    spawn("xdg-open", &[dir.as_os_str()])
}

/// A file or folder named in a text, and whether it is a folder.
#[derive(serde::Serialize, Debug, PartialEq)]
pub struct Located {
    path: String,
    folder: bool,
}

/// The file or folder a selected text names: a full path, one from the home folder (`~/`), or one
/// from the first of `dirs` that has it. Only says whether it is there, nothing is read.
#[tauri::command]
pub async fn locate_path(path: String, dirs: Vec<String>) -> Option<Located> {
    tauri::async_runtime::spawn_blocking(move || locate(&path, &dirs, dirs::home_dir().as_deref()))
        .await
        .ok()
        .flatten()
}

fn locate(path: &str, dirs: &[String], home: Option<&Path>) -> Option<Located> {
    if path.is_empty() {
        return None;
    }
    let candidates: Vec<std::path::PathBuf> = match path.strip_prefix("~/") {
        Some(rest) => vec![home?.join(rest)],
        None if path.starts_with('/') => vec![path.into()],
        None => dirs.iter().map(|d| Path::new(d).join(path)).collect(),
    };
    let found = candidates.into_iter().find(|p| p.exists())?;
    Some(Located {
        folder: found.is_dir(),
        // Without the "./" it may be written with.
        path: found
            .components()
            .collect::<std::path::PathBuf>()
            .to_str()?
            .to_string(),
    })
}

/// A plain address: nothing that would add a subject, a text or a file to the message.
fn is_mail_address(s: &str) -> bool {
    let word = |s: &str, extra: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
    };
    s.split_once('@')
        .is_some_and(|(name, host)| word(name, "._%+-") && word(host, ".-") && host.contains('.'))
}

/// A new message to `address`, in the user's mail app.
#[tauri::command]
pub fn open_mail(address: String) -> Result<(), String> {
    if !is_mail_address(&address) {
        return Err(format!("Not an e-mail address: {address}"));
    }
    open_url_with(format!("mailto:{address}"), None)
}

fn split_browser_cmd(raw: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in raw.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !cur.is_empty() {
                    parts.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts
}

/// Open an http(s) link in the configured browser, or the system default when `browser` is
/// empty. The configured browser runs once the user allowed its command (see [`crate::trust`]).
#[tauri::command]
pub async fn open_url(
    app: tauri::AppHandle,
    url: String,
    browser: Option<String>,
    lang: Option<String>,
) -> Result<(), String> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://"))
        || url.chars().any(char::is_whitespace)
    {
        return Err(format!("Not a web link: {url}"));
    }
    open_in_browser(app, url, browser, lang).await
}

/// Open `url`, already checked by the caller, as [`open_url`] does.
pub(crate) async fn open_in_browser(
    app: tauri::AppHandle,
    url: String,
    browser: Option<String>,
    lang: Option<String>,
) -> Result<(), String> {
    let custom = browser.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if let Some(template) = custom {
        let vals = std::collections::HashMap::new();
        crate::trust::approved_async(app, "browser", template.to_string(), vals, lang).await?;
    }
    open_url_with(url, browser)
}

fn open_url_with(url: String, browser: Option<String>) -> Result<(), String> {
    let custom = browser.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if let Some(cmd_str) = custom {
        let parts = split_browser_cmd(cmd_str);
        if let Some((prog, rest)) = parts.split_first() {
            let mut has_placeholder = false;
            let mut args: Vec<String> = rest
                .iter()
                .map(|a| {
                    if a.contains("{url}") {
                        has_placeholder = true;
                        a.replace("{url}", &url)
                    } else {
                        a.clone()
                    }
                })
                .collect();
            if !has_placeholder {
                args.push(url);
            }
            return Command::new(prog)
                .args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("{prog}: {e}"));
        }
    }
    let prog = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Command::new(prog)
        .arg(&url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("{prog}: {e}"))
}

/// Put `text` on the system clipboard, for the copies the webview refuses (one asked by the
/// program in a terminal, OSC 52, comes with no click): on Linux through GTK, else pbcopy,
/// wl-copy, xclip or xsel. Async, as every clipboard command here: a sync command runs on the
/// main thread, which also answers the clipboard requests for what the app itself copied.
#[tauri::command]
pub async fn copy_text(app: tauri::AppHandle, text: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(target_os = "linux")]
        if gtk_copy(&app, text.clone()) {
            return Ok(());
        }
        #[cfg(not(target_os = "linux"))]
        let _ = app;
        copy_text_sync(text)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The text on GTK's clipboard, as Odesk's own window. On GNOME, wl-copy opens a window of its
/// own to set it, which takes the keyboard focus from Odesk until a click (see [`gtk_clip`]).
#[cfg(target_os = "linux")]
fn gtk_copy(app: &tauri::AppHandle, text: String) -> bool {
    let (tx, rx) = mpsc::channel::<()>();
    let asked = app.run_on_main_thread(move || {
        let board = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
        // Not `store()`: it spins a nested main loop under Tauri's, as `wait_for_*` would.
        board.set_text(&text);
        let _ = tx.send(());
    });
    asked.is_ok() && rx.recv_timeout(CLIP_TIMEOUT).is_ok()
}

fn copy_text_sync(text: String) -> Result<(), String> {
    use std::io::Write;
    let tools: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else {
        &[
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
        ]
    };
    for (prog, args) in tools {
        let Ok(mut child) = Command::new(prog)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };
        let written = child
            .stdin
            .take()
            .is_some_and(|mut i| i.write_all(text.as_bytes()).is_ok());
        // wl-copy and xclip stay in the background to serve the clipboard: don't wait for them.
        thread::spawn(move || child.wait());
        if written {
            return Ok(());
        }
    }
    Err("No clipboard tool found (wl-copy, xclip or xsel).".into())
}

/// What the terminal's Paste menu pastes: the clipboard's text, or `image` when it holds an
/// image and no text (a screenshot), which the terminal hands over as Ctrl+V: Claude Code
/// reads the image from the clipboard itself, as when Ctrl+V is typed.
#[derive(Serialize)]
pub struct Clip {
    text: String,
    image: bool,
}

/// How long a clipboard tool may take: the clipboard's owner answers it, and one that never
/// does (a hung app) would leave the Paste menu waiting forever.
pub(crate) const CLIP_TIMEOUT: Duration = Duration::from_secs(3);

/// Standard output of a clipboard tool, None when it is missing, fails or times out.
pub(crate) fn clip_output(prog: &str, args: &[&str]) -> Option<Vec<u8>> {
    let mut child = Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let out = drain(child.stdout.take()?);
    let deadline = Instant::now() + CLIP_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            _ => return None,
        }
    }
    out.recv_timeout(Duration::from_millis(300)).ok()
}

/// Whether the clipboard types listed (one per line) hold text, and an image.
fn clip_kinds(types: &str) -> (bool, bool) {
    let types: Vec<&str> = types.lines().map(str::trim).collect();
    let text = types.iter().any(|t| {
        t.starts_with("text/plain") || matches!(*t, "UTF8_STRING" | "STRING" | "TEXT" | "text")
    });
    let image = types.iter().any(|t| t.starts_with("image/"));
    (text, image)
}

/// The clipboard for the terminal's Paste menu (see [`Clip`]): on Linux GTK's, read from
/// inside Odesk; else pbpaste, wl-paste, xclip or xsel. Only text is read, never an image's
/// bytes, which came out as garbage text.
#[tauri::command]
pub async fn paste_text(app: tauri::AppHandle) -> Result<Clip, String> {
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(target_os = "linux")]
        if let Some(clip) = gtk_clip(&app) {
            return Ok(clip);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = app;
        paste_text_sync()
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The files copied in the file manager, as absolute paths. The webview hands a paste of files
/// over as nameless `File`s and hides their paths: GTK reads them from inside Odesk, as
/// [`gtk_clip`] does. Empty elsewhere and when the clipboard holds no file.
#[tauri::command]
pub async fn pasted_files(app: tauri::AppHandle) -> Vec<String> {
    #[cfg(target_os = "linux")]
    {
        let (tx, rx) = mpsc::channel::<Vec<String>>();
        let asked = app.run_on_main_thread(move || {
            gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD).request_uris(move |_, uris| {
                let _ = tx.send(uris.iter().filter_map(|u| file_uri_path(u)).collect());
            });
        });
        if asked.is_ok() {
            let wait = tauri::async_runtime::spawn_blocking(move || rx.recv_timeout(CLIP_TIMEOUT));
            return wait.await.ok().and_then(Result::ok).unwrap_or_default();
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = app;
    Vec::new()
}

/// The local path a `file://` URI names; none for any other URI.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn file_uri_path(uri: &str) -> Option<String> {
    let path = crate::agents::percent_decode(uri.trim().strip_prefix("file://")?);
    path.starts_with('/').then_some(path)
}

/// The clipboard as GTK sees it. On GNOME, wl-paste opens a window of its own to read it,
/// which takes the keyboard focus from Odesk until a click: GTK reads it as Odesk's own
/// window, which keeps the focus. Asked on the main thread, where GTK lives, with callbacks
/// rather than its `wait_for_*`, which would spin a nested main loop under Tauri's.
#[cfg(target_os = "linux")]
fn gtk_clip(app: &tauri::AppHandle) -> Option<Clip> {
    let (tx, rx) = std::sync::mpsc::channel::<Clip>();
    app.run_on_main_thread(move || {
        let board = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
        let targets = gtk::gdk::Atom::intern("TARGETS");
        board.request_contents(&targets, move |board, data| {
            // A screenshot is an image only, which Claude Code reads itself (see Clip).
            let image = data.targets_include_image(false);
            board.request_text(move |_, text| {
                let text = text.unwrap_or_default().to_string();
                let _ = tx.send(Clip {
                    image: image && text.is_empty(),
                    text,
                });
            });
        });
    })
    .ok()?;
    rx.recv_timeout(CLIP_TIMEOUT).ok()
}

/// The biggest image file put on the clipboard (see [`clip_image_file`]).
const IMAGE_FILE_MAX: u64 = 30 * 1024 * 1024;

/// The image file a pasted text names, when it is one: a single absolute path or `file://` URI
/// to an existing picture, as the file manager or an image viewer copies it.
fn image_file(text: &str) -> Option<std::path::PathBuf> {
    let text = text.trim();
    if text.contains('\n') {
        return None;
    }
    let path = match text.strip_prefix("file://") {
        Some(rest) => crate::agents::percent_decode(rest),
        None => text.to_owned(),
    };
    let path = std::path::PathBuf::from(path);
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let meta = std::fs::metadata(&path).ok()?;
    (path.is_absolute()
        && matches!(
            ext.as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
        )
        && meta.is_file()
        && meta.len() <= IMAGE_FILE_MAX)
        .then_some(path)
}

/// A copied image file pastes as its path, which the agent cannot open: it runs where the
/// user's own folders are not. When `text` names one, the image itself goes on the clipboard,
/// as a screenshot would, and the terminal hands it over as Ctrl+V. True when it did.
#[tauri::command]
pub async fn clip_image_file(app: tauri::AppHandle, text: String) -> Result<bool, String> {
    let Some(path) = image_file(&text) else {
        return Ok(false);
    };
    #[cfg(target_os = "linux")]
    {
        let (tx, rx) = mpsc::channel::<bool>();
        app.run_on_main_thread(move || {
            let done = gtk::gdk_pixbuf::Pixbuf::from_file(&path).is_ok_and(|image| {
                gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD).set_image(&image);
                true
            });
            let _ = tx.send(done);
        })
        .map_err(|e| e.to_string())?;
        Ok(rx.recv_timeout(CLIP_TIMEOUT).unwrap_or(false))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (app, path);
        Ok(false)
    }
}

fn paste_text_sync() -> Result<Clip, String> {
    let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
    if cfg!(target_os = "macos") {
        let out = clip_output("pbpaste", &[]).ok_or("pbpaste failed")?;
        // pbpaste gives nothing for an image: Ctrl+V lets Claude Code look for one.
        return Ok(Clip {
            image: out.is_empty(),
            text: text(out),
        });
    }
    let listers: &[(&str, &[&str], &[&str])] = &[
        (
            "wl-paste",
            &["--list-types"],
            &["--no-newline", "--type", "text/plain;charset=utf-8"],
        ),
        (
            "xclip",
            &["-selection", "clipboard", "-t", "TARGETS", "-o"],
            &["-selection", "clipboard", "-t", "UTF8_STRING", "-o"],
        ),
    ];
    for (prog, list, read) in listers {
        let Some(types) = clip_output(prog, list) else {
            continue;
        };
        let (has_text, has_image) = clip_kinds(&String::from_utf8_lossy(&types));
        if !has_text {
            return Ok(Clip {
                text: String::new(),
                image: has_image,
            });
        }
        // Some apps offer text/plain without the charset: then the plain one.
        let out = clip_output(prog, read)
            .or_else(|| {
                (*prog == "wl-paste")
                    .then(|| clip_output(prog, &["--no-newline", "--type", "text/plain"]))
                    .flatten()
            })
            .ok_or_else(|| format!("{prog} failed"))?;
        return Ok(Clip {
            text: text(out),
            image: false,
        });
    }
    // xsel lists no types: text only.
    clip_output("xsel", &["--clipboard", "--output"])
        .map(|out| Clip {
            text: text(out),
            image: false,
        })
        .ok_or_else(|| "No clipboard tool found (wl-paste, xclip or xsel).".into())
}

// ---------------------------------------------------------------- OS

#[derive(Serialize, Clone)]
pub struct OsInfo {
    family: String,
    id: String,
    name: String,
    version: String,
    pkg_manager: Option<String>,
}

fn os_release() -> HashMap<String, String> {
    std::fs::read_to_string("/etc/os-release")
        .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().trim_matches('"').to_string()))
        .collect()
}

fn detect_os() -> OsInfo {
    if cfg!(target_os = "macos") {
        let version = run("sw_vers -productVersion").first_line();
        return OsInfo {
            family: "macos".into(),
            id: "macos".into(),
            name: format!("macOS {version}").trim().to_string(),
            version,
            pkg_manager: Some("brew".into()),
        };
    }
    let rel = os_release();
    let get = |k: &str| rel.get(k).cloned().unwrap_or_default();
    let id = get("ID");
    let like = format!("{id} {}", get("ID_LIKE"));
    let pkg_manager = like.split_whitespace().find_map(|t| match t {
        "fedora" | "rhel" | "centos" => Some("dnf"),
        "debian" | "ubuntu" => Some("apt"),
        "arch" => Some("pacman"),
        t if t.contains("suse") => Some("zypper"),
        _ => None,
    });
    let version = get("VERSION_ID");
    let name = match get("NAME") {
        n if n.is_empty() => get("PRETTY_NAME"),
        n => format!("{n} {version}").trim().to_string(),
    };
    OsInfo {
        family: if cfg!(target_os = "linux") {
            "linux"
        } else {
            "other"
        }
        .into(),
        id,
        name,
        version,
        pkg_manager: pkg_manager.map(str::to_string),
    }
}

// ---------------------------------------------------------------- checks

#[derive(Serialize, Clone)]
pub struct Check {
    id: String,
    label: String,
    category: String,
    ok: bool,
    detail: String,
    fix: Option<String>,
}

#[derive(Serialize, Clone)]
pub struct SystemCheck {
    os: OsInfo,
    checks: Vec<Check>,
    fix_all: Option<String>,
}

const TOOLS: &str = "Tools";
const POSTGRES: &str = "PostgreSQL";
const LIBS: &str = "System libraries";
const ODEV: &str = "Odev & Claude";

/// Package managers, in the column order of [`PACKAGES`].
const MANAGERS: [&str; 5] = ["dnf", "apt", "pacman", "zypper", "brew"];

/// Packages providing each item, per package manager (space-separated, "" = none).
#[rustfmt::skip]
const PACKAGES: &[(&str, [&str; 5])] = &[
    //                  dnf                    apt                  pacman               zypper                       brew
    ("python3",        ["python3",             "python3",           "python",            "python3",                   "python"]),
    ("venv",           ["python3",             "python3-venv",      "python",            "python3",                   "python"]),
    ("virtualenv",     ["python3-virtualenv",  "python3-virtualenv","python-virtualenv", "python3-virtualenv",        "virtualenv"]),
    ("git",            ["git",                 "git",               "git",               "git",                       "git"]),
    ("curl",           ["curl",                "curl",              "curl",              "curl",                      "curl"]),
    ("gitleaks",       ["",                    "",                  "gitleaks",          "",                          "gitleaks"]),
    // node and rtlcss: npm is a supply-chain risk, so they are reported but never installed.
    ("psql",           ["postgresql",          "postgresql-client", "postgresql",        "postgresql",                "postgresql@16"]),
    ("pg_server",      ["postgresql-server",   "postgresql",        "postgresql",        "postgresql-server",         "postgresql@16"]),
    // apt and zypper name it after the server's major version: see `Ctx::pgvector_fix`.
    ("pgvector",       ["pgvector",            "",                  "pgvector",          "",                          ""]),
    ("cc",             ["gcc",                 "build-essential",   "base-devel",        "gcc",                       ""]),
    ("python_headers", ["python3-devel",       "python3-dev",       "python",            "python3-devel",             "python"]),
    ("libpq",          ["libpq-devel",         "libpq-dev",         "postgresql-libs",   "postgresql-devel",          "libpq"]),
    ("libxml2",        ["libxml2-devel",       "libxml2-dev",       "libxml2",           "libxml2-devel",             "libxml2"]),
    ("libxslt",        ["libxslt-devel",       "libxslt1-dev",      "libxslt",           "libxslt-devel",             "libxslt"]),
    ("ldap",           ["openldap-devel",      "libldap2-dev",      "libldap",           "openldap2-devel",           "openldap"]),
    ("sasl",           ["cyrus-sasl-devel",    "libsasl2-dev",      "libsasl",           "cyrus-sasl-devel",          "cyrus-sasl"]),
    ("libjpeg",        ["libjpeg-turbo-devel", "libjpeg-dev",       "libjpeg-turbo",     "libjpeg8-devel",            "jpeg-turbo"]),
    ("gh",             ["gh",                  "gh",                "github-cli",        "gh",                        "gh"]),
    ("rclone",         ["rclone",              "rclone",            "rclone",            "rclone",                    "rclone"]),
    // Linux: what builds it (see `WHISPER_COMMIT`), no distribution ships the program reliably.
    ("whisper",        ["git cmake gcc-c++ make", "git cmake g++ make", "git cmake gcc make", "git cmake gcc-c++ make", "whisper-cpp"]),
];

/// Packages providing `item` for a package manager.
fn packages(item: &str, pm: &str) -> Vec<&'static str> {
    let Some(col) = MANAGERS.iter().position(|m| *m == pm) else {
        return vec![];
    };
    PACKAGES
        .iter()
        .find(|(name, _)| *name == item)
        .map(|(_, cols)| cols[col].split_whitespace().collect())
        .unwrap_or_default()
}

fn install_cmd(pm: &str, pkgs: &[&str]) -> Option<String> {
    let base = match pm {
        "dnf" => "sudo dnf install -y",
        "apt" => "sudo apt install -y",
        "pacman" => "sudo pacman -S --needed --noconfirm",
        "zypper" => "sudo zypper install -y",
        "brew" => "brew install",
        _ => return None,
    };
    (!pkgs.is_empty()).then(|| format!("{base} {}", pkgs.join(" ")))
}

/// Official odev install (README), idempotent: pulls when already cloned. The script run is the
/// one of a given commit, which git checks by its hash: a change to it is never run unseen.
pub(crate) const ODEV_INSTALL: &str = "test -d ~/odoo/repositories/odoo-odev/odev/.git \
     && git -C ~/odoo/repositories/odoo-odev/odev pull --ff-only \
     || git clone https://github.com/odoo-odev/odev.git ~/odoo/repositories/odoo-odev/odev \
     && cd ~/odoo/repositories/odoo-odev/odev \
     && (d=$(mktemp -d) && trap 'rm -rf \"$d\"' EXIT \
     && git show 0c67cfc43bcae32c07df56604c5810e92b2b7f1c:install.sh > \"$d/install.sh\" \
     && bash \"$d/install.sh\")";

/// The Claude Code release first installed, with the SHA-256 of its program per platform (from
/// its `manifest.json`): that program then installs and updates the current one itself, as with
/// Anthropic's install script, which changes and cannot be pinned. Bump them together.
const CLAUDE_VERSION: &str = "2.1.352";
const CLAUDE_SHA256: &[(&str, &str, &str)] = &[
    (
        "linux",
        "x86_64",
        "8bc94a846d365351c589c3e249b3c15de0f4fa7b17e32b903ad137d9cfdfa2fa",
    ),
    (
        "linux",
        "aarch64",
        "c8cb45c2b0d99c8ff8c8d5c82bee3164a367da500de74635afb656278edf8588",
    ),
    (
        "macos",
        "x86_64",
        "172c1ec0299008064dc4247800cdfa93099a24d820832b159ca30295f8e4bdc0",
    ),
    (
        "macos",
        "aarch64",
        "366bea1a9845844a54b928f99fb746a1c1924c3eaceac684b9f601e7a65d5148",
    ),
];

fn claude_install(os: &str, arch: &str) -> Option<String> {
    let (.., sha) = CLAUDE_SHA256
        .iter()
        .find(|(o, a, _)| (*o, *a) == (os, arch))?;
    let os = if os == "macos" { "darwin" } else { os };
    let arch = if arch == "x86_64" { "x64" } else { "arm64" };
    // Not in /tmp, where some systems run no program.
    Some(format!(
        "(mkdir -p ~/.claude/downloads && d=$(mktemp -d ~/.claude/downloads/odesk.XXXXXX) \
         && trap 'rm -rf \"$d\"' EXIT && f=\"$d/claude\" \
         && curl -fL --progress-bar -o \"$f\" \
         https://downloads.claude.ai/claude-code-releases/{CLAUDE_VERSION}/{os}-{arch}/claude \
         && echo \"{sha}  $f\" | {{ sha256sum -c - 2>/dev/null || shasum -a 256 -c -; }} \
         && chmod +x \"$f\" && \"$f\" install)"
    ))
}

/// rtk's hook in Claude Code's global settings: Bash outputs filtered before they reach Claude.
const RTK_HOOK: &str = "rtk init -g --auto-patch";
/// rtk's install script at a release tag, its SHA-256, and the version it installs: a
/// change upstream is never run unseen. Bump the three together.
const RTK_VERSION: &str = "v1.3.0";
const RTK_SCRIPT_SHA256: &str = "421809b558208d823054754db0dafcbf2b47cdf1fee8b78dc7232066048dd844";

/// gitleaks release binary (for distributions without a package: Debian/Ubuntu, Fedora,
/// openSUSE), pinned to a release tag with its SHA-256 per architecture. Bump the three together.
const GITLEAKS_VERSION: &str = "8.30.1";
const GITLEAKS_SHA256_X64: &str =
    "551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb";
const GITLEAKS_SHA256_ARM64: &str =
    "e4a487ee7ccd7d3a7f7ec08657610aa3606637dab924210b3aee62570fb4b080";

/// whisper.cpp v1.9.6, which writes what is dictated. Built from this very commit, which git
/// checks by its hash: Fedora packages its libraries without the program, and its authors
/// publish no Linux binary.
const WHISPER_COMMIT: &str = "96ec4d9823e9d0211944172da35f9f29134af990";

/// Fix that is not a package install, run after the packages.
fn extra_fix(item: &str, pm: &str) -> Option<String> {
    let s = match (item, pm) {
        ("pg_server", "dnf") => {
            "sudo sh -c 'test -d /var/lib/pgsql/data/base || postgresql-setup --initdb' \
             && sudo systemctl enable --now postgresql"
        }
        ("pg_server", "pacman") => {
            "sudo -u postgres sh -c 'test -d /var/lib/postgres/data/base || initdb -D /var/lib/postgres/data' \
             && sudo systemctl enable --now postgresql"
        }
        ("pg_server", "apt" | "zypper") => "sudo systemctl enable --now postgresql",
        // Homebrew installs postgresql@16 keg-only: psql and createuser are not on the PATH
        // until linked, and the probes and the role fix would keep failing.
        ("psql", "brew") => "brew link --force postgresql@16",
        ("pg_server", "brew") => {
            "brew services start postgresql@16 \
             && sh -c 'for i in 1 2 3 4 5 6 7 8 9 10; do pg_isready -q && exit 0; sleep 1; done; pg_isready'"
        }
        ("pg_role", "brew") => {
            "psql -Xw -d postgres -tAc 'select 1' >/dev/null 2>&1 || createuser -s \"$USER\""
        }
        ("pg_role", "dnf" | "apt" | "pacman" | "zypper") => {
            "psql -Xw -d postgres -tAc 'select 1' >/dev/null 2>&1 || sudo -u postgres createuser -s \"$USER\""
        }
        ("cc", "brew") => "xcode-select --install",
        ("odev", _) => {
            let setup = crate::setup::odev_setup_command();
            return Some(format!("{ODEV_INSTALL} && {setup}"));
        }
        ("claude", _) => return claude_install(std::env::consts::OS, std::env::consts::ARCH),
        // Installed, its hook not set: only the hook. Else the official install (~/.local/bin).
        ("rtk_hook", _) => RTK_HOOK,
        ("rtk", "brew") => return Some(format!("brew install rtk && {RTK_HOOK}")),
        ("rtk", _) => {
            return Some(format!(
                "(d=$(mktemp -d) && trap 'rm -rf \"$d\"' EXIT && f=\"$d/install.sh\" \
                 && curl -fsSL -o \"$f\" \
                 https://raw.githubusercontent.com/rtk-ai/rtk/refs/tags/{RTK_VERSION}/install.sh \
                 && echo \"{RTK_SCRIPT_SHA256}  $f\" \
                 | {{ sha256sum -c - 2>/dev/null || shasum -a 256 -c -; }} \
                 && RTK_VERSION={RTK_VERSION} sh \"$f\") && ~/.local/bin/{RTK_HOOK}"
            ))
        }
        // Half the cores: the user keeps working meanwhile.
        ("whisper", "apt" | "dnf" | "zypper" | "pacman") => {
            return Some(format!(
                "(d=$(mktemp -d) && trap 'rm -rf \"$d\"' EXIT && git -C \"$d\" init -q \
                 && git -C \"$d\" fetch -q --depth 1 https://github.com/ggml-org/whisper.cpp {WHISPER_COMMIT} \
                 && git -C \"$d\" checkout -q --detach {WHISPER_COMMIT} \
                 && cmake -Wno-dev -S \"$d\" -B \"$d/build\" -DCMAKE_BUILD_TYPE=Release \
                 -DBUILD_SHARED_LIBS=OFF -DWHISPER_BUILD_TESTS=OFF \
                 && cmake --build \"$d/build\" -j $(( ($(nproc) + 1) / 2 )) --target whisper-cli \
                 && mkdir -p ~/.local/bin \
                 && install -m 755 \"$d/build/bin/whisper-cli\" ~/.local/bin/whisper-cli)"
            ))
        }
        // Not packaged on Debian/Ubuntu, Fedora or openSUSE: install the pinned release binary into ~/.local/bin.
        ("gitleaks", "apt" | "dnf" | "zypper") => {
            return Some(format!(
                "(d=$(mktemp -d) && trap 'rm -rf \"$d\"' EXIT \
                 && case $(uname -m) in \
                    x86_64) a=x64; s={GITLEAKS_SHA256_X64} ;; \
                    aarch64|arm64) a=arm64; s={GITLEAKS_SHA256_ARM64} ;; \
                    *) echo 'Unsupported architecture' >&2; exit 1 ;; \
                 esac \
                 && f=\"$d/gitleaks.tar.gz\" \
                 && curl -fsSL -o \"$f\" \
                 https://github.com/gitleaks/gitleaks/releases/download/v{GITLEAKS_VERSION}/gitleaks_{GITLEAKS_VERSION}_linux_${{a}}.tar.gz \
                 && echo \"$s  $f\" | sha256sum -c - \
                 && mkdir -p ~/.local/bin && tar -xzf \"$f\" -C ~/.local/bin gitleaks)"
            ))
        }
        _ => return None,
    };
    Some(s.to_string())
}

/// `parts` chained with `&&`, `None` when empty.
fn chain(parts: Vec<String>) -> Option<String> {
    (!parts.is_empty()).then(|| parts.join(" && "))
}

/// One package install of every package (deduplicated) then every extra command.
pub(crate) fn combined_fix<'a>(
    pm: &str,
    pkgs: impl IntoIterator<Item = &'a str>,
    extras: impl IntoIterator<Item = &'a String>,
) -> Option<String> {
    let mut all_pkgs: Vec<&str> = vec![];
    for p in pkgs {
        if !all_pkgs.contains(&p) {
            all_pkgs.push(p);
        }
    }
    let mut all_extras: Vec<String> = vec![];
    for e in extras {
        if !all_extras.contains(e) {
            all_extras.push(e.clone());
        }
    }
    chain(
        install_cmd(pm, &all_pkgs)
            .into_iter()
            .chain(all_extras)
            .collect(),
    )
}

pub(crate) struct Item {
    pub(crate) id: &'static str,
    pub(crate) label: &'static str,
    category: &'static str,
    pub(crate) ok: bool,
    pub(crate) detail: String,
    /// Packages still to install (empty when ok, or installed but not working).
    pub(crate) pkgs: Vec<&'static str>,
    /// Command to run after the packages.
    pub(crate) extra: Option<String>,
}

impl Item {
    pub(crate) fn fix(&self, pm: &str) -> Option<String> {
        combined_fix(pm, self.pkgs.iter().copied(), self.extra.iter())
    }
}

/// Outputs of the probes, with what the fixes depend on.
struct Ctx {
    r: HashMap<&'static str, Out>,
    rel: HashMap<String, String>,
    pm: String,
    empty: Out,
}

impl Ctx {
    fn get(&self, k: &str) -> &Out {
        self.r.get(k).unwrap_or(&self.empty)
    }

    fn rel(&self, k: &str) -> &str {
        self.rel.get(k).map(String::as_str).unwrap_or_default()
    }

    /// Major version of PostgreSQL: the server's, else the client's (same packages).
    fn pg_major(&self) -> Option<u32> {
        let server = self.get("pg_version_num");
        if server.ok() {
            return server
                .first_line()
                .trim()
                .parse::<u32>()
                .ok()
                .map(|n| n / 10000);
        }
        version_of(&self.get("psql").text)?
            .split('.')
            .next()?
            .parse()
            .ok()
    }

    /// pgvector's package where its name carries PostgreSQL's major version.
    fn pgvector_fix(&self) -> Option<String> {
        let major = self.pg_major()?;
        match self.pm.as_str() {
            "apt" => install_cmd("apt", &[&format!("postgresql-{major}-pgvector")]),
            "zypper" => install_cmd("zypper", &[&format!("postgresql{major}-pgvector")]),
            _ => None,
        }
    }

    fn wkhtmltopdf_fix(&self) -> Option<String> {
        wkhtmltopdf::fix(
            self.rel("ID"),
            self.rel("VERSION_ID"),
            self.rel("ID_LIKE"),
            std::env::consts::ARCH,
        )
    }

    /// Include directories searched for the LDAP, SASL and (without pkg-config) the
    /// libxml2, libxslt and libjpeg headers.
    fn header_prefixes(&self) -> Vec<String> {
        let mut prefixes: Vec<String> = vec!["/usr/include".into(), "/usr/local/include".into()];
        if !cfg!(target_os = "macos") {
            return prefixes;
        }
        let brew = self.get("brew_prefix");
        let brew = if brew.ok() {
            brew.first_line()
        } else {
            "/opt/homebrew".into()
        };
        for f in ["openldap", "cyrus-sasl", "libxml2", "libxslt", "libpq"] {
            prefixes.push(format!("{brew}/opt/{f}/include"));
        }
        prefixes.push(format!("{brew}/include"));
        if self.get("sdk").ok() {
            prefixes.push(format!("{}/usr/include", self.get("sdk").first_line()));
        }
        prefixes
    }
}

/// `(ok, detail)` of an item from the probe outputs.
type Probe = fn(&Ctx, &str) -> (bool, String);

/// Command printing its version: ok when it exits with 0.
fn version_probe(c: &Ctx, id: &str) -> (bool, String) {
    let out = c.get(id);
    let detail = if out.ok() {
        out.version_line()
    } else {
        out.failure()
    };
    (out.ok(), detail)
}

/// Library asked to `pkg-config`; when `pkg-config` is missing or misses a keg-only
/// Homebrew formula, its header tells whether the library's development files are there.
fn lib_probe(c: &Ctx, id: &str, header: &str) -> (bool, String) {
    let out = c.get(id);
    if out.ok() {
        return version_probe(c, id);
    }
    match header_probe(c, header) {
        (true, path) => (true, path),
        (false, detail) if out.not_found() => {
            (false, format!("{detail} (pkg-config not found either)"))
        }
        (false, _) => version_probe(c, id),
    }
}

fn libpq_probe(c: &Ctx, id: &str) -> (bool, String) {
    lib_probe(c, id, "libpq-fe.h")
}

fn libxml2_probe(c: &Ctx, id: &str) -> (bool, String) {
    lib_probe(c, id, "libxml2/libxml/xmlversion.h")
}

fn libxslt_probe(c: &Ctx, id: &str) -> (bool, String) {
    lib_probe(c, id, "libxslt/xslt.h")
}

fn libjpeg_probe(c: &Ctx, id: &str) -> (bool, String) {
    lib_probe(c, id, "jpeglib.h")
}

fn python_probe(c: &Ctx, id: &str) -> (bool, String) {
    let py = c.get(id);
    let ok = py.ok()
        && version_of(&py.text)
            .and_then(|v| {
                let mut it = v.split('.').map(|n| n.parse::<u32>().unwrap_or(0));
                Some((it.next()?, it.next()?))
            })
            .is_some_and(|v| v >= (3, 10));
    let detail = match (py.ok(), ok) {
        (true, true) => py.first_line(),
        (true, false) => format!("{} (3.10 minimum)", py.first_line()),
        _ => py.failure(),
    };
    (ok, detail)
}

fn venv_probe(c: &Ctx, id: &str) -> (bool, String) {
    let venv = c.get(id);
    let detail = if venv.ok() {
        "available".into()
    } else {
        venv.failure()
    };
    (venv.ok(), detail)
}

/// Ok only for the "with patched qt" build Odoo needs.
fn wkhtmltopdf_probe(c: &Ctx, id: &str) -> (bool, String) {
    let out = c.get(id);
    let patched = out.ok() && out.text.contains("with patched qt");
    let detail = match (out.ok(), patched) {
        (true, true) => out.first_line(),
        (true, false) => format!(
            "{} (not the patched-qt build)",
            version_of(&out.text).unwrap_or_else(|| out.first_line())
        ),
        _ => out.failure(),
    };
    if patched || c.wkhtmltopdf_fix().is_some() {
        return (patched, detail);
    }
    let page = wkhtmltopdf::RELEASE_PAGE;
    (
        false,
        format!("{detail} — install the patched build by hand from {page}"),
    )
}

fn pg_server_probe(c: &Ctx, _: &str) -> (bool, String) {
    let ready = c.get("pg_isready");
    let detail = if ready.not_found() {
        ready.failure()
    } else {
        ready.first_line()
    };
    (ready.ok(), detail)
}

fn pg_role_probe(c: &Ctx, id: &str) -> (bool, String) {
    let role = c.get(id);
    let detail = match (role.ok(), c.get("pg_isready").ok()) {
        (true, _) => format!(
            "connection OK ({})",
            std::env::var("USER").unwrap_or_default()
        ),
        (false, false) => "server unreachable".into(),
        (false, true) => role.failure(),
    };
    (role.ok(), detail)
}

/// pgvector is enabled by `odev create` on every database: without it none can be created.
fn pgvector_probe(c: &Ctx, id: &str) -> (bool, String) {
    let out = c.get(id);
    let version = out.first_line();
    let ok = out.ok() && !version.trim().is_empty();
    let detail = match (ok, c.get("pg_role").ok()) {
        (true, _) => format!("vector {}", version.trim()),
        (false, false) => "checked once PostgreSQL is reachable".into(),
        (false, true) => "not installed: odev cannot create databases".into(),
    };
    let by_hand = !packages(id, &c.pm).iter().any(|p| !p.is_empty()) && c.pgvector_fix().is_none();
    if ok || !by_hand {
        return (ok, detail);
    }
    (
        false,
        format!("{detail} — install it by hand from {PGVECTOR_PAGE}"),
    )
}

const PGVECTOR_PAGE: &str = "https://github.com/pgvector/pgvector#installation";

fn python_headers_probe(c: &Ctx, _: &str) -> (bool, String) {
    let include = c.get("python_include");
    if !include.ok() {
        return (false, include.failure());
    }
    let py_h = Path::new(include.first_line().as_str()).join("Python.h");
    match py_h.is_file() {
        true => (true, py_h.display().to_string()),
        false => (false, format!("{} not found", py_h.display())),
    }
}

fn header_probe(c: &Ctx, header: &str) -> (bool, String) {
    match c
        .header_prefixes()
        .iter()
        .map(|p| Path::new(p).join(header))
        .find(|p| p.is_file())
    {
        Some(p) => (true, p.display().to_string()),
        None => (false, format!("{header} not found")),
    }
}

fn ldap_probe(c: &Ctx, _: &str) -> (bool, String) {
    header_probe(c, "ldap.h")
}

fn sasl_probe(c: &Ctx, _: &str) -> (bool, String) {
    header_probe(c, "sasl/sasl.h")
}

fn odev_probe(c: &Ctx, id: &str) -> (bool, String) {
    let odev = c.get(id);
    if !odev.ok() {
        return (false, odev.failure());
    }
    (true, odev_line(odev).unwrap_or_else(|| odev.first_line()))
}

/// rtk installed, and hooked into Claude Code (`rtk init -g`): installed alone, it saves nothing.
fn rtk_probe(c: &Ctx, id: &str) -> (bool, String) {
    match version_probe(c, id) {
        (false, detail) => (
            false,
            format!("{detail} — fewer tokens spent on command outputs"),
        ),
        (true, version) if !c.get("rtk_hook").ok() => {
            (false, format!("{version} — not hooked into Claude Code"))
        }
        ok => ok,
    }
}

fn gh_probe(c: &Ctx, id: &str) -> (bool, String) {
    match version_probe(c, id) {
        (false, detail) => (false, format!("{detail} — useful to propose skill changes")),
        ok => ok,
    }
}

fn rclone_probe(c: &Ctx, id: &str) -> (bool, String) {
    match version_probe(c, id) {
        (false, detail) => (false, format!("{detail} — folders from Google Drive")),
        ok => ok,
    }
}

fn whisper_probe(_: &Ctx, _: &str) -> (bool, String) {
    match crate::voice::engine() {
        Some(path) => (true, path.display().to_string()),
        None => (false, "not installed — write a message by speaking".into()),
    }
}

/// The command installing `item`, `None` on a system Odesk does not know.
pub(crate) fn fix_of(item: &str) -> Option<String> {
    let pm = detect_os().pkg_manager?;
    combined_fix(&pm, packages(item, &pm), extra_fix(item, &pm).iter())
}

/// Every item, in display order.
#[rustfmt::skip]
const ITEMS: &[(&str, &str, &str, Probe)] = &[
    ("python3",        "Python 3 (≥ 3.10)",                         TOOLS,    python_probe),
    ("venv",           "venv and ensurepip modules",                TOOLS,    venv_probe),
    ("virtualenv",     "virtualenv (required by the odev install)", TOOLS,    version_probe),
    ("git",            "git",                                       TOOLS,    version_probe),
    ("curl",           "curl",                                      TOOLS,    version_probe),
    ("gitleaks",       "gitleaks (secret scan of the code)",        TOOLS,    version_probe),
    ("wkhtmltopdf",    "wkhtmltopdf (patched qt, PDF reports)",     TOOLS,    wkhtmltopdf_probe),
    ("node",           "Node.js (optional, never installed by Odesk)", TOOLS,    version_probe),
    ("rtlcss",         "rtlcss (optional, right-to-left languages)", TOOLS,    version_probe),
    ("psql",           "PostgreSQL client (psql)",                  POSTGRES, version_probe),
    ("pg_server",      "PostgreSQL server running",                 POSTGRES, pg_server_probe),
    ("pg_role",        "PostgreSQL role for the user",              POSTGRES, pg_role_probe),
    ("pgvector",       "pgvector (needed to create databases)",     POSTGRES, pgvector_probe),
    ("cc",             "C compiler",                                LIBS,     version_probe),
    ("python_headers", "Python headers (Python.h)",                 LIBS,     python_headers_probe),
    ("libpq",          "libpq (psycopg2)",                          LIBS,     libpq_probe),
    ("libxml2",        "libxml2 (lxml)",                            LIBS,     libxml2_probe),
    ("libxslt",        "libxslt (lxml)",                            LIBS,     libxslt_probe),
    ("ldap",           "OpenLDAP headers (python-ldap)",            LIBS,     ldap_probe),
    ("sasl",           "SASL headers (python-ldap)",                LIBS,     sasl_probe),
    ("libjpeg",        "libjpeg (Pillow)",                          LIBS,     libjpeg_probe),
    ("odev",           "odev",                                      ODEV,     odev_probe),
    ("claude",         "Claude Code",                               ODEV,     version_probe),
    ("gh",             "GitHub CLI (gh, optional)",                 ODEV,     gh_probe),
    ("rtk",            "rtk (fewer tokens, optional)",              ODEV,     rtk_probe),
    ("whisper",        "Dictation (whisper-cli, optional)",         TOOLS,    whisper_probe),
    ("rclone",         "Google Drive folders (rclone, optional)",   TOOLS,    rclone_probe),
];

/// Items left out of `fix_all`.
const OPTIONAL: &[&str] = &["gh", "rtk", "whisper", "rclone"];

/// Server binary of PostgreSQL, wherever the distribution puts it (run by `sh`: no
/// glob error whatever the login shell).
const PG_BIN: &str = "sh -c 'command -v postgres \
    || ls -d /usr/lib/postgresql/*/bin/postgres /usr/lib/postgresql*/bin/postgres \
       /opt/homebrew/opt/postgresql@*/bin/postgres /usr/local/opt/postgresql@*/bin/postgres \
       2>/dev/null | grep .'";

const PROBES: &[(&str, &str)] = &[
    ("python3", "python3 --version"),
    ("venv", "python3 -c 'import venv, ensurepip'"),
    ("virtualenv", "virtualenv --version"),
    ("git", "git --version"),
    ("curl", "curl --version"),
    ("gitleaks", "gitleaks version"),
    ("rclone", "rclone version"),
    ("wkhtmltopdf", "wkhtmltopdf --version"),
    ("node", "node --version"),
    ("rtlcss", "rtlcss --version"),
    ("psql", "psql --version"),
    ("pg_isready", "pg_isready"),
    ("pg_bin", PG_BIN),
    ("pg_role", "psql -Xw -d postgres -tAc 'select 1'"),
    (
        "pgvector",
        "psql -Xw -d postgres -tAc \"select default_version from pg_available_extensions where name = 'vector'\"",
    ),
    ("pg_version_num", "psql -Xw -d postgres -tAc 'show server_version_num'"),
    ("cc", "cc --version"),
    (
        "python_include",
        "python3 -c 'import sysconfig; print(sysconfig.get_paths()[\"include\"])'",
    ),
    (
        "libpq",
        "pkg-config --modversion libpq || pg_config --version",
    ),
    ("libxml2", "pkg-config --modversion libxml-2.0"),
    ("libxslt", "pkg-config --modversion libxslt"),
    ("libjpeg", "pkg-config --modversion libjpeg"),
    ("brew_prefix", "brew --prefix"),
    ("sdk", "xcrun --show-sdk-path"),
    ("odev", "odev version"),
    ("odev_path", "command -v odev"),
    ("claude", "claude --version"),
    ("gh", "gh --version"),
    ("rtk", "rtk --version"),
    ("rtk_hook", "grep -q 'rtk hook' ~/.claude/settings.json"),
];

fn build_item(
    c: &Ctx,
    &(id, label, category, probe): &(&'static str, &'static str, &'static str, Probe),
) -> Item {
    let (ok, detail) = probe(c, id);
    // A stopped server needs starting, not installing.
    let installed = id == "pg_server" && c.get("pg_bin").ok();
    let pkgs = if ok || installed {
        vec![]
    } else {
        packages(id, &c.pm)
    };
    let extra = match (ok, id) {
        (true, _) => None,
        (false, "wkhtmltopdf") => c.wkhtmltopdf_fix(),
        (false, "pgvector") => c.pgvector_fix(),
        (false, "rtk") if c.get("rtk").ok() => extra_fix("rtk_hook", &c.pm),
        (false, _) => extra_fix(id, &c.pm),
    };
    Item {
        id,
        label,
        category,
        ok,
        detail,
        pkgs,
        extra,
    }
}

/// Result of one parallel pass of every probe.
pub(crate) struct Probed {
    pub(crate) os: OsInfo,
    pub(crate) pm: String,
    pub(crate) items: Vec<Item>,
    r: HashMap<&'static str, Out>,
}

impl Probed {
    pub(crate) fn item(&self, id: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    /// Whether the probe `key` exited with 0.
    pub(crate) fn probe_ok(&self, key: &str) -> bool {
        self.r.get(key).is_some_and(Out::ok)
    }
}

pub(crate) fn probe_system() -> Probed {
    let macos = cfg!(target_os = "macos");
    let probes: Vec<(&str, String)> = PROBES
        .iter()
        .filter(|(k, _)| macos || !matches!(*k, "brew_prefix" | "sdk"))
        .map(|(k, c)| (*k, c.to_string()))
        .collect();
    let (os, r) = thread::scope(|s| {
        let os = s.spawn(detect_os);
        let r = run_all(&probes);
        (os.join().unwrap_or_else(|_| detect_os()), r)
    });
    let ctx = Ctx {
        r,
        rel: if macos { HashMap::new() } else { os_release() },
        pm: os.pkg_manager.clone().unwrap_or_default(),
        empty: Out {
            code: None,
            text: String::new(),
        },
    };
    let items = ITEMS.iter().map(|it| build_item(&ctx, it)).collect();
    Probed {
        os,
        pm: ctx.pm,
        items,
        r: ctx.r,
    }
}

fn compute_check() -> SystemCheck {
    let p = probe_system();
    let required: Vec<&Item> = p
        .items
        .iter()
        .filter(|it| !OPTIONAL.contains(&it.id))
        .collect();
    let fix_all = combined_fix(
        &p.pm,
        required.iter().flat_map(|it| it.pkgs.iter().copied()),
        required.iter().flat_map(|it| it.extra.iter()),
    )
    .map(crate::trust::issue);
    let checks = p
        .items
        .iter()
        .map(|it| Check {
            id: it.id.into(),
            label: it.label.into(),
            category: it.category.into(),
            ok: it.ok,
            detail: it.detail.clone(),
            fix: it.fix(&p.pm).map(crate::trust::issue),
        })
        .collect();
    SystemCheck {
        os: p.os,
        checks,
        fix_all,
    }
}

/// Everything odev and Odoo need, grouped by category, with the command fixing each
/// missing item and one command fixing them all.
#[tauri::command]
pub async fn check_system() -> SystemCheck {
    tauri::async_runtime::spawn_blocking(compute_check)
        .await
        .expect("check_system")
}

// ---------------------------------------------------------------- debug report

#[derive(Serialize)]
pub struct DebugSection {
    title: String,
    lines: Vec<String>,
}

#[derive(Serialize)]
pub struct DebugInfo {
    text: String,
    sections: Vec<DebugSection>,
}

fn is_secret(key: &str) -> bool {
    let k = key.to_lowercase();
    ["token", "secret", "password", "passwd", "key", "client_id"]
        .iter()
        .any(|s| k.contains(s))
}

fn cfg_lines() -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(odev_cfg_path()) else {
        return vec![format!("{} not found", odev_cfg_path().display())];
    };
    let mut lines = Vec::new();
    for section in parse_cfg(&text)
        .into_iter()
        .filter(|s| !HIDDEN_SECTIONS.contains(&s.name.as_str()))
    {
        lines.push(format!("[{}]", section.name));
        for (k, v) in section.entries {
            let v = if is_secret(&k) && !v.is_empty() {
                "••••".to_string()
            } else {
                v
            };
            lines.push(format!("{k} = {v}"));
        }
    }
    lines
}

fn compute_debug() -> DebugInfo {
    let probes: Vec<(&str, String)> = [
        ("kernel", "uname -r"),
        ("odev", "odev version --show-plugins"),
        ("claude", "claude --version"),
        ("python3", "python3 --version"),
        ("rustc", "rustc --version"),
        ("node", "node --version"),
        ("psql", "psql --version"),
        (
            "pg_server",
            "psql -Xw -d postgres -tAc 'show server_version'",
        ),
        ("git", "git --version"),
        ("gh", "gh --version"),
    ]
    .iter()
    .map(|(k, c)| (*k, c.to_string()))
    .collect();
    let (check, r) = thread::scope(|s| {
        let check = s.spawn(compute_check);
        let r = run_all(&probes);
        (check.join().unwrap_or_else(|_| compute_check()), r)
    });
    let empty = Out {
        code: None,
        text: String::new(),
    };
    let get = |k: &str| r.get(k).unwrap_or(&empty);
    let ver = |k: &str| {
        let o = get(k);
        if o.ok() {
            o.first_line()
        } else if o.not_found() {
            "not installed".into()
        } else {
            o.failure()
        }
    };
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| "?".into());

    let system = vec![
        format!("OS: {}", check.os.name),
        format!("Kernel: {}", ver("kernel")),
        format!("Architecture: {}", std::env::consts::ARCH),
        format!(
            "Session: {} / {}",
            env("XDG_CURRENT_DESKTOP"),
            env("XDG_SESSION_TYPE")
        ),
    ];

    let mut versions = vec![format!("Odesk: {DESK_VERSION}")];
    let odev = get("odev");
    if odev.ok() {
        versions.push(format!(
            "odev: {}",
            odev_line(odev).unwrap_or_else(|| odev.first_line())
        ));
        versions.extend(
            odev.text
                .lines()
                .map(str::trim)
                .filter(|l| l.starts_with('•'))
                .map(|l| format!("  {l}")),
        );
    } else {
        versions.push(format!("odev: {}", ver("odev")));
    }
    versions.extend([
        format!("Claude Code: {}", ver("claude")),
        format!("Python: {}", ver("python3")),
        format!("rustc: {}", ver("rustc")),
        format!("Node.js: {}", ver("node")),
        format!("PostgreSQL client: {}", ver("psql")),
        format!("PostgreSQL server: {}", ver("pg_server")),
        format!("git: {}", ver("git")),
        format!("gh: {}", ver("gh")),
    ]);

    let checks = check
        .checks
        .iter()
        .map(|c| {
            format!(
                "{} {} — {}",
                if c.ok { "✓" } else { "✗" },
                c.label,
                c.detail
            )
        })
        .collect();

    let sections = vec![
        DebugSection {
            title: "System".into(),
            lines: system,
        },
        DebugSection {
            title: "Versions".into(),
            lines: versions,
        },
        DebugSection {
            title: "Checks".into(),
            lines: checks,
        },
        DebugSection {
            title: "odev config".into(),
            lines: cfg_lines(),
        },
    ];

    let mut text = format!(
        "## Odesk — diagnostic report\n\nGenerated on {}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M")
    );
    for s in &sections {
        text.push_str(&format!("\n### {}\n\n", s.title));
        if s.title == "odev config" {
            text.push_str(&format!("```ini\n{}\n```\n", s.lines.join("\n")));
        } else {
            for l in &s.lines {
                match l.strip_prefix("  ") {
                    Some(sub) => {
                        text.push_str(&format!("  - {}\n", sub.trim_start_matches('•').trim()))
                    }
                    None => text.push_str(&format!("- {l}\n")),
                }
            }
        }
    }
    DebugInfo { text, sections }
}

/// Report of the machine, versions, checks and odev config (secrets masked), ready to
/// paste in a ticket.
#[tauri::command]
pub async fn debug_info() -> DebugInfo {
    tauri::async_runtime::spawn_blocking(compute_debug)
        .await
        .expect("debug_info")
}

#[cfg(test)]
mod tests {

    #[test]
    fn claude_is_installed_from_a_checked_program() {
        for (os, arch, name) in [
            ("linux", "x86_64", "linux-x64"),
            ("macos", "aarch64", "darwin-arm64"),
        ] {
            let line = super::claude_install(os, arch).unwrap();
            assert!(line.contains(&format!("/{name}/claude")), "{line}");
            assert!(line.contains("sha256sum -c"), "{line}");
        }
        assert_eq!(super::claude_install("linux", "riscv64"), None);
    }

    #[test]
    fn quick_odev_commands_take_turns() {
        use super::is_quick_odev;
        assert!(is_quick_odev("odev version"));
        assert!(is_quick_odev(
            "ODEV_NON_INTERACTIVE=1 odev version --show-plugins"
        ));
        assert!(is_quick_odev("odev ai-token status odoo"));
        assert!(!is_quick_odev(
            "ODEV_NON_INTERACTIVE=1 odev ai --headless 'x'"
        ));
        assert!(!is_quick_odev("command -v odev"));
        assert!(!is_quick_odev("claude --version"));
    }

    #[test]
    fn a_copied_file_uri_gives_its_path() {
        assert_eq!(
            file_uri_path("file:///home/me/My%20spec.pdf").as_deref(),
            Some("/home/me/My spec.pdf")
        );
        assert_eq!(file_uri_path("https://odoo.com/a.pdf"), None);
        assert_eq!(file_uri_path("file://host/a.pdf"), None);
    }

    #[test]
    fn image_file_takes_one_copied_picture() {
        let dir = std::env::temp_dir().join(format!("odesk-clip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("Screenshot From 2026.PNG");
        std::fs::write(&png, b"x").unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        let p = png.to_string_lossy().into_owned();
        assert_eq!(super::image_file(&format!("{p}\n")), Some(png.clone()));
        let uri = format!("file://{}", p.replace(' ', "%20"));
        assert_eq!(super::image_file(&uri), Some(png.clone()));
        assert_eq!(super::image_file(&format!("{p}\n{p}")), None);
        assert_eq!(
            super::image_file(&dir.join("notes.txt").to_string_lossy()),
            None
        );
        assert_eq!(
            super::image_file(&dir.join("gone.png").to_string_lossy()),
            None
        );
        assert_eq!(super::image_file("look at shot.png"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clip_kinds_tells_text_from_image() {
        // A screenshot (Wayland), a browser's "Copy image", text from an editor (X11).
        assert_eq!(super::clip_kinds("image/png\n"), (false, true));
        assert_eq!(super::clip_kinds("text/html\nimage/png\n"), (false, true));
        assert_eq!(
            super::clip_kinds("TARGETS\nUTF8_STRING\nSTRING\n"),
            (true, false)
        );
        // An office suite: the text and a picture of it.
        assert_eq!(
            super::clip_kinds("text/plain;charset=utf-8\nimage/png\n"),
            (true, true)
        );
        assert_eq!(super::clip_kinds(""), (false, false));
    }

    fn pg_ctx(pm: &str, probes: &[(&'static str, i32, &str)]) -> super::Ctx {
        let out = |code: i32, text: &str| super::Out {
            code: Some(code),
            text: text.into(),
        };
        super::Ctx {
            r: probes.iter().map(|&(k, c, t)| (k, out(c, t))).collect(),
            rel: HashMap::new(),
            pm: pm.into(),
            empty: super::Out {
                code: None,
                text: String::new(),
            },
        }
    }

    #[test]
    fn pgvector_is_ok_only_when_available() {
        use super::pgvector_probe;
        let there = pg_ctx("dnf", &[("pg_role", 0, "1"), ("pgvector", 0, "0.8.1\n")]);
        assert_eq!(
            pgvector_probe(&there, "pgvector"),
            (true, "vector 0.8.1".into())
        );
        let missing = pg_ctx("dnf", &[("pg_role", 0, "1"), ("pgvector", 0, "\n")]);
        assert!(!pgvector_probe(&missing, "pgvector").0);
        let down = pg_ctx("dnf", &[("pg_role", 2, "")]);
        assert_eq!(
            pgvector_probe(&down, "pgvector"),
            (false, "checked once PostgreSQL is reachable".into())
        );
    }

    #[test]
    fn pgvector_package_follows_the_server_version() {
        let apt = pg_ctx("apt", &[("pg_version_num", 0, "160004\n")]);
        assert_eq!(
            apt.pgvector_fix().as_deref(),
            Some("sudo apt install -y postgresql-16-pgvector")
        );
        let zypper = pg_ctx("zypper", &[("psql", 0, "psql (PostgreSQL) 17.2")]);
        assert_eq!(
            zypper.pgvector_fix().as_deref(),
            Some("sudo zypper install -y postgresql17-pgvector")
        );
        assert_eq!(
            pg_ctx("dnf", &[("pg_version_num", 0, "180003")]).pgvector_fix(),
            None
        );
        let brew = pg_ctx("brew", &[("pg_role", 0, "1"), ("pgvector", 0, "")]);
        assert!(super::pgvector_probe(&brew, "pgvector")
            .1
            .contains("by hand"));
    }

    #[test]
    fn gitleaks_uses_pinned_binary_on_apt() {
        assert!(packages("gitleaks", "apt").is_empty());
        let fix = extra_fix("gitleaks", "apt").expect("apt gitleaks fix");
        assert!(fix.contains("sha256sum -c -"));
        assert!(fix.contains("~/.local/bin"));
        assert_eq!(packages("gitleaks", "brew"), vec!["gitleaks"]);
    }

    #[test]
    fn whisper_is_built_from_a_pinned_commit_on_linux() {
        for pm in ["dnf", "apt", "pacman", "zypper"] {
            assert!(packages("whisper", pm).contains(&"cmake"));
            let fix = extra_fix("whisper", pm).expect("whisper fix");
            assert_eq!(fix.matches(super::WHISPER_COMMIT).count(), 2);
        }
        assert_eq!(packages("whisper", "brew"), vec!["whisper-cpp"]);
        assert!(extra_fix("whisper", "brew").is_none());
        assert!(super::OPTIONAL.contains(&"whisper"));
    }

    #[test]
    fn pg_role_fix_is_idempotent() {
        for pm in ["brew", "apt", "dnf"] {
            let fix = extra_fix("pg_role", pm).expect("pg_role fix");
            assert!(fix.contains("psql -Xw -d postgres"));
            assert!(fix.contains("|| "));
            assert!(fix.contains("createuser -s \"$USER\""));
        }
        let srv = extra_fix("pg_server", "brew").expect("brew pg_server fix");
        assert!(srv.contains("pg_isready"));
    }

    #[test]
    fn version_of_every_agent() {
        use super::version_of;
        assert_eq!(
            version_of("2.1.336 (Claude Code)").as_deref(),
            Some("2.1.336")
        );
        let copilot = "GitHub Copilot CLI 1.0.105.\nRun 'copilot update' to check for updates.";
        assert_eq!(version_of(copilot).as_deref(), Some("1.0.105"));
        assert_eq!(version_of("1.5.24\n").as_deref(), Some("1.5.24"));
    }

    #[test]
    fn detail_is_the_version_line() {
        let wrapped = super::Out {
            code: Some(0),
            text: "[i] Loading commands\n2.1.333 (Claude Code)\n".into(),
        };
        assert_eq!(wrapped.version_line(), "2.1.333 (Claude Code)");
        let plain = super::Out {
            code: Some(0),
            text: "no version here\n".into(),
        };
        assert_eq!(plain.version_line(), "no version here");
    }

    #[test]
    fn locates_what_a_text_names() {
        let root = std::env::temp_dir().join(format!("odev-desk-locate-{}", std::process::id()));
        std::fs::create_dir_all(root.join("b/src")).unwrap();
        std::fs::write(root.join("b/src/app.js"), "").unwrap();
        let at = |p: &str| root.join(p).to_string_lossy().into_owned();
        let dirs = [at("a"), at("b")];
        let file = |p: &str| {
            Some(Located {
                path: at(p),
                folder: false,
            })
        };
        assert_eq!(locate("./src/app.js", &dirs, None), file("b/src/app.js"));
        assert_eq!(locate(&at("b/src/app.js"), &[], None), file("b/src/app.js"));
        assert_eq!(
            locate("~/src/app.js", &[], Some(&root.join("b"))),
            file("b/src/app.js")
        );
        assert!(locate("src", &dirs, None).is_some_and(|l| l.folder));
        assert_eq!(locate("src/none.js", &dirs, None), None);
        assert_eq!(locate("", &dirs, None), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_mail_address_brings_nothing_else() {
        assert!(is_mail_address("jane.doe+x@mail.example.com"));
        for bad in [
            "jane",
            "@example.com",
            "a@localhost",
            "a@example.com?attach=/etc/passwd",
            "a@b@example.com",
        ] {
            assert!(!is_mail_address(bad), "{bad}");
        }
    }

    #[test]
    fn reveal_helpers() {
        assert_eq!(
            super::file_uri(std::path::Path::new("/a b/é.txt")),
            "file:///a%20b/%C3%A9.txt"
        );
        assert_eq!(
            super::existing_ancestor(std::path::Path::new("/tmp/odev-desk-nope/x.py")).as_deref(),
            Some(std::path::Path::new("/tmp"))
        );
    }

    use super::*;

    #[test]
    fn spawns_detached_in_a_folder() {
        let dir = std::env::temp_dir().join(format!("odev-desk-detach-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        spawn_detached("touch made-here", dir.to_str()).unwrap();
        let file = dir.join("made-here");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !file.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(file.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
