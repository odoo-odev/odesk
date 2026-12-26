//! Conversations shown as a chat instead of a terminal (experimental): `odev ai --structured`
//! runs the agent in its sandbox as usual, but talks in JSON lines on stdin/stdout. The page
//! sends the user's messages and the answers to permission requests; every line of the agent
//! arrives as `chat-line-<id>`, odev's own messages (stderr) as `chat-log-<id>`, the end as
//! `chat-exit-<id>`.
//!
//! Only the transport changes: the agent still runs inside odev's sandbox, and Odesk serves no
//! file or command of its own to it (it never acts for the agent, it only says yes or no).

use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Mutex, MutexGuard, OnceLock};
use tauri::{AppHandle, Emitter, Window};

struct Chat {
    stdin: ChildStdin,
    child: Child,
    protocol: Protocol,
    /// This start of the conversation: a restart reuses its id, and the old process, still
    /// stopping, must neither take the new one out of [`chats`] nor end its panel.
    run: u64,
}

/// Whether the start `run` of conversation `key` still owns it: its entry is that start's, or
/// none is left (stopped on request: its end is still said).
fn owns(key: &str, run: u64) -> bool {
    chats().get(key).is_none_or(|c| c.run == run)
}

/// The JSON lines the agent speaks (odev-plugin-ai's `structured_protocol`), told by the agent
/// odev runs: the page does not choose which messages it may send.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    /// Claude Code's stream-json.
    Claude,
    /// The Agent Client Protocol (JSON-RPC): Copilot, OpenCode, Antigravity.
    Acp,
}

/// The protocol of a named agent CLI (`claude` by default).
fn protocol_of_cli(cli: Option<&str>) -> Protocol {
    match cli {
        Some("copilot" | "opencode-cli" | "opencode" | "agy") => Protocol::Acp,
        _ => Protocol::Claude,
    }
}

/// The protocol of the agent `odev ai --cli <agent>` starts (Claude without `--cli`).
fn protocol_of(args: &[String]) -> Protocol {
    let cli = args
        .iter()
        .position(|a| a == "--cli")
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
        .or_else(|| args.iter().find_map(|a| a.strip_prefix("--cli=")));
    protocol_of_cli(cli)
}

/// Whether a custom launcher template invokes `sarang` (the only non-`odev` launcher with `--structured`).
fn is_sarang_launcher(template: &str) -> bool {
    let Some(first) = template.split_whitespace().next() else {
        return false;
    };
    first == "sarang" || first.ends_with("/sarang")
}

/// Insert `--structured` right after the `sarang` command token and prepend `exec `.
fn sarang_structured_script(line: &str) -> Result<String, String> {
    let trimmed = line.trim();
    if !is_sarang_launcher(trimmed) {
        return Err("only odev ai and sarang can be shown as a chat".into());
    }
    if trimmed.split_whitespace().any(|t| t == "--structured") {
        return Ok(format!("exec {trimmed}"));
    }
    let (cmd, rest) = match trimmed.find(char::is_whitespace) {
        Some(i) => (&trimmed[..i], &trimmed[i..]),
        None => (trimmed, ""),
    };
    Ok(format!("exec {cmd} --structured{rest}"))
}

fn chats() -> MutexGuard<'static, HashMap<String, Chat>> {
    static CHATS: OnceLock<Mutex<HashMap<String, Chat>>> = OnceLock::new();
    CHATS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Debug builds only (`ODESK_CHAT_DIRECT=1`): Claude Code itself, without odev nor its
/// sandbox, to work on the chat where odev cannot run (inside another sandbox). A release
/// build never starts an agent outside odev.
#[cfg(debug_assertions)]
const DIRECT: &str =
    "exec claude -p --input-format stream-json --output-format stream-json --verbose \
    --include-partial-messages --permission-prompt-tool stdio --permission-mode default";

/// The odev commands a chat runs: `odev ai`, and its aliases for a task copied from Odoo, which
/// hand the agent the prompt they compose as their first JSON line (`odev_prompt`).
const CHAT_COMMANDS: [&str; 4] = ["ai", "analysis", "analyze", "scaffold"];

fn script(args: &[String]) -> Result<String, String> {
    #[cfg(debug_assertions)]
    if std::env::var_os("ODESK_CHAT_DIRECT").is_some() {
        return Ok(DIRECT.to_string());
    }
    if !args
        .first()
        .is_some_and(|a| CHAT_COMMANDS.contains(&a.as_str()))
    {
        return Err("only odev ai, analysis and scaffold can be shown as a chat".into());
    }
    let mut args = args.to_vec();
    args.insert(1, "--structured".into());
    crate::pty::odev_exec(&args)
}

/// The process each chat runs in, by the chat's id.
pub(crate) fn roots() -> Vec<(String, u32)> {
    chats()
        .iter()
        .map(|(key, chat)| (key.clone(), chat.child.id()))
        .collect()
}

/// The chat whose process runs `pid`, itself or as one of its ancestors: a network session of
/// odev's then belongs to that conversation only, not to every chat open in the same folder.
pub(crate) fn chat_of(pid: u32) -> Option<String> {
    let roots = roots();
    if roots.is_empty() {
        return None;
    }
    owner(pid, &roots, &crate::pty::process_table())
}

pub(crate) fn owner(
    pid: u32,
    roots: &[(String, u32)],
    table: &[(u32, u32, String)],
) -> Option<String> {
    let mut cur = pid;
    // Bounded: a table read while processes come and go could hold a cycle.
    for _ in 0..64 {
        if let Some((key, _)) = roots.iter().find(|(_, root)| *root == cur) {
            return Some(key.clone());
        }
        cur = table.iter().find(|(p, _, _)| *p == cur)?.1;
        if cur <= 1 {
            return None;
        }
    }
    None
}

fn stop(mut chat: Chat) {
    // SIGTERM, not SIGKILL: odev then stops its sandbox and its database cleanly.
    if let Ok(pid) = i32::try_from(chat.child.id()) {
        // SAFETY: kill has no memory preconditions; the pid is our own child's.
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
    let _ = chat.child.wait();
}

/// Stop every chat before Odesk restarts: one handle each, done once it is gone.
pub fn stop_all() -> Vec<std::thread::JoinHandle<()>> {
    let all: Vec<Chat> = chats().drain().map(|(_, chat)| chat).collect();
    all.into_iter()
        .map(|chat| std::thread::spawn(move || stop(chat)))
        .collect()
}

/// Start the conversation `id` as a chat in `cwd`. Returns the command line, for the record.
#[tauri::command]
pub fn chat_spawn(
    app: AppHandle,
    window: Window,
    id: String,
    args: Vec<String>,
    cwd: Option<String>,
    scanned_dirs: Option<Vec<String>>,
) -> Result<String, String> {
    // The folders Odesk has just checked for secrets: odev does not check them again (as pty.rs).
    let prefix = match scanned_dirs.filter(|d| !d.is_empty()) {
        Some(dirs) => format!(
            "ODEV_SCANNED_DIRS={} ",
            crate::pty::shell_quote(&dirs.join(":"))
        ),
        None => String::new(),
    };
    let line = format!("{prefix}{}", script(&args)?);
    let protocol = protocol_of(&args);
    spawn_chat(app, window, id, &line, cwd, protocol)
}

/// Start a custom `sarang` launcher template as a structured chat in `cwd`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn chat_spawn_template(
    app: AppHandle,
    window: Window,
    id: String,
    template: String,
    vals: HashMap<String, String>,
    lang: Option<String>,
    cwd: Option<String>,
    cli: Option<String>,
) -> Result<String, String> {
    if !is_sarang_launcher(&template) {
        return Err("only odev ai and sarang can be shown as a chat".into());
    }
    let yolo = vals.get("yolo").is_some_and(|v| !v.is_empty());
    if yolo && !crate::gates::yolo_authorized() {
        return Err("Yolo mode is not authorized on this computer (odesk --yolo on).".into());
    }
    let rendered =
        crate::trust::approved_async(app.clone(), "launcher", template, vals, lang).await?;
    let line = sarang_structured_script(&rendered)?;
    spawn_chat(app, window, id, &line, cwd, protocol_of_cli(cli.as_deref()))
}

fn spawn_chat(
    app: AppHandle,
    window: Window,
    id: String,
    line: &str,
    cwd: Option<String>,
    protocol: Protocol,
) -> Result<String, String> {
    // Out of the table first: its lock is not held while the old one stops.
    let old = chats().remove(&id);
    if let Some(old) = old {
        stop(old);
    }
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let mut cmd = Command::new(&shell);
    cmd.args(["-lc", &crate::login_shell_script(&shell, line)])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd.filter(|d| std::path::Path::new(d).is_dir()) {
        if let Ok(Some(profile)) = crate::profiles::resolve_profile(dir.clone()) {
            cmd.env("ODESK_PROFILE", &profile.id);
        }
        cmd.current_dir(dir);
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let stdin = child.stdin.take().ok_or("no input")?;
    let target = window.label().to_string();

    static RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let run = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // In the table before its output is read: its first lines are its own.
    chats().insert(
        id.clone(),
        Chat {
            stdin,
            child,
            protocol,
            run,
        },
    );
    if let Some(err) = stderr {
        let (app, target, ev, key) = (
            app.clone(),
            target.clone(),
            format!("chat-log-{id}"),
            id.clone(),
        );
        std::thread::spawn(move || {
            for text in BufReader::new(err).lines().map_while(Result::ok) {
                if owns(&key, run) {
                    let _ = app.emit_to(target.as_str(), &ev, text);
                }
            }
        });
    }
    if let Some(out) = stdout {
        let (line_ev, exit_ev, key) = (
            format!("chat-line-{id}"),
            format!("chat-exit-{id}"),
            id.clone(),
        );
        std::thread::spawn(move || {
            for text in BufReader::new(out).lines().map_while(Result::ok) {
                if owns(&key, run) {
                    let _ = app.emit_to(target.as_str(), &line_ev, text);
                }
            }
            // Checked and taken under one lock: a newer start of the conversation runs, its
            // entry and its panel are not this process's.
            let ours = {
                let mut all = chats();
                if all.get(&key).is_some_and(|c| c.run != run) {
                    return;
                }
                all.remove(&key)
            };
            let code = ours
                .and_then(|mut c| c.child.wait().ok())
                .and_then(|s| s.code());
            let _ = app.emit_to(target.as_str(), &exit_ev, code);
        });
    }
    // As the user would type it: the `exec` only spares a shell, the folders already checked
    // before it are Odesk's business.
    Ok(line
        .split_once("exec ")
        .map_or(line, |(_, cmd)| cmd)
        .to_string())
}

/// Images the user pasted or dropped, sent inline: no file is written, nothing is read on disk.
pub(crate) const IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

/// A user's message: plain text, or text and inline images. A tool result, a document or an
/// image by URL or by path would let the page speak for the agent or reach outside: refused.
fn user_content(content: &Value) -> bool {
    if content.is_string() {
        return true;
    }
    let Some(blocks) = content.as_array() else {
        return false;
    };
    !blocks.is_empty()
        && blocks.iter().all(|b| match b["type"].as_str() {
            Some("text") => b["text"].is_string(),
            Some("image") => {
                b["source"]["type"] == "base64"
                    && b["source"]["data"].is_string()
                    && IMAGE_TYPES.contains(&b["source"]["media_type"].as_str().unwrap_or(""))
            }
            _ => false,
        })
}

/// What the page may send, in the agent's protocol. Nothing else reaches the agent.
fn allowed(protocol: Protocol, msg: &Value) -> bool {
    match protocol {
        Protocol::Claude => claude_allowed(msg),
        Protocol::Acp => acp_allowed(msg),
    }
}

/// Claude: a message of the user, an answer to a permission request, or a request to stop the
/// current answer; and what draws its mods (chat_mods).
fn claude_allowed(msg: &Value) -> bool {
    let request = &msg["request"];
    match msg["type"].as_str() {
        Some("user") => user_content(&msg["message"]["content"]),
        Some("control_response") => msg["response"]["request_id"].is_string(),
        Some("control_request") => match request["subtype"].as_str() {
            Some("interrupt" | "initialize") => true,
            // How full the conversation is (the Context bar, /context): read only, no field.
            Some("get_context_usage") => request.as_object().is_some_and(|r| r.len() == 1),
            // The mods' panels and the row above the box, drawn by the page (chat_mods).
            Some(s) if s.starts_with("ui_") => crate::chat_mods::allowed(request),
            Some("set_model") => request["model"].as_str().is_some_and(model_name),
            // Only whether its thinking is summarized for the chat, not how much it may think.
            Some("set_max_thinking_tokens") => request.as_object().is_some_and(|r| {
                r.len() == 2
                    && matches!(
                        r.get("thinking_display").and_then(Value::as_str),
                        Some("summarized" | "omitted")
                    )
            }),
            Some("set_permission_mode") => permission_mode_allowed(request),
            // Back to an earlier message of the user's, and the files Claude changed since.
            Some("rewind_conversation" | "rewind_files") => rewind_allowed(request),
            // Flag settings can change anything (permissions, hooks…): only the thinking level.
            Some("apply_flag_settings") => request["settings"].as_object().is_some_and(|s| {
                s.len() == 1
                    && s.get("effortLevel")
                        .and_then(Value::as_str)
                        .is_some_and(effort_level)
            }),
            _ => false,
        },
        _ => false,
    }
}

/// A model's name as the agents list them ("sonnet", "claude-opus-5-5", "opencode/big-pickle",
/// "gpt-6[1m]"): letters, digits and a few separators, short.
fn model_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 120
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.:/[]@".contains(c))
}

/// How long the model thinks before answering.
fn effort_level(level: &str) -> bool {
    matches!(level, "low" | "medium" | "high" | "xhigh" | "max")
}

/// Claude's permission modes the page may pick. `auto` is Claude's own: it judges each action and
/// asks when in doubt, and the page shows what it asks. Never unchecked `bypassPermissions`.
fn claude_mode(mode: &str) -> bool {
    matches!(mode, "default" | "acceptEdits" | "plan" | "auto")
}

/// Only the message to go back to, by its id, and for the files whether to only look.
fn rewind_allowed(request: &Value) -> bool {
    let files = request["subtype"] == "rewind_files";
    let id = if files {
        "user_message_id"
    } else {
        "target_message_uuid"
    };
    let named = request[id]
        .as_str()
        .is_some_and(|s| s.len() == 36 && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-'));
    named
        && request.as_object().is_some_and(|r| {
            r.iter().all(|(k, v)| {
                k == "subtype" || k == id || (files && k == "dry_run" && v.is_boolean())
            })
        })
}

fn permission_mode_allowed(request: &Value) -> bool {
    request.as_object().is_some_and(|r| {
        r.len() == 2
            && r.get("mode")
                .and_then(Value::as_str)
                .is_some_and(claude_mode)
    })
}

/// ACP modes the page may pick: safe modes always, auto/autopilot only when `odesk --yolo on`
/// authorized yolo on this computer; never arbitrary or unchecked modes.
fn acp_mode_allowed(mode: &str, yolo_ok: bool) -> bool {
    match mode.to_ascii_lowercase().as_str() {
        "default" | "ask" | "plan" | "code" | "architect" | "edit" | "acceptedits"
        | "accept_edits" | "normal" | "build" | "agent" | "read-only" | "readonly" => true,
        "auto" | "autopilot" | "allow_all" => yolo_ok,
        _ => false,
    }
}

/// The options of an ACP session the page may set: the model, how long it thinks, and a safe
/// (or yolo-authorized) mode.
fn acp_option(params: &Value, yolo_ok: bool) -> bool {
    let value = params["value"].as_str().unwrap_or("");
    params["sessionId"].is_string()
        && match params["configId"].as_str() {
            Some("model") => model_name(value),
            Some("reasoning_effort" | "thought_level" | "effort") => effort_level(value),
            Some("mode") => acp_mode_allowed(value, yolo_ok),
            _ => false,
        }
}

/// A prompt of ACP: text and inline images only, as [`user_content`] (no resource, no link: the
/// agent would read them where the user did not point).
fn acp_prompt(blocks: &Value) -> bool {
    blocks.as_array().is_some_and(|b| {
        !b.is_empty()
            && b.iter().all(|b| match b["type"].as_str() {
                Some("text") => b["text"].is_string(),
                Some("image") => {
                    b["data"].is_string()
                        && b["uri"].is_null()
                        && IMAGE_TYPES.contains(&b["mimeType"].as_str().unwrap_or(""))
                }
                _ => false,
            })
    })
}

/// A session of ACP opened or loaded in an absolute folder, with no MCP server of the page's
/// (odev gives the agent its own).
fn acp_session(params: &Value) -> bool {
    params["cwd"].as_str().is_some_and(|d| d.starts_with('/'))
        && params["mcpServers"].as_array().is_some_and(Vec::is_empty)
}

/// ACP (JSON-RPC 2.0): the handshake, offering the agent no file nor terminal of Odesk's;
/// opening or loading a session; a prompt; stopping the answer; and the page's answers to the
/// agent's requests: an option chosen for a permission, or an error.
fn acp_init_allowed(params: &Value) -> bool {
    let caps = &params["clientCapabilities"];
    caps["fs"]["readTextFile"] != true
        && caps["fs"]["writeTextFile"] != true
        && caps["terminal"] != true
}

fn acp_allowed(msg: &Value) -> bool {
    acp_allowed_with(msg, crate::gates::yolo_authorized())
}

fn acp_allowed_with(msg: &Value, yolo_ok: bool) -> bool {
    if msg["jsonrpc"] != "2.0" {
        return false;
    }
    let params = &msg["params"];
    let request = !msg["id"].is_null();
    match msg["method"].as_str() {
        Some("initialize") => request && acp_init_allowed(params),
        Some("session/new") => request && acp_session(params),
        Some("session/load") => request && params["sessionId"].is_string() && acp_session(params),
        Some("session/prompt") => {
            request && params["sessionId"].is_string() && acp_prompt(&params["prompt"])
        }
        Some("session/cancel") => !request && params["sessionId"].is_string(),
        Some("session/set_config_option") => request && acp_option(params, yolo_ok),
        Some("session/set_mode") => {
            request
                && params["sessionId"].is_string()
                && params["modeId"]
                    .as_str()
                    .is_some_and(|m| acp_mode_allowed(m, yolo_ok))
        }
        Some(_) => false,
        None => request && acp_answer(msg),
    }
}

/// The page's answer to a request of the agent: an option chosen (a permission), or an error.
fn acp_answer(msg: &Value) -> bool {
    let outcome = &msg["result"]["outcome"];
    let chosen = match outcome["outcome"].as_str() {
        Some("selected") => outcome["optionId"].is_string(),
        Some("cancelled") => true,
        _ => false,
    };
    chosen || (msg["result"].is_null() && msg["error"]["code"].is_i64())
}

/// Send one JSON message to the conversation `id`.
#[tauri::command]
pub fn chat_send(id: String, message: Value) -> Result<(), String> {
    let mut all = chats();
    let chat = all.get_mut(&id).ok_or("this conversation has ended")?;
    if !allowed(chat.protocol, &message) {
        return Err("message not allowed".into());
    }
    writeln!(chat.stdin, "{message}").map_err(|e| e.to_string())?;
    chat.stdin.flush().map_err(|e| e.to_string())
}

/// The folder the agent of conversation `id` works in, as odev gave it (it may not be the one
/// the conversation was started from): ACP opens its session there. `None` before it starts.
#[tauri::command]
pub async fn chat_cwd(id: String) -> Option<String> {
    let pid = chats().get(&id)?.child.id();
    tauri::async_runtime::spawn_blocking(move || crate::pty::agent_cwd(pid))
        .await
        .ok()
        .flatten()
}

/// Stop chat `id`, and answer once it is gone. Off the window's thread: odev takes seconds to stop
/// its sandbox and its database, and all of Odesk froze meanwhile.
#[tauri::command]
pub async fn chat_kill(id: String) {
    let chat = chats().remove(&id);
    if let Some(chat) = chat {
        let _ = tauri::async_runtime::spawn_blocking(move || stop(chat)).await;
    }
}

/// The messages drawn at a time when a conversation is reopened: the most recent ones, then
/// as many older ones each time the user scrolls up. Enough to pick up the thread, not so
/// many that a long session takes seconds to draw.
const HISTORY_MAX: usize = 150;

/// The range of the page that ends before message `before` (the end when none), out of `len`.
fn history_page(len: usize, before: Option<usize>) -> std::ops::Range<usize> {
    let end = before.map_or(len, |b| b.min(len));
    end.saturating_sub(HISTORY_MAX)..end
}

/// What the pictures of a page may weigh, in base64: a page is drawn again as a conversation open
/// elsewhere goes on. Past it, the older ones are only said to be there.
const HISTORY_IMAGES_MAX: usize = 12_000_000;

/// `room`: what is left for the pictures of the page.
fn history_json(msg: crate::transcript::Message, room: &mut usize) -> Value {
    use crate::transcript::Block;
    let blocks: Vec<Value> = msg
        .blocks
        .into_iter()
        .map(|b| match b {
            Block::Text(text) => serde_json::json!({"text": text}),
            Block::Thought(text) => serde_json::json!({"thought": text}),
            Block::Image { media_type, data } => match room.checked_sub(data.len()) {
                Some(left) => {
                    *room = left;
                    serde_json::json!({"image": format!("data:{media_type};base64,{data}")})
                }
                None => serde_json::json!({"image": ""}),
            },
            Block::Tool {
                id,
                name,
                summary,
                input,
            } => serde_json::json!({"tool": name, "summary": summary, "id": id, "input": input}),
            Block::Result { id, ok, output } => {
                serde_json::json!({"result": id, "ok": ok, "output": output})
            }
        })
        .collect();
    serde_json::json!({"user": msg.user, "blocks": blocks, "uuid": msg.uuid, "at": msg.at})
}

/// The messages of a record, what each tool gave back joined to the answer that called it:
/// they are no message of the user's, and the pages count messages.
pub(crate) fn with_results(
    msgs: impl Iterator<Item = crate::transcript::Message>,
) -> Vec<crate::transcript::Message> {
    use crate::transcript::Block;
    let mut all: Vec<crate::transcript::Message> = Vec::new();
    for msg in msgs {
        let results = msg.user && msg.blocks.iter().all(|b| matches!(b, Block::Result { .. }));
        match all.last_mut() {
            Some(last) if results && !last.user => last.blocks.extend(msg.blocks),
            // A result with no call before it on record: nothing to show it under.
            _ if results => {}
            _ => all.push(msg),
        }
    }
    all
}

/// The page of `all` that ends before message `before`, as the chat draws it: its messages, and
/// `hidden`, how many older ones are left out.
pub(crate) fn history_value(all: Vec<crate::transcript::Message>, before: Option<usize>) -> Value {
    let page = history_page(all.len(), before);
    let hidden = page.start;
    let mut room = HISTORY_IMAGES_MAX;
    // The latest first, for their pictures to be the ones kept.
    let mut messages: Vec<Value> = all
        .into_iter()
        .take(page.end)
        .skip(page.start)
        .rev()
        .map(|msg| history_json(msg, &mut room))
        .collect();
    messages.reverse();
    serde_json::json!({"messages": messages, "hidden": hidden})
}

/// What was said in the session `session` before it is resumed as a chat: Claude Code does not
/// replay it on the stream. Read from its record (read-only), like the search and the export.
/// One page, the one ending before message `before` (the latest without it); `hidden` is
/// where it starts, the number of messages still older.
#[tauri::command]
pub async fn chat_history(session: String, before: Option<usize>) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path = crate::sessions::session_path(&session)?;
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let all = with_results(crate::transcript::history(text.lines()).into_iter());
        Ok(history_value(all, before))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_process_belongs_to_the_chat_it_descends_from() {
        let p = |pid, ppid| (pid, ppid, String::new());
        let table = [p(10, 1), p(11, 10), p(12, 11), p(20, 1), p(21, 20)];
        let roots = [("a".to_string(), 10), ("b".to_string(), 20)];
        assert_eq!(super::owner(12, &roots, &table).as_deref(), Some("a"));
        assert_eq!(super::owner(20, &roots, &table).as_deref(), Some("b"));
        assert_eq!(super::owner(21, &roots, &table).as_deref(), Some("b"));
        assert_eq!(super::owner(30, &roots, &table), None);
        // A cycle in a table read while processes change ends, without an owner.
        assert_eq!(super::owner(40, &roots, &[p(40, 41), p(41, 40)]), None);
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn only_the_model_and_its_thinking_level_change() {
        let ctl = |request: Value| json!({"type": "control_request", "request_id": "1", "request": request});
        assert!(claude_allowed(&ctl(
            json!({"subtype": "set_model", "model": "sonnet"})
        )));
        assert!(!claude_allowed(&ctl(
            json!({"subtype": "set_model", "model": "a b"})
        )));
        let effort =
            |settings: Value| ctl(json!({"subtype": "apply_flag_settings", "settings": settings}));
        assert!(claude_allowed(&effort(json!({"effortLevel": "high"}))));
        assert!(!claude_allowed(&effort(json!({"effortLevel": "huge"}))));
        assert!(!claude_allowed(&effort(
            json!({"effortLevel": "low", "permissions": {}})
        )));
        assert!(!claude_allowed(&effort(json!({"hooks": {}}))));
        assert!(claude_allowed(&ctl(
            json!({"subtype": "get_context_usage"})
        )));
        assert!(!claude_allowed(&ctl(
            json!({"subtype": "get_context_usage", "settings": {}})
        )));
        let think = |r: Value| ctl(r);
        assert!(claude_allowed(&think(
            json!({"subtype": "set_max_thinking_tokens", "thinking_display": "summarized"})
        )));
        assert!(!claude_allowed(&think(
            json!({"subtype": "set_max_thinking_tokens", "thinking_display": "loud"})
        )));
        assert!(!claude_allowed(&think(
            json!({"subtype": "set_max_thinking_tokens", "thinking_display": "omitted", "max_thinking_tokens": 99999})
        )));

        let set = |id: &str, value: &str| {
            json!({"jsonrpc": "2.0", "id": 5, "method": "session/set_config_option",
                   "params": {"sessionId": "s", "configId": id, "value": value}})
        };
        assert!(acp_allowed_with(&set("model", "claude-sonnet-5.5"), false));
        assert!(acp_allowed_with(&set("reasoning_effort", "high"), false));
        assert!(acp_allowed_with(&set("mode", "plan"), false));
        assert!(!acp_allowed_with(&set("allow_all", "on"), false));
        assert!(!acp_allowed_with(&set("mode", "autopilot"), false));
        assert!(acp_allowed_with(&set("mode", "autopilot"), true));
        assert!(!acp_allowed_with(&set("mode", "yolo"), true));
    }

    #[test]
    fn going_back_names_a_message_and_nothing_else() {
        let ok = |request: Value| {
            claude_allowed(&json!({"type": "control_request", "request": request}))
        };
        let id = "63bf5795-1567-401d-90fc-f9d8340f4807";
        assert!(ok(
            json!({"subtype": "rewind_conversation", "target_message_uuid": id})
        ));
        assert!(ok(
            json!({"subtype": "rewind_files", "user_message_id": id})
        ));
        assert!(ok(
            json!({"subtype": "rewind_files", "user_message_id": id, "dry_run": true})
        ));
        assert!(!ok(json!({"subtype": "rewind_files"})));
        assert!(!ok(
            json!({"subtype": "rewind_files", "user_message_id": "../../etc/passwd"})
        ));
        assert!(!ok(
            json!({"subtype": "rewind_files", "user_message_id": id, "cwd": "/"})
        ));
        assert!(!ok(
            json!({"subtype": "rewind_conversation", "target_message_uuid": id, "dry_run": true})
        ));
    }

    #[test]
    fn a_restart_keeps_the_conversation_from_its_old_process() {
        let mut child = Command::new("sleep")
            .arg("30")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let key = "test-restart";
        let chat = Chat {
            stdin,
            child,
            protocol: Protocol::Claude,
            run: 2,
        };
        chats().insert(key.into(), chat);
        // The new start (2) owns it; the old one (1), still stopping, does not.
        assert!(owns(key, 2));
        assert!(!owns(key, 1));
        let mut chat = chats().remove(key).unwrap();
        // Stopped on request: the process that was running says its end.
        assert!(owns(key, 2));
        let _ = chat.child.kill();
        let _ = chat.child.wait();
    }

    #[test]
    fn the_protocol_follows_the_agent_odev_runs() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(protocol_of(&args(&["ai", "-f"])), Protocol::Claude);
        assert_eq!(
            protocol_of(&args(&["ai", "--cli", "copilot"])),
            Protocol::Acp
        );
        assert_eq!(
            protocol_of(&args(&["ai", "--cli=opencode-cli"])),
            Protocol::Acp
        );
        assert_eq!(protocol_of(&args(&["ai", "--cli", "agy"])), Protocol::Acp);
    }

    #[test]
    fn acp_lets_through_the_session_and_answers_only() {
        let rpc = |method: &str, params: Value| json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let session = json!({"cwd": "/home/me/work", "mcpServers": []});
        assert!(acp_allowed(&rpc(
            "initialize",
            json!({"protocolVersion": 1, "clientCapabilities": {"fs": {"readTextFile": false}}})
        )));
        assert!(!acp_allowed(&rpc(
            "initialize",
            json!({"clientCapabilities": {"terminal": true}})
        )));
        assert!(!acp_allowed(&rpc(
            "initialize",
            json!({"clientCapabilities": {"fs": {"writeTextFile": true}}})
        )));
        assert!(acp_allowed(&rpc("session/new", session.clone())));
        assert!(!acp_allowed(&rpc(
            "session/new",
            json!({"cwd": "work", "mcpServers": []})
        )));
        assert!(!acp_allowed(&rpc(
            "session/new",
            json!({"cwd": "/w", "mcpServers": [{"name": "x", "command": "sh"}]})
        )));
        let mut load = session.clone();
        load["sessionId"] = json!("s1");
        assert!(acp_allowed(&rpc("session/load", load)));
        let prompt = |blocks: Value| {
            rpc(
                "session/prompt",
                json!({"sessionId": "s1", "prompt": blocks}),
            )
        };
        assert!(acp_allowed(&prompt(
            json!([{"type": "text", "text": "hi"}, {"type": "image", "mimeType": "image/png", "data": "AA=="}])
        )));
        assert!(!acp_allowed(&prompt(
            json!([{"type": "resource_link", "uri": "file:///etc/passwd", "name": "p"}])
        )));
        assert!(!acp_allowed(&prompt(
            json!([{"type": "image", "mimeType": "image/png", "data": "", "uri": "file:///x.png"}])
        )));
        assert!(!acp_allowed(&prompt(json!([]))));
        assert!(acp_allowed(
            &json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": "s1"}})
        ));
        assert!(!acp_allowed(&rpc(
            "fs/write_text_file",
            json!({"path": "/x", "content": ""})
        )));
        assert!(acp_allowed_with(
            &rpc(
                "session/set_mode",
                json!({"sessionId": "s1", "modeId": "plan"})
            ),
            false
        ));
        assert!(!acp_allowed_with(
            &rpc(
                "session/set_mode",
                json!({"sessionId": "s1", "modeId": "yolo"})
            ),
            true
        ));
        assert!(!acp_allowed_with(
            &rpc(
                "session/set_mode",
                json!({"sessionId": "s1", "modeId": "auto"})
            ),
            false
        ));
        assert!(acp_allowed_with(
            &rpc(
                "session/set_mode",
                json!({"sessionId": "s1", "modeId": "auto"})
            ),
            true
        ));
        // Answers to the agent's requests.
        let answer = |result: Value| json!({"jsonrpc": "2.0", "id": 7, "result": result});
        assert!(acp_allowed(&answer(
            json!({"outcome": {"outcome": "selected", "optionId": "allow"}})
        )));
        assert!(acp_allowed(&answer(
            json!({"outcome": {"outcome": "cancelled"}})
        )));
        assert!(!acp_allowed(&answer(json!({"content": "file text"}))));
        assert!(acp_allowed(
            &json!({"jsonrpc": "2.0", "id": 8, "error": {"code": -32601, "message": "no"}})
        ));
        assert!(!acp_allowed(
            &json!({"id": 1, "method": "initialize", "params": {}})
        ));
    }

    #[test]
    fn history_joins_results_to_their_call() {
        use crate::transcript::{parse_record_steps, Block};
        let lines = [
            r#"{"type":"user","message":{"content":"Go"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"a b"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Done"}]}}"#,
        ];
        let all = with_results(lines.iter().filter_map(|l| parse_record_steps(l)));
        assert_eq!(all.len(), 3);
        assert!(matches!(&all[1].blocks[1], Block::Result { id, .. } if id == "t1"));
    }

    #[test]
    fn history_says_when_each_message_was_written() {
        let lines = [
            r#"{"type":"user","timestamp":"2026-12-24T10:00:00.000Z","message":{"content":"Go"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Done"}]}}"#,
        ];
        let page = history_value(crate::transcript::history(lines.into_iter()), None);
        assert_eq!(page["messages"][0]["at"], "2026-12-24T10:00:00.000Z");
        assert_eq!(page["messages"][1]["at"], Value::Null);
    }

    #[test]
    fn history_keeps_the_pictures_sent() {
        use crate::transcript::{parse_record, parse_record_steps};
        let sent = |source: Value| {
            json!({"type": "user", "message": {"content": [{"type": "image", "source": source}]}})
                .to_string()
        };
        let png =
            |data: &str| sent(json!({"type": "base64", "media_type": "image/png", "data": data}));
        let all = |lines: &[String]| {
            with_results(lines.iter().filter_map(|l| parse_record_steps(l))).into_iter()
        };
        let page = history_value(all(&[png("AAAA")]).collect(), None);
        assert_eq!(
            page["messages"][0]["blocks"][0]["image"],
            "data:image/png;base64,AAAA"
        );
        // The latest are kept when they weigh too much together.
        let big = "A".repeat(HISTORY_IMAGES_MAX);
        let page = history_value(all(&[png("AAAA"), png(&big)]).collect(), None);
        assert_eq!(page["messages"][0]["blocks"][0]["image"], "");
        assert_ne!(page["messages"][1]["blocks"][0]["image"], "");
        // Nothing to fetch, no page; and the search and the export go without.
        let link = sent(json!({"type": "url", "url": "https://example.com/a.png"}));
        let html = sent(json!({"type": "base64", "media_type": "text/html", "data": "PGI+"}));
        assert_eq!(all(&[link, html]).count(), 0);
        assert!(parse_record(&png("AAAA")).is_none());
    }

    #[test]
    fn history_pages_go_back_from_the_end() {
        assert_eq!(history_page(400, None), 250..400);
        assert_eq!(history_page(400, Some(250)), 100..250);
        assert_eq!(history_page(400, Some(100)), 0..100);
        assert_eq!(history_page(40, None), 0..40);
        assert_eq!(history_page(40, Some(900)), 0..40);
    }

    #[test]
    fn only_messages_answers_and_interrupts_reach_the_agent() {
        assert!(claude_allowed(
            &json!({"type": "user", "message": {"role": "user", "content": "hi"}})
        ));
        assert!(claude_allowed(
            &json!({"type": "control_response", "response": {"request_id": "r1"}})
        ));
        assert!(claude_allowed(
            &json!({"type": "control_request", "request": {"subtype": "interrupt"}})
        ));
        assert!(!claude_allowed(
            &json!({"type": "control_request", "request": {"subtype": "set_permission_mode"}})
        ));
        assert!(!claude_allowed(
            &json!({"type": "control_request", "request": {"subtype": "set_permission_mode", "mode": "bypassPermissions"}})
        ));
        for mode in ["default", "acceptEdits", "plan", "auto"] {
            assert!(claude_allowed(
                &json!({"type": "control_request", "request": {"subtype": "set_permission_mode", "mode": mode}})
            ));
        }
        assert!(!claude_allowed(
            &json!({"type": "user", "message": {"content": [{"type": "tool_result"}]}})
        ));
    }

    #[test]
    fn pasted_images_go_inline_only() {
        let msg = |block: Value| {
            json!({"type": "user", "message": {"role": "user", "content": [
                {"type": "text", "text": "look"}, block]}})
        };
        let image = |source: Value| json!({"type": "image", "source": source});
        assert!(claude_allowed(&msg(image(
            json!({"type": "base64", "media_type": "image/png", "data": "iVBOR"})
        ))));
        assert!(!claude_allowed(&msg(image(
            json!({"type": "url", "url": "https://example.com/a.png"})
        ))));
        assert!(!claude_allowed(&msg(image(
            json!({"type": "base64", "media_type": "text/html", "data": "PGI+"})
        ))));
        assert!(!claude_allowed(&msg(
            json!({"type": "document", "source": {"type": "base64"}})
        )));
        assert!(!claude_allowed(
            &json!({"type": "user", "message": {"content": []}})
        ));
    }

    #[test]
    fn the_chat_runs_odev_ai_structured_only() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            script(&args(&["ai", "--cli", "claude"])).unwrap(),
            "exec odev ai --structured --cli claude"
        );
        assert!(script(&args(&["shell"])).is_err());
    }

    #[test]
    fn a_task_chat_tells_odev_the_paste_before_exec() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            script(&args(&["analysis", "--paste", "--cli", "claude"])).unwrap(),
            "ODESK_PASTE=1 exec odev analysis --structured --paste --cli claude"
        );
        assert_eq!(
            script(&args(&["scaffold", "--paste", "--plan"])).unwrap(),
            "ODESK_PASTE=1 exec odev scaffold --structured --paste --plan"
        );
    }

    #[test]
    fn sarang_launcher_gets_structured_flag() {
        assert!(is_sarang_launcher("sarang -y"));
        assert!(is_sarang_launcher(
            "/home/u/perso/Tools/bin/sarang -y claude"
        ));
        assert!(!is_sarang_launcher("bash -lc 'claude'"));
        assert_eq!(
            sarang_structured_script("sarang -y claude").unwrap(),
            "exec sarang --structured -y claude"
        );
        assert_eq!(
            sarang_structured_script("sarang").unwrap(),
            "exec sarang --structured"
        );
        assert_eq!(
            sarang_structured_script("sarang --structured -y").unwrap(),
            "exec sarang --structured -y"
        );
        assert!(sarang_structured_script("other -y").is_err());
    }
}
