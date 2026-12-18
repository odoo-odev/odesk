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

fn script(args: &[String]) -> Result<String, String> {
    #[cfg(debug_assertions)]
    if std::env::var_os("ODESK_CHAT_DIRECT").is_some() {
        return Ok(DIRECT.to_string());
    }
    if args.first().map(String::as_str) != Some("ai") {
        return Err("only odev ai can be shown as a chat".into());
    }
    let mut args = args.to_vec();
    args.insert(1, "--structured".into());
    Ok(format!("exec {}", crate::pty::odev_command(args)?))
}

fn stop(mut chat: Chat) {
    // SIGTERM, not SIGKILL: odev then stops its sandbox and its database cleanly.
    if let Ok(pid) = i32::try_from(chat.child.id()) {
        // SAFETY: kill has no memory preconditions; the pid is our own child's.
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
    let _ = chat.child.wait();
}

/// Start the conversation `id` as a chat in `cwd`. Returns the command line, for the record.
#[tauri::command]
pub fn chat_spawn(
    app: AppHandle,
    window: Window,
    id: String,
    args: Vec<String>,
    cwd: Option<String>,
) -> Result<String, String> {
    let line = script(&args)?;
    if let Some(old) = chats().remove(&id) {
        stop(old);
    }
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let mut cmd = Command::new(&shell);
    cmd.args(["-lc", &crate::login_shell_script(&shell, &line)])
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

    if let Some(err) = stderr {
        let (app, target, ev) = (app.clone(), target.clone(), format!("chat-log-{id}"));
        std::thread::spawn(move || {
            for text in BufReader::new(err).lines().map_while(Result::ok) {
                let _ = app.emit_to(target.as_str(), &ev, text);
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
                let _ = app.emit_to(target.as_str(), &line_ev, text);
            }
            let code = chats()
                .remove(&key)
                .and_then(|mut c| c.child.wait().ok())
                .and_then(|s| s.code());
            let _ = app.emit_to(target.as_str(), &exit_ev, code);
        });
    }
    chats().insert(id, Chat { stdin, child });
    // As the user would type it: the `exec` only spares a shell.
    Ok(line.trim_start_matches("exec ").to_string())
}

/// Images the user pasted or dropped, sent inline: no file is written, nothing is read on disk.
const IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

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

/// What the page may send: a message of the user, an answer to a permission request, or a
/// request to stop the current answer. Nothing else reaches the agent.
fn allowed(msg: &Value) -> bool {
    match msg["type"].as_str() {
        Some("user") => user_content(&msg["message"]["content"]),
        Some("control_response") => msg["response"]["request_id"].is_string(),
        Some("control_request") => {
            matches!(
                msg["request"]["subtype"].as_str(),
                Some("interrupt" | "initialize")
            )
        }
        _ => false,
    }
}

/// Send one JSON message to the conversation `id`.
#[tauri::command]
pub fn chat_send(id: String, message: Value) -> Result<(), String> {
    if !allowed(&message) {
        return Err("message not allowed".into());
    }
    let mut all = chats();
    let chat = all.get_mut(&id).ok_or("this conversation has ended")?;
    writeln!(chat.stdin, "{message}").map_err(|e| e.to_string())?;
    chat.stdin.flush().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn chat_kill(id: String) {
    let chat = chats().remove(&id);
    if let Some(chat) = chat {
        stop(chat);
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

fn history_json(msg: crate::transcript::Message) -> Value {
    use crate::transcript::Block;
    let blocks: Vec<Value> = msg
        .blocks
        .into_iter()
        .map(|b| match b {
            Block::Text(text) => serde_json::json!({"text": text}),
            Block::Tool { name, summary } => serde_json::json!({"tool": name, "summary": summary}),
        })
        .collect();
    serde_json::json!({"user": msg.user, "blocks": blocks})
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
        let all: Vec<_> = text
            .lines()
            .filter(|l| crate::transcript::may_hold_message(l))
            .filter_map(crate::transcript::parse_record)
            .collect();
        let page = history_page(all.len(), before);
        let hidden = page.start;
        let messages: Vec<Value> = all
            .into_iter()
            .skip(page.start)
            .take(page.len())
            .map(history_json)
            .collect();
        Ok(serde_json::json!({"messages": messages, "hidden": hidden}))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
        assert!(allowed(
            &json!({"type": "user", "message": {"role": "user", "content": "hi"}})
        ));
        assert!(allowed(
            &json!({"type": "control_response", "response": {"request_id": "r1"}})
        ));
        assert!(allowed(
            &json!({"type": "control_request", "request": {"subtype": "interrupt"}})
        ));
        assert!(!allowed(
            &json!({"type": "control_request", "request": {"subtype": "set_permission_mode"}})
        ));
        assert!(!allowed(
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
        assert!(allowed(&msg(image(
            json!({"type": "base64", "media_type": "image/png", "data": "iVBOR"})
        ))));
        assert!(!allowed(&msg(image(
            json!({"type": "url", "url": "https://example.com/a.png"})
        ))));
        assert!(!allowed(&msg(image(
            json!({"type": "base64", "media_type": "text/html", "data": "PGI+"})
        ))));
        assert!(!allowed(&msg(
            json!({"type": "document", "source": {"type": "base64"}})
        )));
        assert!(!allowed(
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
}
