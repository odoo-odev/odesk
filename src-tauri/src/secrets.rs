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

fn bare(status: &str) -> ScanReport {
    ScanReport {
        status: status.into(),
        scanned: vec![],
        findings: vec![],
        failed: vec![],
    }
}

/// The report in odev's output: a JSON line, possibly after log lines. An odev too old for the
/// command only prints "not found" (and still exits 0).
fn parse(out: &Out) -> ScanReport {
    let raw = out
        .text
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with('{'))
        .find_map(|l| serde_json::from_str::<Raw>(l).ok());
    match raw {
        Some(r) if matches!(r.status.as_str(), "clean" | "findings" | "unavailable") => {
            ScanReport {
                status: r.status,
                scanned: r.scanned,
                findings: r.findings,
                failed: r.failed,
            }
        }
        Some(_) => bare("error"),
        None if out.code == Some(127) || out.text.contains("not found") => bare("absent"),
        None => bare("error"),
    }
}

fn rules(findings: &[Finding]) -> Vec<&str> {
    let mut names: Vec<&str> = findings.iter().map(|f| f.rule.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    names
}

fn secrets_scan_sync(paths: Vec<String>) -> Result<ScanReport, String> {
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
    let quoted: Vec<String> = dirs.iter().map(|d| shell_quote(d)).collect();
    let cmd = format!(
        "odev ai-scan --format json {} 2>/dev/null",
        quoted.join(" ")
    );
    let report = parse(&run_with(&cmd, TIMEOUT));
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
pub async fn secrets_scan(paths: Vec<String>) -> Result<ScanReport, String> {
    tauri::async_runtime::spawn_blocking(move || secrets_scan_sync(paths))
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
        let r = parse(&out(1, text));
        assert_eq!(r.status, "findings");
        assert_eq!(r.findings.len(), 2);
        assert_eq!(r.findings[0].line, 3);
        assert_eq!(rules(&r.findings), vec!["aws-key"]);
    }

    #[test]
    fn parses_clean_and_unavailable() {
        let clean = parse(&out(
            0,
            "{\"status\":\"clean\",\"scanned\":[\"/a\"],\"findings\":[],\"failed\":[]}",
        ));
        assert_eq!((clean.status.as_str(), clean.scanned.len()), ("clean", 1));
        let missing = parse(&out(
            2,
            "{\"status\":\"unavailable\",\"scanned\":[],\"findings\":[],\"failed\":[]}",
        ));
        assert_eq!(missing.status, "unavailable");
    }

    #[test]
    fn an_old_odev_or_garbage_is_not_a_crash() {
        assert_eq!(
            parse(&out(0, "[-] Command 'ai-scan' not found")).status,
            "absent"
        );
        assert_eq!(parse(&out(127, "")).status, "absent");
        assert_eq!(parse(&out(2, "Traceback…")).status, "error");
        assert_eq!(parse(&out(0, "{\"status\":\"weird\"}")).status, "error");
        let killed = Out {
            code: None,
            text: String::new(),
        };
        assert_eq!(parse(&killed).status, "error");
    }
}
