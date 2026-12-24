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

/// The shell commands to run for secret scanning, each with the folders it covers.
/// When `template` is empty, uses `odev ai-scan --format json {dirs} 2>/dev/null`, at a low
/// priority: gitleaks takes every core, and the window has to stay responsive meanwhile.
/// Custom templates may use `{dirs}` (all folders) or `{dir}` (one folder: the command then
/// runs once per folder, so none is reported scanned without being so); if neither is
/// present, the quoted folders are appended.
fn build_commands(template: Option<&str>, dirs: &[String]) -> Vec<(String, Vec<String>)> {
    let quoted: Vec<String> = dirs.iter().map(|d| shell_quote(d)).collect();
    let all = quoted.join(" ");
    let tpl = template.map(str::trim).filter(|s| !s.is_empty());
    match tpl {
        None => vec![(
            format!("nice -n 10 odev ai-scan --format json {all} 2>/dev/null"),
            dirs.to_vec(),
        )],
        Some(t) if t.contains("{dirs}") => vec![(t.replace("{dirs}", &all), dirs.to_vec())],
        Some(t) if t.contains("{dir}") => dirs
            .iter()
            .zip(&quoted)
            .map(|(dir, q)| (t.replace("{dir}", q), vec![dir.clone()]))
            .collect(),
        Some(t) => vec![(format!("{t} {all}"), dirs.to_vec())],
    }
}

/// One report out of those of each command: findings win, then a clean scan only when every
/// command was clean, else the first other outcome (error, unavailable...).
fn merge(reports: Vec<ScanReport>) -> ScanReport {
    let status = if reports.iter().any(|r| r.status == "findings") {
        "findings".to_string()
    } else {
        reports
            .iter()
            .map(|r| r.status.clone())
            .find(|s| s != "clean")
            .unwrap_or_else(|| "clean".into())
    };
    let mut merged = bare(&status);
    for r in reports {
        merged.scanned.extend(r.scanned);
        merged.findings.extend(r.findings);
        merged.failed.extend(r.failed);
    }
    merged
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
    let report = merge(
        build_commands(command.as_deref(), &dirs)
            .into_iter()
            .map(|(cmd, covered)| parse(&run_with(&cmd, TIMEOUT), &covered))
            .collect(),
    );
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

/// A custom command comes from the page: like any command the user configured, it runs only
/// once allowed in a native dialog (see [`crate::trust`]).
#[tauri::command]
pub async fn secrets_scan(
    app: tauri::AppHandle,
    paths: Vec<String>,
    command: Option<String>,
    lang: Option<String>,
) -> Result<ScanReport, String> {
    let command = command.filter(|c| !c.trim().is_empty());
    if let Some(template) = &command {
        crate::trust::allowed_async(app, "scanner", template.clone(), lang).await?;
    }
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
        let one = |cmd: &str, covered: &[String]| vec![(cmd.to_string(), covered.to_vec())];
        assert_eq!(
            build_commands(None, &dirs),
            one(
                "nice -n 10 odev ai-scan --format json '/tmp/a' '/tmp/b' 2>/dev/null",
                &dirs
            )
        );
        assert_eq!(
            build_commands(Some("gitleaks detect --source {dir}"), &dirs),
            vec![
                (
                    "gitleaks detect --source '/tmp/a'".to_string(),
                    vec!["/tmp/a".to_string()]
                ),
                (
                    "gitleaks detect --source '/tmp/b'".to_string(),
                    vec!["/tmp/b".to_string()]
                ),
            ]
        );
        assert_eq!(
            build_commands(Some("odev ai-scan --format json {dirs}"), &dirs),
            one("odev ai-scan --format json '/tmp/a' '/tmp/b'", &dirs)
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

    #[test]
    fn a_folder_left_unscanned_is_never_clean() {
        let a = parse(&out(0, "[]"), &["/a".to_string()]);
        let b = parse(&out(2, "Traceback…"), &["/b".to_string()]);
        let r = merge(vec![a, b]);
        assert_eq!(r.status, "error");
        assert_eq!(r.scanned, vec!["/a".to_string()]);
        let leak = "[{\"RuleID\":\"k\",\"File\":\"/b/x\",\"StartLine\":1}]";
        let found = merge(vec![
            parse(&out(0, "[]"), &["/a".to_string()]),
            parse(&out(1, leak), &["/b".to_string()]),
        ]);
        assert_eq!(found.status, "findings");
        assert_eq!(found.scanned.len(), 2);
    }
}
