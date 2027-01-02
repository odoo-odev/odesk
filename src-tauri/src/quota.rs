//! How much of their subscription the user has used with the agent of the conversation in front
//! of them, for the bottom of the list. Each agent is asked the way it reports it itself:
//!
//! - Claude: `get_usage` on its JSON stream (the figures of `/usage`): the 5-hour session, the
//!   week and the weekly limit of a model that has its own (Fable). Started for the question
//!   only: no message is sent, nothing is saved.
//! - Antigravity: `agy usage --json`: the same two windows, per model family.
//! - Copilot: GitHub's account answer (`gh api`), the monthly premium requests.
//!
//! No usable answer (not signed in, too slow) is an error, apart from an agent without limits.
//! Only percentages, reset times and model family names reach the page, never the account.

use serde::Serialize;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// Long enough for an agent to start and ask its server; the page simply shows nothing past it.
const TIMEOUT: Duration = Duration::from_secs(25);

const CLAUDE_QUESTION: &str = concat!(
    r#"{"type":"control_request","request_id":"init","request":{"subtype":"initialize"}}"#,
    "\n",
    r#"{"type":"control_request","request_id":"quota","request":{"subtype":"get_usage"}}"#,
    "\n",
);

/// One limit: its model family (Antigravity's, or the model a Claude limit is kept to, else empty), its window (`session`, `week` or
/// `month`), how much of it is used in percent and when it starts again (ISO 8601, or empty).
#[derive(Serialize, Debug, PartialEq)]
pub struct Limit {
    group: String,
    window: &'static str,
    percent: f64,
    resets_at: String,
}

fn limit(group: &str, window: &'static str, percent: f64, resets_at: &Value) -> Limit {
    Limit {
        group: group.to_string(),
        window,
        percent: percent.clamp(0.0, 100.0),
        resets_at: resets_at.as_str().unwrap_or_default().to_string(),
    }
}

// ------------------------------------------------------------------ Claude
fn claude_window(v: &Value, window: &'static str) -> Option<Limit> {
    let percent = v["utilization_precise"]
        .as_f64()
        .or_else(|| v["utilization"].as_f64())?;
    Some(limit("", window, percent, &v["resets_at"]))
}

/// The weekly limits kept to one model (`model_scoped`), else the older per-model fields.
fn claude_model_limits(limits: &Value) -> Vec<Limit> {
    let scoped = limits["model_scoped"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let named: Vec<(String, &Value)> = if scoped.is_empty() {
        [("Opus", "seven_day_opus"), ("Sonnet", "seven_day_sonnet")]
            .into_iter()
            .map(|(name, key)| (name.to_string(), &limits[key]))
            .collect()
    } else {
        scoped
            .iter()
            .filter_map(|m| Some((m["display_name"].as_str()?.to_string(), m)))
            .collect()
    };
    named
        .into_iter()
        .filter_map(|(name, v)| claude_window(v, "week").map(|l| Limit { group: name, ..l }))
        .collect()
}

/// Claude's limits: the session, the week, then each model's own week; empty for an account
/// without them (an API key), `None` when the answer is not one.
fn claude_limits(answer: &Value) -> Option<Vec<Limit>> {
    if !answer["rate_limits_available"].as_bool()? {
        return Some(vec![]);
    }
    let limits = &answer["rate_limits"];
    let found: Vec<Limit> = [
        claude_window(&limits["five_hour"], "session"),
        claude_window(&limits["seven_day"], "week"),
    ]
    .into_iter()
    .flatten()
    .chain(claude_model_limits(limits))
    .collect();
    // Limits announced, none given: Claude could not read them.
    (!found.is_empty()).then_some(found)
}

/// The answer to our question among Claude's lines.
fn claude_answer_in(line: &str) -> Option<Value> {
    let msg: Value = serde_json::from_str(line).ok()?;
    let response = &msg["response"];
    (msg["type"] == "control_response" && response["request_id"] == "quota")
        .then(|| response["response"].clone())
}

fn spawn(line: &str, stdin: bool) -> Option<Child> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    Command::new(&shell)
        .args(["-lc", &crate::login_shell_script(&shell, line)])
        .current_dir(std::env::temp_dir())
        .stdin(if stdin { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

/// Waits for `read` on the child's output, at most [`TIMEOUT`], and stops the child either way.
fn within_timeout<T: Send + 'static>(
    mut child: Child,
    read: impl FnOnce(std::process::ChildStdout) -> Option<T> + Send + 'static,
) -> Option<T> {
    let out = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(read(out));
    });
    let found = rx.recv_timeout(TIMEOUT).ok().flatten();
    let _ = child.kill();
    let _ = child.wait();
    found
}

fn ask_claude() -> Option<Vec<Limit>> {
    let line = "exec claude -p --no-session-persistence --input-format stream-json \
                --output-format stream-json --verbose";
    let mut child = spawn(line, true)?;
    // stdin stays open while Claude answers: closed, it would end before asking its server.
    let Some(mut stdin) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    if stdin.write_all(CLAUDE_QUESTION.as_bytes()).is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    }
    let answer = within_timeout(child, |out| {
        BufReader::new(out)
            .lines()
            .map_while(Result::ok)
            .find_map(|l| claude_answer_in(&l))
    });
    drop(stdin);
    claude_limits(&answer?)
}

// ------------------------------------------------------------------ Antigravity, Copilot
fn json_of(line: &str) -> Option<Value> {
    let child = spawn(line, false)?;
    within_timeout(child, |mut out| {
        let mut text = String::new();
        out.read_to_string(&mut text).ok()?;
        serde_json::from_str(&text).ok()
    })
}

/// `agy usage --json`: per model family, the remaining part of its 5-hour and weekly windows;
/// `None` when the answer is not one.
fn agy_limits(answer: &Value) -> Option<Vec<Limit>> {
    let groups = answer["command"]["data"]["groups"].as_array()?;
    let limits = groups
        .iter()
        .flat_map(|g| {
            let name = g["name"].as_str().unwrap_or_default().to_string();
            let buckets = g["buckets"].as_array().cloned().unwrap_or_default();
            buckets.into_iter().filter_map(move |b| {
                let window = match b["window"].as_str()? {
                    "5h" => "session",
                    "weekly" => "week",
                    _ => return None,
                };
                let left = b["remaining_fraction"].as_f64()?;
                Some(limit(&name, window, (1.0 - left) * 100.0, &b["reset_time"]))
            })
        })
        .collect();
    Some(limits)
}

/// GitHub's account answer: the monthly premium requests, unless they are unlimited;
/// `None` when the answer is not one (`gh` prints GitHub's errors as JSON too).
fn copilot_limits(answer: &Value) -> Option<Vec<Limit>> {
    let premium = &answer["quota_snapshots"]["premium_interactions"];
    if premium["unlimited"] == true {
        return Some(vec![]);
    }
    let used = 100.0 - premium["percent_remaining"].as_f64()?;
    let resets_at = &answer["quota_reset_date_utc"];
    Some(vec![limit("", "month", used, resets_at)])
}

/// The quota of `agent`'s subscription: empty for an agent that reports none, an error when it
/// gave no usable answer in time.
#[tauri::command]
pub async fn agent_quota(agent: String) -> Result<Vec<Limit>, String> {
    tauri::async_runtime::spawn_blocking(move || match agent.as_str() {
        "claude" => ask_claude(),
        "agy" => json_of("exec agy usage --json").and_then(|v| agy_limits(&v)),
        "copilot" => json_of("exec gh api /copilot_internal/user").and_then(|v| copilot_limits(&v)),
        _ => Some(vec![]),
    })
    .await
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "no answer".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn claude_gives_its_windows_and_model_weeks() {
        let line = json!({"type": "control_response", "response": {"subtype": "success", "request_id": "quota",
            "response": {"rate_limits_available": true, "account": {"email": "x@y.z"}, "rate_limits": {
                "five_hour": {"utilization": 2, "utilization_precise": 1.5, "resets_at": "2026-12-18T15:40:00+00:00"},
                "seven_day": {"utilization": 3, "resets_at": "2026-12-24T23:00:00+00:00"}}}}})
        .to_string();
        let limits = claude_limits(&claude_answer_in(&line).unwrap()).unwrap();
        assert_eq!(
            limits,
            vec![
                limit("", "session", 1.5, &json!("2026-12-18T15:40:00+00:00")),
                limit("", "week", 3.0, &json!("2026-12-24T23:00:00+00:00")),
            ]
        );
        assert!(!serde_json::to_string(&limits).unwrap().contains("x@y.z"));
        let fable = json!({"rate_limits_available": true, "rate_limits": {
            "seven_day_opus": {"utilization": 9, "resets_at": "x"},
            "model_scoped": [{"display_name": "Fable", "utilization": 20, "utilization_precise": 19.9,
                "resets_at": "2026-12-24T23:00:00+00:00"}]}});
        assert_eq!(
            claude_limits(&fable).unwrap(),
            vec![Limit {
                group: "Fable".into(),
                ..limit("", "week", 19.9, &json!("2026-12-24T23:00:00+00:00"))
            }]
        );
        let older = json!({"rate_limits_available": true, "rate_limits": {
            "seven_day_opus": {"utilization": 9, "resets_at": "x"}, "seven_day_sonnet": null}});
        let older = claude_limits(&older).unwrap();
        assert_eq!(older[0].group, "Opus");
        assert_eq!(older.len(), 1);
        let no_limits = json!({"rate_limits_available": false});
        assert_eq!(claude_limits(&no_limits), Some(vec![]));
        assert!(claude_answer_in(
            r#"{"type":"control_response","response":{"request_id":"init"}}"#
        )
        .is_none());
    }

    #[test]
    fn antigravity_gives_each_family_its_windows() {
        let answer = json!({"command": {"data": {"groups": [{"name": "Gemini Models", "buckets": [
            {"window": "weekly", "remaining_fraction": 0.55, "reset_time": "2026-12-19T21:51:22Z"},
            {"window": "5h", "remaining_fraction": 1.0}]}]}}});
        let limits = agy_limits(&answer).unwrap();
        assert_eq!(limits.len(), 2);
        assert_eq!(
            (limits[0].window, limits[0].group.as_str()),
            ("week", "Gemini Models")
        );
        assert!((limits[0].percent - 45.0).abs() < 1e-9);
        assert_eq!(
            (
                limits[1].window,
                limits[1].percent,
                limits[1].resets_at.as_str()
            ),
            ("session", 0.0, "")
        );
    }

    #[test]
    fn copilot_gives_its_month_unless_unlimited() {
        let answer = json!({"login": "someone", "quota_reset_date_utc": "2027-01-01T00:00:00.000Z",
            "quota_snapshots": {"premium_interactions": {"percent_remaining": 41.4, "unlimited": false}}});
        let limits = copilot_limits(&answer).unwrap();
        assert_eq!(limits.len(), 1);
        assert_eq!(limits[0].window, "month");
        assert!((limits[0].percent - 58.6).abs() < 1e-9);
        assert!(!serde_json::to_string(&limits).unwrap().contains("someone"));
        let unlimited = json!({"quota_snapshots": {"premium_interactions": {"percent_remaining": 100.0, "unlimited": true}}});
        assert_eq!(copilot_limits(&unlimited), Some(vec![]));
    }

    #[test]
    fn an_answer_without_figures_is_not_an_absence_of_limits() {
        assert_eq!(claude_limits(&Value::Null), None);
        let unread = json!({"rate_limits_available": true, "rate_limits": null});
        assert_eq!(claude_limits(&unread), None);
        assert_eq!(agy_limits(&json!({"error": "not signed in"})), None);
        assert_eq!(copilot_limits(&json!({"message": "Bad credentials"})), None);
    }
}
