//! Secret scan of a conversation's folders, run by `odev ai-scan --format json` (gitleaks behind
//! it). Only rules, files and lines come back from odev, never a secret value, and the journal
//! keeps even less: the status, the count and the rule names.

use crate::audit;
use crate::odev::shell_quote;
use crate::system::{run_with, Out};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::Path;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(180);
const MAX_PATHS: usize = 16;

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
pub struct Finding {
    rule: String,
    file: String,
    line: u64,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct ScanReport {
    /// `clean`, `findings`, `unavailable` (gitleaks missing…), `absent` (odev without the
    /// command) or `error` (no usable answer).
    status: String,
    scanned: Vec<String>,
    findings: Vec<Finding>,
    failed: Vec<String>,
}

#[derive(Deserialize)]
struct Raw {
    status: String,
    #[serde(default)]
    scanned: Vec<String>,
    #[serde(default)]
    findings: Vec<Finding>,
    #[serde(default)]
    failed: Vec<String>,
}

#[derive(Deserialize)]
struct RawGitleaks {
    #[serde(rename = "RuleID", default)]
    rule_id: String,
    #[serde(rename = "File", default)]
    file: String,
    #[serde(rename = "StartLine", default)]
    start_line: u64,
}

fn bare(status: &str) -> ScanReport {
    ScanReport {
        status: status.into(),
        scanned: vec![],
        findings: vec![],
        failed: vec![],
    }
}

/// Build the shell command to run for secret scanning.
/// When `template` is empty, uses `odev ai-scan --format json {dirs} 2>/dev/null`.
/// Custom templates may use `{dirs}` (all folders) or `{dir}` (first folder); if neither is
/// present, the quoted folders are appended.
fn build_command(template: Option<&str>, dirs: &[String]) -> String {
    let quoted: Vec<String> = dirs.iter().map(|d| shell_quote(d)).collect();
    let all = quoted.join(" ");
    let tpl = template.map(str::trim).filter(|s| !s.is_empty());
    match tpl {
        None => format!("odev ai-scan --format json {all} 2>/dev/null"),
        Some(t) => {
            if t.contains("{dirs}") || t.contains("{dir}") {
                let first = quoted.first().map(String::as_str).unwrap_or("");
                t.replace("{dirs}", &all).replace("{dir}", first)
            } else {
                format!("{t} {all}")
            }
        }
    }
}

/// The report in odev's output: a JSON line, possibly after log lines, or a raw gitleaks JSON
/// array when a custom gitleaks command is configured. An odev too old for the command only
/// prints "not found" (and still exits 0).
fn parse(out: &Out, scanned: &[String]) -> ScanReport {
    let raw = out
        .text
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with('{'))
        .find_map(|l| serde_json::from_str::<Raw>(l).ok());
    if let Some(r) = raw {
        return if matches!(r.status.as_str(), "clean" | "findings" | "unavailable") {
            ScanReport {
                status: r.status,
                scanned: r.scanned,
                findings: r.findings,
                failed: r.failed,
            }
        } else {
            bare("error")
        };
    }

    // Custom gitleaks command: JSON array (or empty output with exit code 0).
    let trimmed = out.text.trim();
    if let Some(start) = trimmed.find('[') {
        if let Ok(leaks) = serde_json::from_str::<Vec<RawGitleaks>>(&trimmed[start..]) {
            let findings: Vec<Finding> = leaks
                .into_iter()
                .map(|l| Finding {
                    rule: l.rule_id,
                    file: l.file,
                    line: l.start_line,
                })
                .collect();
            return ScanReport {
                status: if findings.is_empty() {
                    "clean"
                } else {
                    "findings"
                }
                .into(),
                scanned: scanned.to_vec(),
                findings,
                failed: vec![],
            };
        }
    }
    if trimmed.is_empty() && out.code == Some(0) {
        return ScanReport {
            status: "clean".into(),
            scanned: scanned.to_vec(),
            findings: vec![],
            failed: vec![],
        };
    }

    if out.code == Some(127) || out.text.contains("not found") {
        bare("absent")
    } else {
        bare("error")
    }
}

fn rules(findings: &[Finding]) -> Vec<&str> {
    let mut names: Vec<&str> = findings.iter().map(|f| f.rule.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    names
}

fn secrets_scan_sync(paths: Vec<String>, command: Option<String>) -> Result<ScanReport, String> {
    let mut dirs: Vec<String> = paths
        .iter()
        .filter_map(|p| Path::new(p).canonicalize().ok())
        .filter(|p| p.is_dir())
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    dirs.sort();
    dirs.dedup();
    dirs.truncate(MAX_PATHS);
    if dirs.is_empty() {
        return Err("no folder to scan".into());
    }
    let cmd = build_command(command.as_deref(), &dirs);
    let report = parse(&run_with(&cmd, TIMEOUT), &dirs);
    audit::record(
        "secrets.scan",
        json!({
            "status": report.status,
            "folders": dirs.len(),
            "findings": report.findings.len(),
            "rules": rules(&report.findings),
        }),
    );
    Ok(report)
}

#[tauri::command]
pub async fn secrets_scan(
    paths: Vec<String>,
    command: Option<String>,
) -> Result<ScanReport, String> {
    tauri::async_runtime::spawn_blocking(move || secrets_scan_sync(paths, command))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(code: i32, text: &str) -> Out {
        Out {
            code: Some(code),
            text: text.into(),
        }
    }

    #[test]
    fn parses_findings_after_a_log_line() {
        let text = "[i] Loading commands\n{\"status\":\"findings\",\"scanned\":[\"/a\"],\"findings\":[{\"rule\":\"aws-key\",\"file\":\"/a/x.py\",\"line\":3},{\"rule\":\"aws-key\",\"file\":\"/a/y.py\",\"line\":9}],\"failed\":[]}\n";
        let r = parse(&out(1, text), &[]);
        assert_eq!(r.status, "findings");
        assert_eq!(r.findings.len(), 2);
        assert_eq!(r.findings[0].line, 3);
        assert_eq!(rules(&r.findings), vec!["aws-key"]);
    }

    #[test]
    fn parses_clean_and_unavailable() {
        let clean = parse(
            &out(
                0,
                "{\"status\":\"clean\",\"scanned\":[\"/a\"],\"findings\":[],\"failed\":[]}",
            ),
            &[],
        );
        assert_eq!((clean.status.as_str(), clean.scanned.len()), ("clean", 1));
        let missing = parse(
            &out(
                2,
                "{\"status\":\"unavailable\",\"scanned\":[],\"findings\":[],\"failed\":[]}",
            ),
            &[],
        );
        assert_eq!(missing.status, "unavailable");
    }

    #[test]
    fn an_old_odev_or_garbage_is_not_a_crash() {
        assert_eq!(
            parse(&out(0, "[-] Command 'ai-scan' not found"), &[]).status,
            "absent"
        );
        assert_eq!(parse(&out(127, ""), &[]).status, "absent");
        assert_eq!(parse(&out(2, "Traceback…"), &[]).status, "error");
        assert_eq!(
            parse(&out(0, "{\"status\":\"weird\"}"), &[]).status,
            "error"
        );
        let killed = Out {
            code: None,
            text: String::new(),
        };
        assert_eq!(parse(&killed, &[]).status, "error");
    }

    #[test]
    fn parses_raw_gitleaks_json_and_builds_custom_command() {
        let dirs = vec!["/tmp/a".to_string(), "/tmp/b".to_string()];
        assert_eq!(
            build_command(None, &dirs),
            "odev ai-scan --format json '/tmp/a' '/tmp/b' 2>/dev/null"
        );
        assert_eq!(
            build_command(Some("gitleaks detect --source {dir}"), &dirs),
            "gitleaks detect --source '/tmp/a'"
        );
        assert_eq!(
            build_command(Some("odev ai-scan --format json {dirs}"), &dirs),
            "odev ai-scan --format json '/tmp/a' '/tmp/b'"
        );
        let raw = "[{\"RuleID\":\"generic-api-key\",\"File\":\"/tmp/a/x.js\",\"StartLine\":12}]";
        let r = parse(&out(1, raw), &dirs);
        assert_eq!(r.status, "findings");
        assert_eq!(r.findings.len(), 1);
        assert_eq!(r.findings[0].rule, "generic-api-key");
        assert_eq!(r.findings[0].line, 12);
        let clean = parse(&out(0, "[]"), &dirs);
        assert_eq!(clean.status, "clean");
        assert_eq!(clean.scanned, dirs);
    }
}
