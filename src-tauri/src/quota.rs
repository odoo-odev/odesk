//! How much of their Claude subscription the user has used: the 5-hour session and the week,
//! as Claude Code itself reports it (`get_usage`), for the bottom of the list.
//!
//! Claude is started on its own for the question and stopped right after: no message is sent
//! (nothing is spent) and nothing is saved (`--no-session-persistence`). Only the percentages and
//! reset times come back to the page, never the account it names.

use serde::Serialize;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// Long enough for Claude to start and ask its server; the page simply shows nothing past it.
const TIMEOUT: Duration = Duration::from_secs(25);

const QUESTION: &str = concat!(
    r#"{"type":"control_request","request_id":"init","request":{"subtype":"initialize"}}"#,
    "\n",
    r#"{"type":"control_request","request_id":"quota","request":{"subtype":"get_usage"}}"#,
    "\n",
);

/// One limit: how much of it is used, in percent, and when it starts again (ISO 8601).
#[derive(Serialize, Debug, PartialEq)]
pub struct Window {
    percent: f64,
    resets_at: String,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Quota {
    session: Option<Window>,
    week: Option<Window>,
}

fn window(v: &Value) -> Option<Window> {
    let percent = v["utilization_precise"]
        .as_f64()
        .or_else(|| v["utilization"].as_f64())?;
    Some(Window {
        percent,
        resets_at: v["resets_at"].as_str().unwrap_or_default().to_string(),
    })
}

/// The two limits out of Claude's answer; none for an account without them (an API key, another
/// server).
fn quota_of(answer: &Value) -> Option<Quota> {
    if answer["rate_limits_available"] != true {
        return None;
    }
    let limits = &answer["rate_limits"];
    let quota = Quota {
        session: window(&limits["five_hour"]),
        week: window(&limits["seven_day"]),
    };
    (quota.session.is_some() || quota.week.is_some()).then_some(quota)
}

/// The answer to our question among Claude's lines.
fn answer_in(line: &str) -> Option<Value> {
    let msg: Value = serde_json::from_str(line).ok()?;
    let response = &msg["response"];
    (msg["type"] == "control_response" && response["request_id"] == "quota")
        .then(|| response["response"].clone())
}

fn ask_claude() -> Option<Quota> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let line = "exec claude -p --no-session-persistence --input-format stream-json \
                --output-format stream-json --verbose";
    let mut child = Command::new(&shell)
        .args(["-lc", &crate::login_shell_script(&shell, line)])
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // stdin stays open while Claude answers: closed, it would end before asking its server.
    let mut stdin = child.stdin.take()?;
    stdin.write_all(QUESTION.as_bytes()).ok()?;
    let out = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let found = BufReader::new(out)
            .lines()
            .map_while(Result::ok)
            .find_map(|l| answer_in(&l));
        let _ = tx.send(found);
    });
    let answer = rx.recv_timeout(TIMEOUT).ok().flatten();
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    quota_of(&answer?)
}

/// The user's Claude quota, or nothing (no Claude, no subscription limits, no answer in time).
#[tauri::command]
pub async fn claude_quota() -> Option<Quota> {
    tauri::async_runtime::spawn_blocking(ask_claude)
        .await
        .ok()
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_the_two_limits_come_back() {
        let line = json!({"type": "control_response", "response": {"subtype": "success", "request_id": "quota",
            "response": {"rate_limits_available": true, "account": {"email": "x@y.z"}, "rate_limits": {
                "five_hour": {"utilization": 2, "utilization_precise": 1.5, "resets_at": "2026-12-18T15:40:00+00:00"},
                "seven_day": {"utilization": 3, "resets_at": "2026-12-24T23:00:00+00:00"}}}}})
        .to_string();
        let quota = quota_of(&answer_in(&line).unwrap()).unwrap();
        assert_eq!(
            quota,
            Quota {
                session: Some(Window {
                    percent: 1.5,
                    resets_at: "2026-12-18T15:40:00+00:00".into()
                }),
                week: Some(Window {
                    percent: 3.0,
                    resets_at: "2026-12-24T23:00:00+00:00".into()
                }),
            }
        );
        assert!(!serde_json::to_string(&quota).unwrap().contains("x@y.z"));
    }

    #[test]
    fn no_limits_no_quota() {
        assert!(quota_of(&json!({"rate_limits_available": false})).is_none());
        assert!(
            answer_in(r#"{"type":"control_response","response":{"request_id":"init"}}"#).is_none()
        );
    }
}
