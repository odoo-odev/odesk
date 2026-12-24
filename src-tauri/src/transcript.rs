//! What was said in a session: the user and assistant messages of a jsonl record,
//! without meta records and injected `<…>` blocks. The content search and the Markdown
//! export leave tool results out too; the chat's history keeps them, cut, with each call's
//! input, to show what a step did as it showed it live.

use serde_json::Value;

const TOOL_SUMMARY_MAX: usize = 80;
/// What the chat's history keeps of a tool's output or of one argument of a call: what the
/// live chat shows of it.
const STEP_TEXT_MAX: usize = 4000;

#[derive(Debug, PartialEq)]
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

#[derive(Debug, PartialEq)]
pub(crate) struct Message {
    pub(crate) user: bool,
    pub(crate) blocks: Vec<Block>,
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

fn visible_text(text: &str, user: bool) -> Option<Block> {
    let text = text.trim();
    if text.is_empty() || (user && text.starts_with('<')) {
        return None;
    }
    Some(Block::Text(text.to_string()))
}

fn one_line(s: &str, max: usize) -> String {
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

fn cut(s: &str) -> String {
    match s.char_indices().nth(STEP_TEXT_MAX) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

/// A call's arguments with every text cut: a Write of a big file stays a page, not megabytes.
fn cut_input(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(cut(s)),
        Value::Array(a) => a.iter().map(cut_input).collect(),
        Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), cut_input(v))).collect(),
        other => other.clone(),
    }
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
    (!blocks.is_empty()).then_some(Message { user, blocks })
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
