//! The agents a Claude conversation launched (its subagents), read from their own records:
//! Claude Code writes each one's messages to `<session>/subagents/agent-<id>.jsonl`, beside the
//! conversation's record, and what it was asked to do to `agent-<id>.meta.json`. Read-only, from
//! the conversation's record folder only: the same files the list and the search already read.
//! Those of the other assistants are read by `agy_subagents` and `copilot_subagents`.

use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use crate::transcript::{Block, Message};

/// The last action of an agent, as shown in its row: one short line.
const LAST_MAX: usize = 120;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Agent {
    pub(crate) id: String,
    /// Its kind (Explore, general-purpose…), as Claude Code names it.
    pub(crate) kind: String,
    /// The few words the conversation gave it, else the first line of its task.
    pub(crate) description: String,
    /// The call that launched it, to find its card in the chat.
    pub(crate) tool_use_id: String,
    /// Its whole task on one line, to find its card when no call is known (Antigravity).
    pub(crate) prompt: String,
    pub(crate) background: bool,
    pub(crate) finished: bool,
    /// When it started and last wrote, in ms since the epoch (0 when unknown).
    pub(crate) started: u64,
    pub(crate) updated: u64,
    /// The tools it used so far, and what it did or said last.
    pub(crate) steps: usize,
    pub(crate) last: String,
}

/// What the record of an agent says, kept while its file does not change: a conversation can
/// have dozens of agents, and the list is read again every few seconds while one runs.
#[derive(Clone)]
struct Scan {
    len: u64,
    modified: u64,
    started: u64,
    steps: usize,
    last: String,
    prompt: String,
}

static CACHE: Mutex<Option<HashMap<PathBuf, Scan>>> = Mutex::new(None);

fn subagents_dir(session: &str) -> Result<PathBuf, String> {
    let record = crate::sessions::session_path(session)?;
    let dir = record.with_extension("");
    Ok(dir.join("subagents"))
}

fn valid_agent_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric())
}

pub(crate) fn modified_ms(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64)
}

fn line_ms(line: &str) -> Option<u64> {
    let v: Value = serde_json::from_str(line).ok()?;
    timestamp_ms(v.get("timestamp")?.as_str()?)
}

pub(crate) fn timestamp_ms(ts: &str) -> Option<u64> {
    let dt = chrono::DateTime::parse_from_rfc3339(ts).ok()?;
    u64::try_from(dt.timestamp_millis()).ok()
}

pub(crate) fn one_line(s: &str) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(LAST_MAX) {
        Some((i, _)) => format!("{}…", flat[..i].trim_end()),
        None => flat,
    }
}

/// Its steps, its last action and its task, from the messages of its record.
fn scan_text(text: &str) -> (u64, usize, String, String) {
    let started = text.lines().next().and_then(line_ms).unwrap_or(0);
    let mut steps = 0;
    let mut last = String::new();
    let mut prompt = String::new();
    for msg in text
        .lines()
        .filter(|l| crate::transcript::may_hold_message(l))
        .filter_map(crate::transcript::parse_record)
    {
        for block in msg.blocks {
            match block {
                Block::Text(t) if msg.user => {
                    if prompt.is_empty() {
                        prompt = one_line(&t);
                    }
                }
                Block::Text(t) => last = one_line(&t),
                Block::Tool { name, summary, .. } => {
                    steps += 1;
                    last = if summary.is_empty() {
                        name
                    } else {
                        one_line(&format!("{name} · {summary}"))
                    };
                }
                _ => {}
            }
        }
    }
    (started, steps, last, prompt)
}

fn scan(path: &Path) -> Option<Scan> {
    let meta = std::fs::metadata(path).ok()?;
    let (len, modified) = (meta.len(), modified_ms(&meta));
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let cache = guard.get_or_insert_with(HashMap::new);
    if let Some(s) = cache
        .get(path)
        .filter(|s| s.len == len && s.modified == modified)
    {
        return Some(s.clone());
    }
    let text = std::fs::read_to_string(path).ok()?;
    let (started, steps, last, prompt) = scan_text(&text);
    let s = Scan {
        len,
        modified,
        started: if started > 0 { started } else { modified },
        steps,
        last,
        prompt,
    };
    cache.insert(path.to_path_buf(), s.clone());
    Some(s)
}

fn meta_str(meta: &Value, key: &str) -> String {
    meta.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn agent_of(dir: &Path, id: &str) -> Option<Agent> {
    let record = scan(&dir.join(format!("agent-{id}.jsonl")))?;
    let meta: Value = std::fs::read_to_string(dir.join(format!("agent-{id}.meta.json")))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let description = Some(meta_str(&meta, "description"))
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| record.prompt.clone());
    Some(Agent {
        id: id.to_string(),
        kind: meta_str(&meta, "agentType"),
        description,
        tool_use_id: meta_str(&meta, "toolUseId"),
        prompt: String::new(),
        background: meta.get("requestShape").and_then(Value::as_str) == Some("background"),
        finished: meta.get("finished").and_then(Value::as_bool) == Some(true),
        started: record.started,
        updated: record.modified,
        steps: record.steps,
        last: record.last,
    })
}

fn list_in(dir: &Path) -> Vec<Agent> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut agents: Vec<Agent> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let id = name
                .strip_prefix("agent-")?
                .strip_suffix(".jsonl")?
                .to_string();
            valid_agent_id(&id).then_some(id)
        })
        .filter_map(|id| agent_of(dir, &id))
        .collect();
    agents.sort_by_key(|a| a.started);
    agents
}

/// The agents the conversation `session` of the assistant `cli` launched, oldest first.
#[tauri::command]
pub async fn session_agents(session: String, cli: String) -> Result<Vec<Agent>, String> {
    tauri::async_runtime::spawn_blocking(move || match cli.as_str() {
        "agy" => crate::agy_subagents::list(&session),
        "copilot" => crate::copilot_subagents::list(&session),
        _ => Ok(list_in(&subagents_dir(&session)?)),
    })
    .await
    .map_err(|e| e.to_string())?
}

/// What agent `agent` of the conversation `session` was asked, did and answered, in the shape
/// of the chat's history: its last messages, and how many older ones are left out.
#[tauri::command]
pub async fn agent_history(session: String, agent: String, cli: String) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let other = match cli.as_str() {
            "agy" => Some(crate::agy_subagents::history(&session, &agent)?),
            "copilot" => Some(crate::copilot_subagents::history(&session, &agent)?),
            _ => None,
        };
        if let Some(all) = other {
            let all = crate::chat::with_results(all.into_iter());
            return Ok(crate::chat::history_value(all, None));
        }
        if !valid_agent_id(&agent) {
            return Err("invalid agent id".into());
        }
        let path = subagents_dir(&session)?.join(format!("agent-{agent}.jsonl"));
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let all: Vec<Message> = crate::chat::with_results(
            text.lines()
                .filter(|l| crate::transcript::may_hold_message(l))
                .filter_map(crate::transcript::parse_record_steps),
        );
        Ok(crate::chat::history_value(all, None))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_is_read_from_its_record_and_what_it_was_asked() {
        let dir = std::env::temp_dir().join(format!("odesk-subagents-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let record = [
            r#"{"type":"user","timestamp":"2026-12-22T10:00:00Z","message":{"role":"user","content":"Find the bug\nin app.js"}}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/a/app.js"}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"x"}]}}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Found   it."}]}}"#,
        ]
        .join("\n");
        std::fs::write(dir.join("agent-abc1.jsonl"), &record).unwrap();
        std::fs::write(
            dir.join("agent-abc1.meta.json"),
            r#"{"agentType":"Explore","description":"Look for the bug","toolUseId":"toolu_1","requestShape":"background","finished":true}"#,
        )
        .unwrap();
        // No meta (an older Claude Code): its task stands for its description.
        std::fs::write(
            dir.join("agent-abc2.jsonl"),
            record.replace("10:00", "11:00"),
        )
        .unwrap();
        std::fs::write(dir.join("agent-a.b.jsonl"), "").unwrap();

        let agents = list_in(&dir);
        assert_eq!(agents.len(), 2);
        let a = &agents[0];
        assert_eq!(
            (a.kind.as_str(), a.description.as_str()),
            ("Explore", "Look for the bug")
        );
        assert_eq!(a.tool_use_id, "toolu_1");
        assert!(a.background && a.finished);
        assert_eq!((a.steps, a.last.as_str()), (1, "Found it."));
        assert!(a.started < agents[1].started);
        assert_eq!(agents[1].description, "Find the bug in app.js");
        assert!(!agents[1].finished);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_answer_handed_back_is_said_and_no_step() {
        let handback = r##"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"t2","name":"SubagentHandback","input":{"message":"# Report\nAll good."}}]}}"##;
        let (_, steps, last, _) = scan_text(handback);
        assert_eq!((steps, last.as_str()), (0, "# Report All good."));
        let msg = crate::transcript::parse_record_steps(handback).unwrap();
        assert_eq!(msg.blocks, [Block::Text("# Report\nAll good.".into())]);
    }

    #[test]
    fn only_plain_agent_ids_are_read() {
        assert!(valid_agent_id("a7be11a25fdba0d23"));
        assert!(!valid_agent_id("../x"));
        assert!(!valid_agent_id(""));
    }
}
