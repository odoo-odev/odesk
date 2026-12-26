//! The network of the `odev ai` sandboxes: odev asks here before the agent reaches a host its
//! profile does not allow, and says which ports of the sandbox it published on the host.
//!
//! odev announces each running session as `$XDG_RUNTIME_DIR/odev-ai-net/<id>.json`, with the
//! path of its approval socket (never mounted in the sandbox: the agent cannot answer its own
//! questions). Odesk connects to every session it finds and passes on what odev says, one
//! JSON object per line, as `net-event` `{session, message}`:
//!
//! - `{"type": "hello", id, profile, cwd, ports, …}` when connected;
//! - `{"type": "ask", id, host, port}`: a connection waits for an answer (odev refuses it
//!   after a minute without one);
//! - `{"type": "settled", id, decision}`: answered, here or in another window, or timed out;
//! - `{"type": "ports", ports}`: `{"<port in the sandbox>": <port on the host>}`.
//!
//! The answer goes back with `net_answer`: `once`, `session`, `always` or `deny`. odev keeps
//! the decision (`always` lands in its config), Odesk only relays it.

use crate::audit;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter};

/// Host of each question not answered yet, by session and question id, so that an answer is
/// journaled with the host it was about.
fn asked() -> &'static Mutex<HashMap<(String, String), String>> {
    static ASKED: OnceLock<Mutex<HashMap<(String, String), String>>> = OnceLock::new();
    ASKED.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The sessions Odesk is connected to, by id: the stream answers are written on.
fn sessions() -> &'static Mutex<HashMap<String, UnixStream>> {
    static SESSIONS: OnceLock<Mutex<HashMap<String, UnixStream>>> = OnceLock::new();
    SESSIONS.get_or_init(Default::default)
}

/// Even after a panic while it was locked: the questions of the other sessions still need answers.
fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

fn runtime_root() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("odev-ai-net")
}

#[derive(Clone, Serialize)]
struct NetEvent {
    session: Value,
    message: Value,
}

/// Look for new sessions every second, for as long as the app runs.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || loop {
        scan(&app);
        std::thread::sleep(Duration::from_secs(1));
    });
}

/// Only the user's own: without XDG_RUNTIME_DIR the folder is in the shared /tmp, where
/// another account could announce a fake session and its questions.
fn owned(meta: &std::fs::Metadata, no_others_write: bool) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    meta.uid() == uid && (!no_others_write || meta.mode() & 0o022 == 0)
}

fn scan(app: &AppHandle) {
    let root = runtime_root();
    if !std::fs::symlink_metadata(&root).is_ok_and(|m| m.is_dir() && owned(&m, true)) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && owned(&m, false)) {
            continue;
        }
        let Some(info) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        else {
            continue;
        };
        let (Some(id), Some(approve)) = (info["id"].as_str(), info["approve"].as_str()) else {
            continue;
        };
        if lock(sessions()).contains_key(id) {
            continue;
        }
        let Ok(stream) = UnixStream::connect(approve) else {
            continue;
        };
        let Ok(writer) = stream.try_clone() else {
            continue;
        };
        lock(sessions()).insert(id.to_string(), writer);
        let (app, id, info) = (app.clone(), id.to_string(), info.clone());
        std::thread::spawn(move || follow(app, id, info, stream));
    }
}

/// Pass on every line of a session until odev closes it (the run ended).
fn follow(app: AppHandle, id: String, mut info: Value, stream: UnixStream) {
    // The chat or terminal that started this run, if one did: the UI shows its sites and
    // questions there only.
    let pid = info["pid"].as_u64().and_then(|p| u32::try_from(p).ok());
    if let Some(chat) = pid.and_then(crate::chat::chat_of) {
        info["chat"] = Value::String(chat);
    } else if let Some(pty) = pid.and_then(|p| crate::pty::pty_of(&app, p)) {
        info["pty"] = Value::String(pty);
    }
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        journal(&id, &info, &message);
        let _ = app.emit(
            "net-event",
            NetEvent {
                session: info.clone(),
                message,
            },
        );
    }
    lock(sessions()).remove(&id);
    let _ = app.emit(
        "net-event",
        NetEvent {
            session: info,
            message: serde_json::json!({"type": "closed"}),
        },
    );
}

/// Journal what was decided about a host: the answer to a question (also an unanswered one, which
/// odev refuses), seen when odev says it is settled.
fn journal(session: &str, info: &Value, message: &Value) {
    let qid = message["id"].as_str().unwrap_or_default().to_string();
    let key = (session.to_string(), qid);
    match message["type"].as_str() {
        Some("ask") => {
            if let Some(host) = message["host"].as_str() {
                lock(asked()).insert(key, host.to_string());
            }
        }
        Some("settled") => {
            let host = lock(asked()).remove(&key);
            audit::record(
                "net.decision",
                serde_json::json!({
                    "host": host,
                    "decision": message["decision"],
                    "cwd": info["cwd"],
                    "profile": info["profile"],
                }),
            );
        }
        _ => {}
    }
}

fn send_json(session: &str, line: Value) -> Result<(), String> {
    let mut all = lock(sessions());
    let stream = all
        .get_mut(session)
        .ok_or_else(|| "this run has ended".to_string())?;
    stream
        .write_all(format!("{line}\n").as_bytes())
        .map_err(|e| e.to_string())
}

/// Answer a question of odev: `once`, `session`, `always` or `deny`.
#[tauri::command]
pub fn net_answer(session: String, id: String, decision: String) -> Result<(), String> {
    if !["once", "session", "always", "deny"].contains(&decision.as_str()) {
        return Err(format!("unknown decision {decision}"));
    }
    send_json(
        &session,
        serde_json::json!({"type": "answer", "id": id, "decision": decision}),
    )
}

/// Grant a host on a running session: `once`, `session` or `always`.
#[tauri::command]
pub fn net_grant(session: String, host: String, decision: String) -> Result<(), String> {
    if !["once", "session", "always"].contains(&decision.as_str()) {
        return Err(format!("unknown decision {decision}"));
    }
    audit::record(
        "net.grant",
        serde_json::json!({"host": host, "decision": decision, "session": session}),
    );
    send_json(
        &session,
        serde_json::json!({"type": "grant", "host": host, "decision": decision}),
    )
}

/// Allow `host` in the running sessions the calling window does not list in `known`: a window only
/// hears about its own folder, "Always, everywhere" is for all of them.
#[tauri::command]
pub fn net_grant_others(host: String, known: Vec<String>) {
    let others: Vec<String> = lock(sessions())
        .keys()
        .filter(|id| !known.contains(id))
        .cloned()
        .collect();
    for session in others {
        // One that has just ended needs no answer.
        let _ = net_grant(session, host.clone(), "session".into());
    }
}

/// Revoke a host from a running session, and from the allowed list of its profile when it is there
/// (odev leaves the list shared by every profile alone).
#[tauri::command]
pub fn net_revoke(session: String, host: String) -> Result<(), String> {
    audit::record(
        "net.revoke",
        serde_json::json!({"host": host, "session": session}),
    );
    send_json(
        &session,
        serde_json::json!({"type": "revoke", "host": host}),
    )
}
