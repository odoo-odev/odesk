//! What was said in a session: the user and assistant messages of a jsonl record,
//! without meta records and injected `<…>` blocks. The content search and the Markdown
//! export leave tool results out too; the chat's history keeps them, cut, with each call's
//! input, to show what a step did as it showed it live.

use serde_json::Value;
use std::collections::HashMap;

const TOOL_SUMMARY_MAX: usize = 80;
/// What the chat's history keeps of a tool's output or of one argument of a call: what the
/// live chat shows of it.
const STEP_TEXT_MAX: usize = 4000;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Block {
    Text(String),
    /// A picture the user sent, in base64, in the chat's history only.
    Image {
        media_type: String,
        data: String,
    },
    /// What the model thought, when the record kept it (Claude Code may leave it empty).
    Thought(String),
    Tool {
        id: String,
        name: String,
        summary: String,
        /// Its arguments, each cut, in the chat's history only.
        input: Option<Value>,
    },
    /// What call `id` gave back, cut, in the chat's history only.
    Result {
        id: String,
        ok: bool,
        output: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Message {
    pub(crate) user: bool,
    pub(crate) blocks: Vec<Block>,
    /// The record's id: what "Go back here" names.
    pub(crate) uuid: Option<String>,
    /// When it was written (ISO 8601), as the record says it.
    pub(crate) at: Option<String>,
}

/// Cheap test on the raw line: can this record hold a message at all?
pub(crate) fn may_hold_message(line: &str) -> bool {
    line.contains("\"type\":\"user\"") || line.contains("\"type\":\"assistant\"")
}

/// Cheap test on the raw line: can this record hold message text?
pub(crate) fn may_hold_text(line: &str) -> bool {
    may_hold_message(line)
        && (line.contains("\"type\":\"text\"") || line.contains("\"content\":\""))
}

fn between<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(&format!("<{tag}>"))?;
    Some(rest.split_once(&format!("</{tag}>"))?.0.trim())
}

/// A skill or command the user called, as they typed it: `/name its arguments`. One answered by
/// Claude Code itself (`/usage`) is written with its name first, and is no part of what was said.
fn called(text: &str) -> Option<String> {
    let name = between(text.strip_prefix("<command-message>")?, "command-name")?;
    let args = between(text, "command-args").unwrap_or_default();
    Some(format!("{name} {args}").trim().to_string())
}

fn visible_text(text: &str, user: bool) -> Option<Block> {
    let text = text.trim();
    if let Some(command) = user.then(|| called(text)).flatten() {
        return Some(Block::Text(command));
    }
    if text.is_empty() || (user && text.starts_with('<')) {
        return None;
    }
    Some(Block::Text(text.to_string()))
}

pub(crate) fn one_line(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let cut: String = flat.chars().take(max).collect();
    format!("{}…", cut.trim_end())
}

/// The most telling argument of a tool call, on one short line.
fn tool_summary(input: &Value) -> String {
    const KEYS: &[&str] = &[
        "command",
        "file_path",
        "path",
        "pattern",
        "url",
        "query",
        "skill",
        "description",
        "prompt",
    ];
    let preferred = KEYS
        .iter()
        .find_map(|k| input.get(*k).and_then(Value::as_str));
    let any = || {
        input
            .as_object()
            .and_then(|o| o.values().find_map(Value::as_str))
    };
    one_line(preferred.or_else(any).unwrap_or_default(), TOOL_SUMMARY_MAX)
}

pub(crate) fn cut(s: &str) -> String {
    match s.char_indices().nth(STEP_TEXT_MAX) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

/// A call's arguments with every text cut: a Write of a big file stays a page, not megabytes.
pub(crate) fn cut_input(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(cut(s)),
        Value::Array(a) => a.iter().map(cut_input).collect(),
        Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), cut_input(v))).collect(),
        other => other.clone(),
    }
}

/// How many tools an agent used, and what it did or said last.
pub(crate) fn progress(msgs: &[Message]) -> (usize, String) {
    let mut steps = 0;
    let mut last = String::new();
    for block in msgs.iter().filter(|m| !m.user).flat_map(|m| &m.blocks) {
        match block {
            Block::Text(t) => last = crate::subagents::one_line(t),
            Block::Tool { name, summary, .. } => {
                steps += 1;
                last = if summary.is_empty() {
                    name.clone()
                } else {
                    summary.clone()
                };
            }
            _ => {}
        }
    }
    (steps, last)
}

/// The text of a tool result: a string, or text blocks (images and the like left out).
fn result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => cut(s.trim()),
        Some(Value::Array(parts)) => cut(parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n")
            .trim()),
        _ => String::new(),
    }
}

fn part_block(part: &Value, user: bool, steps: bool) -> Option<Block> {
    match part.get("type").and_then(Value::as_str)? {
        "text" => visible_text(part.get("text").and_then(Value::as_str)?, user),
        "image" if steps && user => image_block(part.get("source")?),
        "thinking" if !user => {
            let text = part.get("thinking").and_then(Value::as_str)?.trim();
            (!text.is_empty()).then(|| Block::Thought(text.to_string()))
        }
        // How a sub-agent of Claude Code gives its answer: what it says, not a step.
        "tool_use" if str_of(part, "name") == "SubagentHandback" => {
            let text = str_of(part.get("input")?, "message").trim().to_string();
            (!text.is_empty()).then_some(Block::Text(text))
        }
        "tool_use" => Some(Block::Tool {
            id: str_of(part, "id"),
            name: part.get("name").and_then(Value::as_str)?.to_string(),
            summary: part.get("input").map(tool_summary).unwrap_or_default(),
            input: part.get("input").filter(|_| steps).map(cut_input),
        }),
        "tool_result" if steps => Some(Block::Result {
            id: str_of(part, "tool_use_id"),
            ok: part.get("is_error").and_then(Value::as_bool) != Some(true),
            output: result_text(part.get("content")),
        }),
        _ => None,
    }
}

/// A picture held in the record itself, of a type the chat sends: a link would be fetched.
fn image_block(source: &Value) -> Option<Block> {
    let media_type = str_of(source, "media_type");
    let inline = source.get("type").and_then(Value::as_str) == Some("base64");
    (inline && crate::chat::IMAGE_TYPES.contains(&media_type.as_str())).then(|| Block::Image {
        media_type,
        data: str_of(source, "data"),
    })
}

fn written_at(record: &Value) -> Option<String> {
    record["timestamp"].as_str().map(str::to_string)
}

fn str_of(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The message of a jsonl record, `None` for anything else or when nothing of it
/// is shown (meta records, tool results, injected tags).
pub(crate) fn parse_record(line: &str) -> Option<Message> {
    parse(line, false)
}

/// The message of a jsonl record for the chat's history: as [`parse_record`], with the
/// arguments of each call and what it gave back.
pub(crate) fn parse_record_steps(line: &str) -> Option<Message> {
    parse(line, true)
}

fn parse(line: &str, steps: bool) -> Option<Message> {
    let v: Value = serde_json::from_str(line).ok()?;
    let user = match v.get("type").and_then(Value::as_str)? {
        "user" => true,
        "assistant" => false,
        _ => return None,
    };
    if v.get("isMeta").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let blocks: Vec<Block> = match v.get("message")?.get("content")? {
        Value::String(s) => visible_text(s, user).into_iter().collect(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| part_block(p, user, steps))
            .collect(),
        _ => return None,
    };
    let uuid = v.get("uuid").and_then(Value::as_str).map(str::to_string);
    let at = written_at(&v);
    (!blocks.is_empty()).then_some(Message {
        user,
        blocks,
        uuid,
        at,
    })
}

/// What a command that worked on its own (`/code-review`) answered: Claude Code keeps it as the
/// output of a command, not as a message.
fn command_answer(line: &str) -> Option<Message> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("subtype").and_then(Value::as_str) != Some("local_command") {
        return None;
    }
    let text = between(v.get("content")?.as_str()?, "local-command-stdout")?;
    (!text.is_empty()).then(|| Message {
        user: false,
        blocks: vec![Block::Text(text.to_string())],
        uuid: None,
        at: written_at(&v),
    })
}

/// Two messages of the user's under the same parent: the conversation went back to the first
/// ("Go back here", or Esc Esc in the terminal), and the second replaced it. `None` for a tool's
/// result, and for the start of a record or of a compacted part, which have no parent.
fn typed_under(line: &str) -> Option<String> {
    let v: Value = serde_json::from_str(line).ok()?;
    let content = v.get("message")?.get("content")?;
    let result = content
        .as_array()
        .is_some_and(|parts| parts.iter().any(|p| p["type"] == "tool_result"));
    if result || v["type"] != "user" || v["isMeta"] == true {
        return None;
    }
    v["parentUuid"].as_str().map(str::to_string)
}

/// The reports in the messages of sub-agents, with the agent of each. The lines of a report are
/// indented: a closing tag at the start of one is the real one.
fn sent_reports(text: &str) -> Vec<(&str, &str)> {
    text.split("\n</agent-message>")
        .filter_map(|part| {
            let (_, rest) = part.split_once("<agent-message from=\"")?;
            rest.split_once("\">\n")
        })
        .collect()
}

/// The report in the notice that a sub-agent is done, when it is not in a message instead.
fn notified_report(text: &str) -> Option<(&str, &str)> {
    let agent = between(text, "task-id")?;
    let (_, rest) = text.split_once("<result>")?;
    let (report, _) = rest.rsplit_once("</result>")?;
    reports_elsewhere(report.trim_start())
        .is_none()
        .then_some((agent, report))
}

/// Adds to `reports` those of a record, by agent: Claude Code writes them apart from the result
/// of the call, among what it told the model. Only its own, not one the user pasted.
fn agent_reports(line: &str, reports: &mut HashMap<String, String>) {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return;
    };
    let queued = &v["attachment"];
    let (origin, text) = if queued["type"] == "queued_command" {
        (&queued["origin"], &queued["prompt"])
    } else {
        (&v["origin"], &v["message"]["content"])
    };
    let text = text.as_str().unwrap_or_default();
    let found = match origin["kind"].as_str() {
        Some("peer") => sent_reports(text),
        Some("task-notification") => notified_report(text).into_iter().collect(),
        _ => return,
    };
    for (agent, report) in found {
        reports.insert(agent.to_string(), report.to_string());
    }
}

/// The agent whose report is not in what its call gave back: sent as a message, or still to come
/// when it was sent to work in the background.
fn reports_elsewhere(output: &str) -> Option<&str> {
    if output.starts_with("This agent's report was delivered to you as a message") {
        return output.split('"').nth(1);
    }
    let launched = output.strip_prefix("Async agent launched")?;
    let (_, rest) = launched.split_once("agentId: ")?;
    rest.split_whitespace().next()
}

/// Puts each report sent as a message back in the result of its call, whole as it was live.
fn fill_reports(messages: &mut [Message], reports: &HashMap<String, String>) {
    for block in messages.iter_mut().flat_map(|m| &mut m.blocks) {
        let Block::Result { output, .. } = block else {
            continue;
        };
        if let Some(report) = reports_elsewhere(output).and_then(|agent| reports.get(agent)) {
            *output = report.clone();
        }
    }
}

/// The messages of a record for the chat's history, without those the conversation went back
/// over. The answer of a command is one only after
/// a command written as typed: the others (`/usage`) were shown apart, not in the conversation.
pub(crate) fn history<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<Message> {
    let mut out: Vec<Message> = Vec::new();
    let mut typed = false;
    // Where each message of the user's starts in `out`, by the parent it was written under.
    let mut under: HashMap<String, usize> = HashMap::new();
    let mut reports = HashMap::new();
    for line in lines {
        if line.contains("<agent-message from=") || line.contains("<task-notification>") {
            agent_reports(line, &mut reports);
        }
        if line.contains("\"subtype\":\"local_command\"") {
            out.extend(typed.then(|| command_answer(line)).flatten());
            typed = false;
        } else if may_hold_message(line) {
            if line.contains("<command-name>") {
                typed = false;
            }
            let Some(message) = parse_record_steps(line) else {
                continue;
            };
            if let Some(parent) = message.user.then(|| typed_under(line)).flatten() {
                match under.get(&parent) {
                    Some(&at) => out.truncate(at),
                    None => drop(under.insert(parent, out.len())),
                }
            }
            let first = message.blocks.first();
            typed = message.user
                && !line.contains("<command-name>")
                && matches!(first, Some(Block::Text(t)) if t.starts_with('/'));
            out.push(message);
        }
    }
    fill_reports(&mut out, &reports);
    out
}

/// The conversation in Markdown: consecutive records of the same speaker share one
/// heading, tool calls are one quoted line each.
pub(crate) fn to_markdown<'a>(title: &str, lines: impl Iterator<Item = &'a str>) -> String {
    let mut out = format!("# {}\n", one_line(title, 300));
    let mut last_user = None;
    for msg in lines
        .filter(|l| may_hold_message(l))
        .filter_map(parse_record)
    {
        if last_user != Some(msg.user) {
            out.push_str(if msg.user {
                "\n### You\n"
            } else {
                "\n### Claude\n"
            });
            last_user = Some(msg.user);
        }
        for block in msg.blocks {
            match block {
                Block::Text(t) => out.push_str(&format!("\n{t}\n")),
                Block::Thought(_) | Block::Image { .. } | Block::Result { .. } => {}
                Block::Tool { name, summary, .. } if summary.is_empty() => {
                    out.push_str(&format!("\n> 🔧 {name}\n"))
                }
                Block::Tool { name, summary, .. } => {
                    out.push_str(&format!("\n> 🔧 {name}: {summary}\n"))
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSONL: &str = r#"{"type":"user","message":{"role":"user","content":"Fix the bug"}}
{"type":"user","isMeta":true,"message":{"role":"user","content":"Caveat: meta"}}
{"type":"user","message":{"role":"user","content":"<command-name>/clear</command-name>"}}
{"type":"assistant","message":{"role":"assistant","content":[{"type":"thinking","thinking":"hm"},{"type":"text","text":"Looking."}]}}
{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","name":"Bash","input":{"command":"ls\n  -la","description":"List"}}]}}
{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"secret output"}]}}
{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Done."}]}}
{"type":"ai-title","aiTitle":"x"}
{"type":"user","message":{"role":"user","content":[{"type":"text","text":"Thanks"}]}}"#;

    #[test]
    fn what_the_conversation_went_back_over_is_left_out() {
        let user = |id: &str, parent: &str, content: Value| {
            serde_json::json!({"type":"user","uuid":id,"parentUuid":parent,"message":{"role":"user","content":content}}).to_string()
        };
        let said = |id: &str, parent: &str, text: &str| {
            serde_json::json!({"type":"assistant","uuid":id,"parentUuid":parent,"message":{"role":"assistant","content":[{"type":"text","text":text}]}}).to_string()
        };
        let result = |id: &str| {
            user(
                id,
                "a2",
                serde_json::json!([{"type":"tool_result","tool_use_id":id,"content":"x"}]),
            )
        };
        let lines = [
            user("u1", "p0", "banana".into()),
            said("a1", "u1", "ok"),
            user("u2", "a1", "cherry".into()),
            said("a2", "u2", "ok cherry"),
            // The results of two calls made together share their parent: nothing was gone back over.
            result("r1"),
            result("r2"),
            user("u3", "a1", "list".into()),
            said("a3", "u3", "banana"),
        ];
        let ids = |n: usize| -> Vec<String> {
            history(lines[..n].iter().map(String::as_str))
                .into_iter()
                .filter_map(|m| m.uuid)
                .collect()
        };
        assert_eq!(ids(6), ["u1", "a1", "u2", "a2", "r1", "r2"]);
        assert_eq!(ids(8), ["u1", "a1", "u3", "a3"]);
    }

    #[test]
    fn exports_markdown() {
        let md = to_markdown("Bug hunt", JSONL.lines());
        assert_eq!(
            md,
            "# Bug hunt\n\n### You\n\nFix the bug\n\n### Claude\n\nLooking.\n\n> 🔧 Bash: ls -la\n\nDone.\n\n### You\n\nThanks\n"
        );
    }

    #[test]
    fn keeps_the_thoughts() {
        let msg = parse_record(JSONL.lines().nth(3).unwrap()).unwrap();
        assert_eq!(msg.blocks[0], Block::Thought("hm".into()));
        let empty =
            r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":""}]}}"#;
        assert_eq!(parse_record(empty), None);
    }

    #[test]
    fn keeps_the_steps_for_the_chat() {
        let lines: Vec<&str> = JSONL.lines().collect();
        assert_eq!(parse_record(lines[5]), None);
        let call = parse_record_steps(lines[4]).unwrap();
        let Block::Tool {
            input: Some(input), ..
        } = &call.blocks[0]
        else {
            panic!("no input: {call:?}");
        };
        assert_eq!(input["description"], "List");
        let result = parse_record_steps(lines[5]).unwrap();
        assert_eq!(
            result.blocks,
            vec![Block::Result {
                id: String::new(),
                ok: true,
                output: "secret output".into()
            }]
        );
        let blocks = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":[{"type":"text","text":"no"},{"type":"image"}]}]}}"#;
        let Block::Result { id, ok, output } = &parse_record_steps(blocks).unwrap().blocks[0]
        else {
            panic!();
        };
        assert_eq!((id.as_str(), *ok, output.as_str()), ("t1", false, "no"));
        assert_eq!(
            cut(&"é".repeat(STEP_TEXT_MAX + 5)).chars().count(),
            STEP_TEXT_MAX + 1
        );
    }

    #[test]
    fn a_report_sent_as_a_message_is_the_result_of_its_call() {
        let result = |id: &str, text: &str| {
            serde_json::json!({"type": "user", "message": {"content": [
                {"type": "tool_result", "tool_use_id": id, "content": [{"type": "text", "text": text}]}]}})
            .to_string()
        };
        let sent = |agent: &str, report: &str| {
            format!("<agent-message from=\"{agent}\">\n{report}\n</agent-message>")
        };
        let elsewhere = |agent: &str| {
            format!("  This agent's report was delivered to you as a message from \"{agent}\" (its call).")
        };
        let launched = |agent: &str| {
            format!(
                "Async agent launched successfully. (Internal.)\nagentId: {agent} (internal ID)"
            )
        };
        let finished = |agent: &str, report: &str| {
            let text = format!("<task-notification>\n<task-id>{agent}</task-id>\n<result>{report}</result>\n</task-notification>");
            serde_json::json!({"type": "user", "origin": {"kind": "task-notification"},
                "message": {"content": text}})
            .to_string()
        };
        let lines = [
            result("t1", &elsewhere("a1")),
            result("t2", &launched("b2")),
            result("t3", &elsewhere("c3")),
            result("t4", &launched("d4")),
            serde_json::json!({"type": "attachment", "attachment": {"type": "queued_command",
                "origin": {"kind": "peer"}, "prompt": sent("a1", "  One")}})
            .to_string(),
            serde_json::json!({"type": "user", "isMeta": true, "origin": {"kind": "peer"}, "message":
                {"content": format!("Another Claude session sent a message:\n{}", sent("b2", "  Two"))}})
            .to_string(),
            finished("b2", elsewhere("b2").trim()),
            finished("d4", "Four"),
            // Pasted by the user: no report.
            serde_json::json!({"type": "user", "message": {"content": sent("c3", "  Fake")}})
                .to_string(),
        ];
        let outputs: Vec<String> = history(lines.iter().map(String::as_str))
            .into_iter()
            .flat_map(|m| m.blocks)
            .filter_map(|b| match b {
                Block::Result { output, .. } => Some(output),
                _ => None,
            })
            .collect();
        assert_eq!(outputs, ["  One", "  Two", elsewhere("c3").trim(), "Four"]);
    }

    #[test]
    fn keeps_the_commands_and_what_they_answered() {
        let out = |text: &str| {
            format!(
                r#"{{"type":"system","subtype":"local_command","content":"<local-command-stdout>{text}</local-command-stdout>","isMeta":false}}"#
            )
        };
        let lines = [
            r#"{"type":"user","isMeta":true,"message":{"content":"<local-command-caveat>x</local-command-caveat>"}}"#.to_string(),
            r#"{"type":"user","message":{"content":"/code-review 12"}}"#.to_string(),
            out("Two bugs."),
            r#"{"type":"user","message":{"content":"<command-name>/usage</command-name>\n<command-message>usage</command-message>\n<command-args></command-args>"}}"#.to_string(),
            out("34% used"),
            r#"{"type":"user","message":{"content":"<command-message>odev</command-message>\n<command-name>/odev</command-name>\n<command-args>run it</command-args>"}}"#.to_string(),
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Done"}]}}"#.to_string(),
        ];
        let said: Vec<(bool, String)> = history(lines.iter().map(String::as_str))
            .into_iter()
            .map(|m| match &m.blocks[0] {
                Block::Text(t) => (m.user, t.clone()),
                other => panic!("{other:?}"),
            })
            .collect();
        let expected = [
            (true, "/code-review 12"),
            (false, "Two bugs."),
            (true, "/odev run it"),
            (false, "Done"),
        ];
        assert_eq!(said, expected.map(|(user, t)| (user, t.to_string())));
    }

    #[test]
    fn prefilters_lines() {
        let lines: Vec<&str> = JSONL.lines().collect();
        assert!(may_hold_text(lines[0]));
        assert!(!may_hold_text(lines[4]));
        assert!(!may_hold_message(lines[7]));
    }

    #[test]
    fn summarizes_tool_input() {
        let input = serde_json::json!({"other": 1, "x": "a  b"});
        assert_eq!(tool_summary(&input), "a b");
        let long = serde_json::json!({"command": "x".repeat(100)});
        assert_eq!(tool_summary(&long).chars().count(), TOOL_SUMMARY_MAX + 1);
    }
}
