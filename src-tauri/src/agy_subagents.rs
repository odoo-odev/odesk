//! The agents an Antigravity (Gemini) conversation launched. Each is a conversation of its own:
//! a row of `conversation_summaries.db` naming its parent, and a log under `brain/<id>/`, in one
//! file or in numbered chunks. What it was asked is in its parent's log. Read-only.

use crate::subagents::{modified_ms, one_line, timestamp_ms, Agent};
use crate::transcript::{cut, cut_input, progress, Block, Message};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn root() -> Option<PathBuf> {
    Some(dirs::home_dir()?.join(".gemini").join("antigravity-cli"))
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn flat(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ------------------------------------------------------------------- its log

/// The files of a log, in order: its chunks, then the file they are cut from. The complete log
/// when there is one: the compact one cuts long texts.
fn log_files(root: &Path, id: &str) -> Vec<PathBuf> {
    let logs = root
        .join("brain")
        .join(id)
        .join(".system_generated")
        .join("logs");
    ["transcript_full", "transcript"]
        .into_iter()
        .map(|name| {
            let mut files: Vec<PathBuf> = std::fs::read_dir(logs.join("chunks").join(name))
                .map(|d| d.flatten().map(|e| e.path()).collect())
                .unwrap_or_default();
            files.retain(|p| p.extension().is_some_and(|e| e == "jsonl"));
            files.sort();
            let whole = logs.join(format!("{name}.jsonl"));
            files.extend(whole.is_file().then_some(whole));
            files
        })
        .find(|files| !files.is_empty())
        .unwrap_or_default()
}

/// The steps of a log, by number: one written again as it went on counts once, as it is last.
/// Chunks are joined before they are cut in lines, as a line may go on in the next one.
fn parse_steps(raw: &[u8]) -> Vec<Value> {
    let mut steps = BTreeMap::new();
    for line in raw.split(|b| *b == b'\n') {
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if let Some(n) = v.get("step_index").and_then(Value::as_u64) {
            steps.insert(n, v);
        }
    }
    steps.into_values().collect()
}

#[derive(Default)]
struct Log {
    /// Size and time of each file: the log is parsed again only when they change.
    stamp: Vec<(u64, u64)>,
    updated: u64,
    steps: Vec<Value>,
}

static LOGS: Mutex<Option<HashMap<PathBuf, Arc<Log>>>> = Mutex::new(None);

/// Size and time of each file.
fn stamp_of(files: &[PathBuf]) -> Vec<(u64, u64)> {
    files
        .iter()
        .filter_map(|p| std::fs::metadata(p).ok())
        .map(|m| (m.len(), modified_ms(&m)))
        .collect()
}

fn read_steps(files: &[PathBuf]) -> Vec<Value> {
    let mut raw = Vec::new();
    for path in files {
        // The whole file starts on a line of its own, whatever the last chunk ended with.
        if path.parent().is_some_and(|d| d.ends_with("logs")) {
            raw.push(b'\n');
        }
        raw.extend(std::fs::read(path).unwrap_or_default());
    }
    parse_steps(&raw)
}

fn read_log(root: &Path, id: &str) -> Arc<Log> {
    let files = log_files(root, id);
    let stamp = stamp_of(&files);
    let key = root.join(id);
    let mut guard = LOGS.lock().unwrap_or_else(|e| e.into_inner());
    let logs = guard.get_or_insert_with(HashMap::new);
    if let Some(log) = logs.get(&key).filter(|l| l.stamp == stamp) {
        return log.clone();
    }
    let log = Arc::new(Log {
        updated: stamp.iter().map(|s| s.1).max().unwrap_or(0),
        stamp,
        steps: read_steps(&files),
    });
    logs.insert(key, log.clone());
    log
}

/// The arguments of a call. The compact log writes each as JSON inside a string.
fn args_of(call: &Value) -> Value {
    let plain = |v: &Value| match v {
        Value::String(s) if s.starts_with(['"', '[', '{']) => {
            serde_json::from_str(s).unwrap_or_else(|_| v.clone())
        }
        other => other.clone(),
    };
    match call.get("args") {
        Some(Value::Object(o)) => o.iter().map(|(k, v)| (k.clone(), plain(v))).collect(),
        _ => json!({}),
    }
}

fn calls_of(step: &Value) -> impl Iterator<Item = &Value> {
    step.get("tool_calls")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

/// A call as the chat shows it: the names it knows for a command and a file read, else the words
/// Gemini gave for it. Its answer to the conversation that launched it is what it says, no step.
fn call_block(call: &Value, id: String) -> Block {
    let name = text(call, "name");
    let args = args_of(call);
    let words = text(&args, "toolSummary");
    let (name, summary, input) = match name {
        "send_message" if !text(&args, "Message").is_empty() => {
            return Block::Text(text(&args, "Message").to_string())
        }
        "run_command" => {
            let command = text(&args, "CommandLine");
            let shown = if words.is_empty() { command } else { words };
            (
                "Bash",
                shown,
                json!({"command": command, "description": words}),
            )
        }
        "read_file" if !text(&args, "Path").is_empty() => {
            let path = text(&args, "Path");
            ("Read", path, json!({"file_path": path}))
        }
        _ if !words.is_empty() => (words, "", args.clone()),
        _ => (name, "", args.clone()),
    };
    Block::Tool {
        id,
        name: name.to_string(),
        summary: one_line(summary),
        input: Some(cut_input(&input)),
    }
}

/// What a tool gave back, without the times Gemini writes above it.
fn output_of(step: &Value) -> String {
    let content = text(step, "content");
    let body: Vec<&str> = content
        .lines()
        .skip_while(|l| l.starts_with("Created At:") || l.starts_with("Completed At:"))
        .collect();
    cut(body.join("\n").trim())
}

/// The messages of a log. `task`: what it was asked, when its parent's log says it; its own first
/// step has it among instructions meant for the model.
fn messages(steps: &[Value], task: &str) -> Vec<Message> {
    let mut out = Vec::new();
    let mut waiting: VecDeque<String> = VecDeque::new();
    for (i, step) in steps.iter().enumerate() {
        let content = text(step, "content").trim();
        let source = text(step, "source");
        let (user, blocks) = if source != "MODEL" {
            // The later notes of the system are for the model only.
            let said = if i == 0 && !task.is_empty() {
                task
            } else {
                content
            };
            if said.is_empty() || (i > 0 && source == "SYSTEM") {
                continue;
            }
            (true, vec![Block::Text(said.to_string())])
        } else if text(step, "type") == "PLANNER_RESPONSE" {
            waiting.clear();
            let mut blocks = Vec::new();
            let thought = text(step, "thinking").trim();
            if !thought.is_empty() {
                blocks.push(Block::Thought(thought.to_string()));
            }
            if !content.is_empty() {
                blocks.push(Block::Text(content.to_string()));
            }
            for (n, call) in calls_of(step).enumerate() {
                let id = format!("{}-{n}", step["step_index"]);
                waiting.push_back(id.clone());
                blocks.push(call_block(call, id));
            }
            (false, blocks)
        } else {
            // What the calls gave back follows them, in their order.
            let Some(id) = waiting.pop_front() else {
                continue;
            };
            let failed = text(step, "status") == "ERROR"
                || step
                    .get("exit_code")
                    .and_then(Value::as_i64)
                    .is_some_and(|c| c != 0);
            let output = output_of(step);
            (
                true,
                vec![Block::Result {
                    id,
                    ok: !failed,
                    output,
                }],
            )
        };
        if !blocks.is_empty() {
            out.push(Message {
                user,
                blocks,
                uuid: None,
                at: step
                    .get("created_at")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            });
        }
    }
    out
}

/// What the user and the assistant said in a conversation, for the search. The user's words are
/// followed by notes for the model, left out.
fn said_in(root: &Path, id: &str) -> Vec<String> {
    let words = |step: &Value| {
        let content = text(step, "content");
        let said = match text(step, "source") {
            "SYSTEM" => return None,
            "MODEL" if text(step, "type") != "PLANNER_RESPONSE" => return None,
            "MODEL" => content,
            _ => content
                .split_once("<USER_REQUEST>")
                .and_then(|(_, rest)| rest.split_once("</USER_REQUEST>"))
                .map_or(content, |(request, _)| request),
        };
        Some(said.trim().to_string()).filter(|s| !s.is_empty())
    };
    read_steps(&log_files(root, id))
        .iter()
        .filter_map(words)
        .collect()
}

pub(crate) fn said(id: &str) -> Vec<String> {
    root()
        .filter(|_| valid_id(id))
        .map_or_else(Vec::new, |r| said_in(&r, id))
}

/// The assistant's last words in a log, and when it said them.
fn last_answer_in(steps: &[Value]) -> Option<(String, Option<String>)> {
    steps.iter().rev().find_map(|step| {
        let content = text(step, "content").trim();
        let answer = text(step, "source") == "MODEL" && text(step, "type") == "PLANNER_RESPONSE";
        let at = step["created_at"].as_str().map(str::to_string);
        (answer && !content.is_empty()).then(|| (content.to_string(), at))
    })
}

pub(crate) fn last_answer(id: &str) -> Option<(String, Option<String>)> {
    let root = root().filter(|_| valid_id(id))?;
    last_answer_in(&read_steps(&log_files(&root, id)))
}

/// When the log of `id` last changed (ms) and its size; `None` without one.
pub(crate) fn log_stamp(id: &str) -> Option<(u64, u64)> {
    let root = root().filter(|_| valid_id(id))?;
    let stamp = stamp_of(&log_files(&root, id));
    let changed = stamp.iter().map(|s| s.1).max()?;
    Some((changed, stamp.iter().map(|s| s.0).sum()))
}

// ----------------------------------------------------------- who launched what

struct Launch {
    kind: String,
    role: String,
    prompt: String,
}

/// The agents a conversation launched, from its log: one per call, or several in one.
fn launches(steps: &[Value]) -> Vec<Launch> {
    let mut out = Vec::new();
    for call in steps.iter().flat_map(calls_of) {
        if text(call, "name") != "invoke_subagent" {
            continue;
        }
        let args = args_of(call);
        let each = match args.get("Subagents").and_then(Value::as_array) {
            Some(list) => list.clone(),
            None => vec![args],
        };
        out.extend(each.iter().map(|a| Launch {
            kind: text(a, "TypeName").to_string(),
            role: text(a, "Role").to_string(),
            prompt: text(a, "Prompt").to_string(),
        }));
    }
    out.retain(|l| !l.prompt.trim().is_empty());
    out
}

struct Row {
    id: String,
    title: String,
    idle: bool,
}

fn children(db: &Path, parent: &str) -> rusqlite::Result<Vec<Row>> {
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_millis(500))?;
    let mut stmt = conn.prepare(
        "SELECT conversation_id, COALESCE(title, ''), \
                COALESCE(killed, 0) NOT IN (0, '0', 'false') \
                OR (COALESCE(status, '') = 'CASCADE_RUN_STATUS_IDLE' \
                    AND COALESCE(not_fully_idle, 0) IN (0, '0', 'false')) \
         FROM conversation_summaries WHERE parent_conversation_id = ?1 AND nesting_depth > 0",
    )?;
    let rows = stmt.query_map([parent], |r| {
        Ok(Row {
            id: r.get(0)?,
            title: r.get(1)?,
            idle: r.get(2)?,
        })
    })?;
    rows.collect()
}

/// An agent, its log, and the call that launched it when its parent's log has it.
type Child = (Row, Arc<Log>, Option<Launch>);

/// Each child with what it was asked: the call whose task is in the child's first step.
fn launched(root: &Path, parent: &str) -> Result<Vec<Child>, String> {
    let db = root.join("conversation_summaries.db");
    if !db.is_file() {
        return Ok(Vec::new());
    }
    let mut rows: Vec<(Row, Arc<Log>)> = children(&db, parent)
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|r| valid_id(&r.id))
        .map(|r| {
            let log = read_log(root, &r.id);
            (r, log)
        })
        .collect();
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    rows.sort_by_key(|(_, log)| started(log));
    let mut calls = launches(&read_log(root, parent).steps);
    Ok(rows
        .into_iter()
        .map(|(row, log)| {
            let first = flat(log.steps.first().map_or("", |s| text(s, "content")));
            let at = calls.iter().position(|l| first.contains(&flat(&l.prompt)));
            let launch = at.map(|i| calls.remove(i));
            (row, log, launch)
        })
        .collect())
}

fn started(log: &Log) -> u64 {
    log.steps
        .first()
        .and_then(|s| timestamp_ms(text(s, "created_at")))
        .unwrap_or(log.updated)
}

fn list_in(root: &Path, parent: &str) -> Result<Vec<Agent>, String> {
    let agents = launched(root, parent)?
        .into_iter()
        .map(|(row, log, launch)| {
            let (steps, last) = progress(&messages(&log.steps, ""));
            let launch = launch.unwrap_or(Launch {
                kind: String::new(),
                role: String::new(),
                prompt: String::new(),
            });
            let description = [launch.role, one_line(&launch.prompt), row.title]
                .into_iter()
                .find(|d| !d.is_empty())
                .unwrap_or_default();
            Agent {
                id: row.id,
                // "self": a copy of the assistant, which says nothing to the user.
                kind: Some(launch.kind)
                    .filter(|k| k != "self")
                    .unwrap_or_default(),
                description,
                tool_use_id: String::new(),
                prompt: flat(&launch.prompt),
                background: false,
                // Idle before its first step: not started yet.
                finished: row.idle && log.steps.len() > 1,
                started: started(&log),
                updated: log.updated,
                steps,
                last,
            }
        })
        .collect();
    Ok(agents)
}

pub(crate) fn list(parent: &str) -> Result<Vec<Agent>, String> {
    match root() {
        Some(root) if valid_id(parent) => list_in(&root, parent),
        _ => Ok(Vec::new()),
    }
}

fn history_in(root: &Path, parent: &str, agent: &str) -> Result<Vec<Message>, String> {
    let (_, log, launch) = launched(root, parent)?
        .into_iter()
        .find(|(row, ..)| row.id == agent)
        .ok_or("agent not found")?;
    Ok(messages(
        &log.steps,
        launch.as_ref().map_or("", |l| &l.prompt),
    ))
}

/// What `agent`, launched by the conversation `parent`, was asked, did and answered.
pub(crate) fn history(parent: &str, agent: &str) -> Result<Vec<Message>, String> {
    if !valid_id(parent) || !valid_id(agent) {
        return Err("invalid agent id".into());
    }
    history_in(&root().ok_or("no home folder")?, parent, agent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_answer_is_the_models_last_words() {
        let step = |source: &str, kind: &str, content: &str| serde_json::json!({"source": source, "type": kind, "content": content, "created_at": "T"});
        let steps = [
            step("MODEL", "PLANNER_RESPONSE", "first"),
            step("MODEL", "PLANNER_RESPONSE", " second "),
            step("MODEL", "PLANNER_RESPONSE", ""),
            step("MODEL", "RUN_COMMAND", "output"),
            step("USER_EXPLICIT", "USER_INPUT", "thanks"),
        ];
        let (said, at) = last_answer_in(&steps).unwrap();
        assert_eq!((said.as_str(), at.as_deref()), ("second", Some("T")));
        assert_eq!(last_answer_in(&steps[3..]), None);
    }

    const CHILD: &str = "51dfa067-02fd";

    fn write(root: &Path, id: &str, file: &str, content: &str) {
        let path = root
            .join("brain")
            .join(id)
            .join(".system_generated/logs")
            .join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn store(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("odesk-agy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let db = Connection::open(root.join("conversation_summaries.db")).unwrap();
        db.execute_batch(&format!(
            "CREATE TABLE conversation_summaries (conversation_id TEXT, title TEXT, status TEXT, \
               parent_conversation_id TEXT, nesting_depth INT, not_fully_idle NUMERIC, killed NUMERIC);
             INSERT INTO conversation_summaries VALUES
               ('{CHILD}', '', 'CASCADE_RUN_STATUS_IDLE', 'top', 1, 0, 0),
               ('busy', 'Busy one', 'CASCADE_RUN_STATUS_RUNNING', 'top', 1, 1, 0),
               ('stranger', '', 'CASCADE_RUN_STATUS_IDLE', 'other', 1, 0, 0);"
        ))
        .unwrap();
        let ask = json!({"step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE", "tool_calls": [
            {"name": "invoke_subagent", "args": {"Subagents": [
                {"TypeName": "self", "Role": "Infra Auditor", "Prompt": "Audit it.\nRead only."}]}}]});
        write(&root, "top", "transcript_full.jsonl", &ask.to_string());
        let steps = [
            json!({"step_index": 0, "source": "SYSTEM", "type": "SYSTEM_MESSAGE", "created_at": "2026-12-26T19:18:36Z",
                "content": "The following is a <SYSTEM_MESSAGE>\nAudit it.\nRead only.\n</SYSTEM_MESSAGE>"}),
            json!({"step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE", "thinking": "Hm", "tool_calls": [
                {"name": "read_file", "args": {"Path": "/a/b.py"}},
                {"name": "run_command", "args": {"CommandLine": "ls", "toolSummary": "List the files"}}]}),
            json!({"step_index": 2, "source": "MODEL", "type": "GENERIC", "status": "DONE",
                "content": "Created At: x\nCompleted At: y\nthe file"}),
            json!({"step_index": 3, "source": "MODEL", "type": "GENERIC", "status": "DONE", "exit_code": 2, "content": "no"}),
            json!({"step_index": 4, "source": "MODEL", "type": "PLANNER_RESPONSE", "tool_calls": [
                {"name": "send_message", "args": {"Recipient": "top", "Message": "# Report"}}]}),
        ];
        let all = steps.map(|s| s.to_string()).join("\n");
        // Cut in the middle of a line, as chunks may be.
        let (a, b) = all.split_at(all.len() / 2);
        write(&root, CHILD, "chunks/transcript_full/00000000.jsonl", a);
        write(&root, CHILD, "chunks/transcript_full/00000001.jsonl", b);
        root
    }

    #[test]
    fn the_agents_of_a_conversation_are_listed_with_their_task_and_state() {
        let root = store("list");
        let mut agents = list_in(&root, "top").unwrap();
        agents.sort_by_key(|a| !a.finished);
        assert_eq!(agents.len(), 2);
        let a = &agents[0];
        assert_eq!(
            (a.id.as_str(), a.description.as_str()),
            (CHILD, "Infra Auditor")
        );
        assert_eq!(a.prompt, "Audit it. Read only.");
        assert!(a.finished && a.kind.is_empty() && a.started > 0);
        assert_eq!((a.steps, a.last.as_str()), (2, "# Report"));
        assert_eq!(agents[1].description, "Busy one");
        assert!(!agents[1].finished);
        assert!(list_in(&root, "nobody").unwrap().is_empty());
        assert!(list_in(Path::new("/nonexistent"), "top")
            .unwrap()
            .is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn what_was_said_leaves_out_the_tools_and_the_notes_for_the_model() {
        let root = store("said");
        let steps = [
            json!({"step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT",
                "content": "<USER_REQUEST>\nHBO or Amazon?\n</USER_REQUEST>\n<ADDITIONAL_METADATA>x</ADDITIONAL_METADATA>"}),
            json!({"step_index": 1, "source": "SYSTEM", "type": "SYSTEM_MESSAGE", "content": "note"}),
            json!({"step_index": 2, "source": "MODEL", "type": "GENERIC", "content": "a file"}),
            json!({"step_index": 3, "source": "MODEL", "type": "PLANNER_RESPONSE", "thinking": "Hm", "content": "HBO."}),
            json!({"step_index": 4, "source": "USER_EXPLICIT", "type": "USER_INPUT", "content": "thanks"}),
        ];
        let log = steps.map(|s| s.to_string()).join("\n");
        write(&root, "films", "transcript.jsonl", &log);
        assert_eq!(
            said_in(&root, "films"),
            ["HBO or Amazon?", "HBO.", "thanks"]
        );
        assert!(said_in(&root, "nobody").is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn its_work_is_read_across_chunks_with_what_each_call_gave() {
        let root = store("read");
        let msgs = crate::chat::with_results(history_in(&root, "top", CHILD).unwrap().into_iter());
        assert_eq!(
            msgs[0].blocks,
            [Block::Text("Audit it.\nRead only.".into())]
        );
        let blocks = &msgs[1].blocks;
        assert!(matches!(&blocks[1], Block::Tool { name, .. } if name == "Read"));
        assert!(
            matches!(&blocks[2], Block::Tool { name, summary, .. } if name == "Bash" && summary == "List the files")
        );
        assert_eq!(
            blocks[3],
            Block::Result {
                id: "1-0".into(),
                ok: true,
                output: "the file".into()
            }
        );
        assert!(matches!(&blocks[4], Block::Result { id, ok: false, .. } if id == "1-1"));
        assert_eq!(msgs[2].blocks, [Block::Text("# Report".into())]);
        assert!(history_in(&root, "top", "stranger").is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn arguments_written_as_text_are_read_too() {
        let call = json!({"name": "read_file", "args": {"Path": "\"/a\"", "Max": "10"}});
        assert_eq!(args_of(&call), json!({"Path": "/a", "Max": "10"}));
    }

    #[test]
    fn only_plain_ids_are_read() {
        assert!(valid_id("51dfa067-02fd-4f85-a786-8de31df3de3d"));
        assert!(!valid_id("../x"));
        assert!(!valid_id(""));
    }
}
