//! Where a conversation was left, in a few lines: the recap Claude Code writes by itself once its
//! terminal is left alone (`away_summary`), as long as nothing was said since; else the start of
//! the last answer. Only read, nothing is asked to a model. OpenCode: none.

use crate::transcript::{one_line, parse_record, Block};
use crate::{agents, agy_subagents, copilot_subagents, sessions};
use serde::Serialize;
use serde_json::Value;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

const TEXT_MAX: usize = 400;
/// The end of a record read first, then more of it until something is found.
const TAIL: u64 = 512 * 1024;

#[derive(Serialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Recap,
    Last,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Recap {
    kind: Kind,
    text: String,
    /// When it was written (ISO 8601).
    at: Option<String>,
}

impl Recap {
    fn new(kind: Kind, text: &str, at: Option<String>) -> Option<Self> {
        let text = one_line(&plain(text), TEXT_MAX);
        (!text.is_empty()).then_some(Self { kind, text, at })
    }
}

/// `text` without the Markdown marks that only get in the way on one line.
fn plain(text: &str) -> String {
    text.lines()
        .filter(|l| !l.trim_start().starts_with("```"))
        .map(|l| l.trim_start().trim_start_matches('#'))
        .collect::<Vec<_>>()
        .join("\n")
        .replace("**", "")
        .replace('`', "")
}

/// The recap a line of Claude Code's record holds, with its time.
pub(crate) fn away_summary(line: &str) -> Option<(String, Option<String>)> {
    if !line.contains("\"subtype\":\"away_summary\"") {
        return None;
    }
    let v: Value = serde_json::from_str(line).ok()?;
    if v["type"] != "system" || v["subtype"] != "away_summary" {
        return None;
    }
    let text = v["content"].as_str()?.trim();
    // "(turn off recaps in /config)": about Claude Code, not the conversation.
    let text = match text.rfind('(') {
        Some(i) if text[i..].ends_with("/config)") => text[..i].trim_end(),
        _ => text,
    };
    let at = v["timestamp"].as_str().map(str::to_string);
    (!text.is_empty()).then(|| (text.to_string(), at))
}

/// In Claude Code's record, the last recap or, once something was said after it, the last answer.
fn in_claude<'a>(lines: impl Iterator<Item = &'a str>) -> Option<Recap> {
    let mut recap = None;
    let mut last = None;
    for line in lines {
        if let Some((text, at)) = away_summary(line) {
            recap = Recap::new(Kind::Recap, &text, at);
            continue;
        }
        if line.contains("\"isSidechain\":true") || line.contains("\"isApiErrorMessage\":true") {
            continue;
        }
        let Some(message) = parse_record(line) else {
            continue;
        };
        let said = message.blocks.iter().rev().find_map(|b| match b {
            Block::Text(t) => Some(t),
            _ => None,
        });
        if let Some(text) = said {
            recap = None;
            if !message.user {
                last = Recap::new(Kind::Last, text, message.at);
            }
        }
    }
    recap.or(last)
}

fn in_copilot<'a>(lines: impl Iterator<Item = &'a str>) -> Option<Recap> {
    lines
        .filter_map(copilot_subagents::spoken)
        .filter(|s| !s.user)
        .last()
        .and_then(|s| Recap::new(Kind::Last, &s.text, s.at))
}

/// The last `size` bytes of `path`, from the start of a line, and whether that is all of it.
fn tail(path: &Path, size: u64) -> io::Result<(String, bool)> {
    let mut f = File::open(path)?;
    let start = f.metadata()?.len().saturating_sub(size);
    f.seek(SeekFrom::Start(start))?;
    let mut raw = Vec::new();
    f.read_to_end(&mut raw)?;
    let text = String::from_utf8_lossy(&raw).into_owned();
    if start == 0 {
        return Ok((text, true));
    }
    // Its first line is cut.
    let whole = text.split_once('\n').map(|(_, rest)| rest.to_string());
    Ok((whole.unwrap_or_default(), false))
}

/// What `read` finds nearest the end of `path`, without reading all of a long record.
fn from_end(path: &Path, read: impl Fn(&str) -> Option<Recap>) -> Option<Recap> {
    let mut size = TAIL;
    loop {
        let (text, all) = tail(path, size).ok()?;
        let found = read(&text);
        if found.is_some() || all {
            return found;
        }
        size *= 8;
    }
}

fn recap_of(agent: &str, id: &str) -> Option<Recap> {
    match agent {
        "claude" => from_end(&sessions::session_path(id).ok()?, |t| in_claude(t.lines())),
        "copilot" => from_end(&agents::session_log("copilot", id)?, |t| {
            in_copilot(t.lines())
        }),
        "agy" => {
            let (text, at) = agy_subagents::last_answer(id)?;
            Recap::new(Kind::Last, &text, at)
        }
        _ => None,
    }
}

/// Where the conversation `id` of `agent` was left; `None` when there is nothing to say.
#[tauri::command]
pub async fn session_recap(agent: String, id: String) -> Option<Recap> {
    tauri::async_runtime::spawn_blocking(move || recap_of(&agent, &id))
        .await
        .ok()
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASK: &str = r#"{"type":"user","message":{"content":"go on"},"timestamp":"T1"}"#;
    const ANSWER: &str = r###"{"type":"assistant","message":{"content":[{"type":"text","text":"## Done\nThe **tabs** are `fixed`."}]},"timestamp":"T2"}"###;
    const AWAY: &str = r#"{"type":"system","subtype":"away_summary","content":"Tabs fixed (0.76.1). Next: push. (turn off recaps in /config)","timestamp":"T3"}"#;
    const RESULT: &str = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"x","content":"ok"}]},"timestamp":"T4"}"#;

    fn found(lines: &[&str]) -> Option<(Kind, String, String)> {
        in_claude(lines.iter().copied()).map(|r| (r.kind, r.text, r.at.unwrap_or_default()))
    }

    #[test]
    fn the_recap_counts_until_something_is_said() {
        let recap = (
            Kind::Recap,
            "Tabs fixed (0.76.1). Next: push.".into(),
            "T3".into(),
        );
        let last = (Kind::Last, "Done The tabs are fixed.".into(), "T2".into());
        assert_eq!(found(&[ASK, ANSWER, AWAY]), Some(recap.clone()));
        assert_eq!(found(&[ASK, ANSWER, AWAY, RESULT]), Some(recap));
        assert_eq!(found(&[ASK, ANSWER, AWAY, ASK]), Some(last.clone()));
        assert_eq!(found(&[AWAY, ASK, ANSWER]), Some(last));
        assert_eq!(found(&[ASK]), None);
    }

    #[test]
    fn a_message_quoting_a_recap_is_not_one() {
        let quoted = serde_json::json!({"type": "user", "message": {"content": AWAY}}).to_string();
        assert_eq!(away_summary(&quoted), None);
    }

    #[test]
    fn a_sub_agent_and_an_error_are_not_the_answer() {
        let with = |field: &str| ANSWER.replacen('{', &format!("{{\"{field}\":true,"), 1);
        assert_eq!(found(&[&with("isSidechain")]), None);
        assert_eq!(found(&[&with("isApiErrorMessage")]), None);
    }

    #[test]
    fn copilots_last_answer() {
        let said = |kind: &str, text: &str| {
            serde_json::json!({"type": kind, "timestamp": "T", "data": {"content": text}})
                .to_string()
        };
        let lines = [
            said("assistant.message", "one"),
            said("assistant.message", "two"),
            said("user.message", "three"),
        ];
        let r = in_copilot(lines.iter().map(String::as_str)).unwrap();
        assert_eq!(
            (r.text.as_str(), r.at.as_deref(), r.kind),
            ("two", Some("T"), Kind::Last)
        );
    }

    #[test]
    fn a_long_record_is_read_from_its_end() {
        let path = std::env::temp_dir().join(format!("odesk-recap-{}.jsonl", std::process::id()));
        let filler = format!("{RESULT}\n").repeat(TAIL as usize / RESULT.len() + 1);
        std::fs::write(&path, format!("{ANSWER}\n{filler}")).unwrap();
        assert!(!tail(&path, TAIL).unwrap().1);
        let r = from_end(&path, |t| in_claude(t.lines())).unwrap();
        assert_eq!(r.text, "Done The tabs are fixed.");
        let _ = std::fs::remove_file(&path);
    }
}
