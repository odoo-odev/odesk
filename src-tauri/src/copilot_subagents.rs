//! The agents a GitHub Copilot conversation launched. All it did is in one log, `events.jsonl`,
//! where the events of each agent carry its id: `subagent.started` names the call that launched it,
//! `subagent.completed` or `subagent.failed` end it. Read-only.

use crate::subagents::{one_line, timestamp_ms, Agent};
use crate::transcript::{cut, cut_input, progress, Block, Message};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

#[derive(Default)]
struct Helper {
    /// The call that launched it: its id here, and its card in the chat.
    call: String,
    kind: String,
    background: bool,
    finished: bool,
    started: u64,
    updated: u64,
    messages: Vec<Message>,
}

/// What a log says so far. It only grows, and can be big: only what was added is read again.
#[derive(Default)]
struct Log {
    read: u64,
    helpers: Vec<Helper>,
    /// The call that launched each agent, by the agent's own id.
    calls: HashMap<String, String>,
    /// What each `task` call asked.
    tasks: HashMap<String, Value>,
}

static LOGS: Mutex<Option<HashMap<PathBuf, Log>>> = Mutex::new(None);

/// A call as the chat shows it: by the names it knows, else the title Copilot gave.
fn call_block(request: &Value) -> Block {
    let none = json!({});
    let args = request.get("arguments").unwrap_or(&none);
    let (path, name) = (text(args, "path"), text(request, "name"));
    let (shown, summary, input) = match name {
        "bash" => ("Bash", text(args, "command"), args.clone()),
        "view" if !path.is_empty() => ("Read", path, json!({"file_path": path})),
        "create" if !path.is_empty() => (
            "Write",
            path,
            json!({"file_path": path, "content": text(args, "file_text")}),
        ),
        "edit" if args.get("old_str").is_some() => (
            "Edit",
            path,
            json!({"file_path": path, "old_string": text(args, "old_str"), "new_string": text(args, "new_str")}),
        ),
        "grep" => ("Grep", text(args, "pattern"), args.clone()),
        "glob" => ("Glob", text(args, "pattern"), args.clone()),
        _ => {
            let title = text(request, "toolTitle");
            let shown = if title.is_empty() { name } else { title };
            (shown, text(request, "intentionSummary"), args.clone())
        }
    };
    Block::Tool {
        id: text(request, "toolCallId").to_string(),
        name: shown.to_string(),
        summary: one_line(summary),
        input: Some(cut_input(&input)),
    }
}

fn requests(data: &Value) -> impl Iterator<Item = &Value> {
    data.get("toolRequests")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn answer_blocks(data: &Value) -> Vec<Block> {
    let mut blocks = Vec::new();
    let thought = text(data, "reasoningText").trim();
    if !thought.is_empty() {
        blocks.push(Block::Thought(thought.to_string()));
    }
    let said = text(data, "content").trim();
    if !said.is_empty() {
        blocks.push(Block::Text(said.to_string()));
    }
    blocks.extend(requests(data).map(call_block));
    blocks
}

fn result_block(data: &Value) -> Block {
    let output = match data.get("error").filter(|e| e.is_object()) {
        Some(error) => text(error, "message"),
        None => data.get("result").map_or("", |r| text(r, "content")),
    };
    Block::Result {
        id: text(data, "toolCallId").to_string(),
        ok: data.get("success").and_then(Value::as_bool) != Some(false),
        output: cut(output.trim()),
    }
}

impl Log {
    /// The agent an event is of, `None` for the conversation's own.
    fn owner(&mut self, event: &Value) -> Option<&mut Helper> {
        let agent = text(event, "agentId");
        let call = match self.calls.get(agent) {
            Some(call) => call.as_str(),
            // Older versions name the call instead.
            None => Some(text(&event["data"], "parentToolCallId"))
                .filter(|c| !c.is_empty())
                .unwrap_or(agent),
        };
        self.helpers.iter_mut().find(|h| h.call == call)
    }

    fn start(&mut self, event: &Value, at: u64) {
        let data = &event["data"];
        let call = text(data, "toolCallId").to_string();
        let agent = text(event, "agentId");
        if !agent.is_empty() {
            self.calls
                .entry(agent.to_string())
                .or_insert_with(|| call.clone());
        }
        // Sent back to work: the same agent goes on.
        if let Some(h) = self.helpers.iter_mut().find(|h| h.call == call) {
            h.finished = false;
            return;
        }
        let kind = [text(data, "agentDisplayName"), text(data, "agentName")]
            .into_iter()
            .find(|k| !k.is_empty())
            .unwrap_or_default();
        self.helpers.push(Helper {
            call,
            kind: kind.to_string(),
            background: text(data, "executionMode") == "background",
            started: at,
            updated: at,
            ..Helper::default()
        });
    }

    fn end(&mut self, data: &Value, at: u64) {
        let call = text(data, "toolCallId");
        let Some(h) = self.helpers.iter_mut().find(|h| h.call == call) else {
            return;
        };
        h.finished = true;
        h.updated = h.updated.max(at);
        let error = text(data, "error");
        if !error.is_empty() {
            h.messages
                .push(message(false, vec![Block::Text(error.to_string())], None));
        }
    }

    fn add(&mut self, line: &[u8]) {
        let Ok(event) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        // A copy of what was said before, kept to resume from.
        if event.get("checkpoint").and_then(Value::as_bool) == Some(true) {
            return;
        }
        let data = &event["data"];
        let at = timestamp_ms(text(&event, "timestamp")).unwrap_or(0);
        let (user, blocks) = match text(&event, "type") {
            "subagent.started" => return self.start(&event, at),
            "subagent.completed" | "subagent.failed" => return self.end(data, at),
            "assistant.message" => {
                for r in requests(data).filter(|r| text(r, "name") == "task") {
                    let args = r.get("arguments").cloned().unwrap_or_default();
                    self.tasks.insert(text(r, "toolCallId").to_string(), args);
                }
                (false, answer_blocks(data))
            }
            "tool.execution.complete" => (true, vec![result_block(data)]),
            "user.message" => (
                true,
                vec![Block::Text(text(data, "content").trim().to_string())],
            ),
            _ => return,
        };
        let when = event.get("timestamp").and_then(Value::as_str);
        if let Some(h) = self.owner(&event) {
            h.updated = h.updated.max(at);
            if !blocks.is_empty() {
                h.messages.push(message(user, blocks, when));
            }
        }
    }

    /// Reads what was added to the file; a line still being written waits for its end.
    fn follow(&mut self, path: &Path) -> std::io::Result<()> {
        let mut file = std::fs::File::open(path)?;
        if file.metadata()?.len() < self.read {
            *self = Log::default();
        }
        file.seek(SeekFrom::Start(self.read))?;
        let mut raw = Vec::new();
        file.read_to_end(&mut raw)?;
        let whole = raw.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        for line in raw[..whole].split(|b| *b == b'\n') {
            self.add(line);
        }
        self.read += whole as u64;
        Ok(())
    }

    fn task(&self, call: &str, key: &str) -> &str {
        self.tasks.get(call).map_or("", |t| text(t, key))
    }

    fn agents(&self) -> Vec<Agent> {
        self.helpers
            .iter()
            .map(|h| {
                let (steps, last) = progress(&h.messages);
                let prompt = self.task(&h.call, "prompt");
                Agent {
                    id: h.call.clone(),
                    kind: h.kind.clone(),
                    description: Some(self.task(&h.call, "description").to_string())
                        .filter(|d| !d.is_empty())
                        .unwrap_or_else(|| one_line(prompt)),
                    tool_use_id: h.call.clone(),
                    prompt: prompt.split_whitespace().collect::<Vec<_>>().join(" "),
                    background: h.background,
                    finished: h.finished,
                    started: h.started,
                    updated: h.updated,
                    steps,
                    last,
                }
            })
            .collect()
    }

    fn history(&self, call: &str) -> Option<Vec<Message>> {
        let h = self.helpers.iter().find(|h| h.call == call)?;
        let task = self.task(call, "prompt").trim();
        let mut all = h.messages.clone();
        if !task.is_empty() {
            // Its own first message is the same task.
            let typed = |m: &Message| m.user && matches!(m.blocks[..], [Block::Text(_)]);
            if all.first().is_some_and(typed) {
                all.remove(0);
            }
            all.insert(0, message(true, vec![Block::Text(task.to_string())], None));
        }
        Some(all)
    }
}

/// What the user or the assistant said in a line of a log.
pub(crate) struct Spoken {
    pub(crate) user: bool,
    pub(crate) text: String,
    pub(crate) at: Option<String>,
}

/// What this line of a log says, for the search.
pub(crate) fn said(line: &str) -> Option<String> {
    spoken(line).map(|s| s.text)
}

/// What the user or the assistant said in this line of a log: not its agents' words, nor the
/// copies kept to resume from.
pub(crate) fn spoken(line: &str) -> Option<Spoken> {
    if !line.contains("user.message") && !line.contains("assistant.message") {
        return None;
    }
    let event: Value = serde_json::from_str(line).ok()?;
    let data = &event["data"];
    let own = text(&event, "agentId").is_empty() && text(data, "parentToolCallId").is_empty();
    let spoken = matches!(text(&event, "type"), "user.message" | "assistant.message");
    if !own || !spoken || event["checkpoint"] == true {
        return None;
    }
    let content = text(data, "content").trim();
    (!content.is_empty()).then(|| Spoken {
        user: text(&event, "type") == "user.message",
        text: content.to_string(),
        at: event["timestamp"].as_str().map(str::to_string),
    })
}

fn message(user: bool, blocks: Vec<Block>, at: Option<&str>) -> Message {
    Message {
        user,
        blocks,
        uuid: None,
        at: at.map(str::to_string),
    }
}

fn with_log<T>(path: PathBuf, read: impl FnOnce(&Log) -> T) -> Result<T, String> {
    let mut guard = LOGS.lock().unwrap_or_else(|e| e.into_inner());
    let log = guard
        .get_or_insert_with(HashMap::new)
        .entry(path.clone())
        .or_default();
    log.follow(&path).map_err(|e| e.to_string())?;
    Ok(read(log))
}

pub(crate) fn list(session: &str) -> Result<Vec<Agent>, String> {
    match crate::agents::session_log("copilot", session) {
        Some(path) => with_log(path, Log::agents),
        None => Ok(Vec::new()),
    }
}

/// What `agent`, launched by the conversation `session`, was asked, did and answered.
pub(crate) fn history(session: &str, agent: &str) -> Result<Vec<Message>, String> {
    let path =
        crate::agents::session_log("copilot", session).ok_or("this conversation has no log")?;
    with_log(path, |log| log.history(agent))?.ok_or_else(|| "agent not found".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: &str, agent: Option<&str>, data: Value) -> String {
        let mut e =
            json!({"type": kind, "id": "x", "timestamp": "2026-12-26T19:18:36Z", "data": data});
        if let Some(a) = agent {
            e["agentId"] = json!(a);
        }
        format!("{e}\n")
    }

    fn start() -> String {
        let task = json!({"description": "Look for the bug", "prompt": "Find it.\nRead only.", "agent_type": "explore"});
        [
            event(
                "assistant.message",
                None,
                json!({"content": "", "toolRequests": [
                {"toolCallId": "c1", "name": "task", "arguments": task}]}),
            ),
            event(
                "subagent.started",
                Some("a1"),
                json!({"toolCallId": "c1", "agentName": "explore",
                "agentDisplayName": "Explore", "executionMode": "background"}),
            ),
            event(
                "user.message",
                Some("a1"),
                json!({"content": "Find it.\nRead only."}),
            ),
            event(
                "assistant.message",
                Some("a1"),
                json!({"content": "Looking", "toolRequests": [
                {"toolCallId": "c2", "name": "view", "arguments": {"path": "/a/app.js"}}]}),
            ),
            event(
                "tool.execution.complete",
                Some("a1"),
                json!({"toolCallId": "c2", "success": true, "result": {"content": "code"}}),
            ),
            event(
                "assistant.message",
                None,
                json!({"content": "The conversation's own words"}),
            ),
        ]
        .concat()
    }

    #[test]
    fn what_was_said_leaves_out_its_agents() {
        let line = |v: Value| said(&v.to_string());
        let asked = json!({"type": "user.message", "data": {"content": " HBO? "}});
        assert_eq!(line(asked).as_deref(), Some("HBO?"));
        let answer = json!({"type": "assistant.message", "data": {"content": "Yes"}});
        assert_eq!(line(answer).as_deref(), Some("Yes"));
        for other in [
            json!({"type": "assistant.message", "agentId": "a", "data": {"content": "x"}}),
            json!({"type": "assistant.message", "data": {"content": "x", "parentToolCallId": "c"}}),
            json!({"type": "assistant.message", "checkpoint": true, "data": {"content": "x"}}),
            json!({"type": "assistant.message", "data": {"content": ""}}),
            json!({"type": "tool.execution.complete", "data": {"content": "user.message"}}),
        ] {
            assert_eq!(line(other), None);
        }
    }

    #[test]
    fn an_agent_is_followed_as_the_log_grows() {
        let path = std::env::temp_dir().join(format!("odesk-copilot-{}.jsonl", std::process::id()));
        let end = event(
            "assistant.message",
            Some("a1"),
            json!({"content": "# Found"}),
        ) + &event(
            "subagent.completed",
            Some("a1"),
            json!({"toolCallId": "c1", "agentName": "explore"}),
        );
        // The last line is cut: it is still being written.
        let all = start() + &end;
        let part = start().len() + 20;
        std::fs::write(&path, &all[..part]).unwrap();
        let mut log = Log::default();
        log.follow(&path).unwrap();
        let a = &log.agents()[0];
        assert_eq!(
            (a.id.as_str(), a.kind.as_str(), a.description.as_str()),
            ("c1", "Explore", "Look for the bug")
        );
        assert_eq!(a.prompt, "Find it. Read only.");
        assert!(a.background && !a.finished && a.started > 0);
        assert_eq!((a.steps, a.last.as_str()), (1, "/a/app.js"));

        std::fs::write(&path, &all).unwrap();
        log.follow(&path).unwrap();
        let a = &log.agents()[0];
        assert!(a.finished);
        assert_eq!((a.steps, a.last.as_str()), (1, "# Found"));

        let msgs = crate::chat::with_results(log.history("c1").unwrap().into_iter());
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[0].blocks, [Block::Text("Find it.\nRead only.".into())]);
        assert!(matches!(&msgs[1].blocks[1], Block::Tool { name, .. } if name == "Read"));
        assert!(
            matches!(&msgs[1].blocks[2], Block::Result { ok: true, output, .. } if output == "code")
        );
        assert_eq!(msgs[2].blocks, [Block::Text("# Found".into())]);
        assert!(log.history("c9").is_none());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn an_older_log_names_the_call_and_a_failure_says_why() {
        let mut log = Log::default();
        for line in [
            event(
                "subagent.started",
                None,
                json!({"toolCallId": "c1", "agentName": "task"}),
            ),
            event(
                "assistant.message",
                None,
                json!({"parentToolCallId": "c1", "content": "Hm"}),
            ),
            event(
                "subagent.failed",
                None,
                json!({"toolCallId": "c1", "error": "No quota left"}),
            ),
        ] {
            log.add(line.as_bytes());
        }
        let a = &log.agents()[0];
        assert!(a.finished);
        assert_eq!(a.last, "No quota left");
        assert_eq!(log.history("c1").unwrap().len(), 2);
    }
}
