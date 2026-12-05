//! What `odev ai` can be pointed at: the local Odoo databases (`odev ai <database>`)
//! and the Odoo versions (`odev ai -V <version>`).

use crate::system::run_with;
use serde::Serialize;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(5);
const KNOWN_VERSIONS: &[&str] = &["16.0", "17.0", "18.0", "19.0", "master"];

/// Every local database but templates and odev's own ones
/// (odev/common/mixins/databases/list.py `SYSTEM_DATABASES`), with the version of its
/// `base` module, whether it was neutralized (`database.is_neutralized`) and whether it holds
/// demo data. A database without `ir_module_module` is not Odoo and prints nothing.
const LIST_SCRIPT: &str = r#"export PGCONNECT_TIMEOUT=1
psql -XAtq -d postgres -c "select datname from pg_database where not datistemplate and datname not in ('postgres', 'odev', current_user) order by 1" |
while IFS= read -r d; do
  v=$(psql -XAtq -v ON_ERROR_STOP=1 -d "$d" -F "$(printf '\t')" -c "select coalesce(latest_version, ''), coalesce((select value from ir_config_parameter where key = 'database.is_neutralized'), ''), coalesce(demo::text, '') from ir_module_module where name = 'base' limit 1" 2>/dev/null) && printf '%s\t%s\n' "$d" "$v"
done"#;

#[derive(Serialize, Debug, PartialEq)]
pub struct Database {
    name: String,
    version: Option<String>,
    /// `database.is_neutralized` is set: the data holds nothing that can reach a customer.
    neutralized: bool,
    /// The database was created with demo data.
    demo: bool,
}

#[derive(Serialize)]
pub struct Targets {
    databases: Vec<Database>,
    versions: Vec<String>,
}

/// `19.0.1.3` → `19.0`, `saas~19.3.1.3` → `saas-19.3`, like odev's `OdooVersion`.
fn short_version(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let (saas, rest) = match raw.strip_prefix("saas~").or(raw.strip_prefix("saas-")) {
        Some(rest) => (true, rest),
        None => (false, raw),
    };
    let mut parts = rest.split('.');
    let major = parts.next()?;
    let minor = parts.next().unwrap_or("0");
    let version = format!("{major}.{minor}");
    Some(if saas {
        format!("saas-{version}")
    } else {
        version
    })
}

/// A boolean as Odoo stores it (`True`) or Postgres prints it (`true`).
fn is_true(value: &str) -> bool {
    value.eq_ignore_ascii_case("true")
}

fn parse_databases(text: &str) -> Vec<Database> {
    text.lines()
        .filter_map(|l| {
            let mut fields = l.split('\t');
            let name = fields.next().filter(|n| !n.is_empty())?;
            let version = fields.next()?;
            Some(Database {
                name: name.to_string(),
                version: short_version(version),
                neutralized: fields.next().is_some_and(is_true),
                demo: fields.next().is_some_and(is_true),
            })
        })
        .collect()
}

/// Sort key, newest first: `master`, then by major and minor (`20.0` > `saas-19.3`
/// > `19.0`). Anything else is not a version.
fn version_key(v: &str) -> Option<(u32, u32)> {
    if v == "master" {
        return Some((u32::MAX, 0));
    }
    let (major, minor) = v.trim_start_matches("saas-").split_once('.')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// The known versions plus the given ones, de-duplicated, newest first.
fn build_versions<I: IntoIterator<Item = String>>(found: I) -> Vec<String> {
    let mut all: Vec<(u32, u32, String)> = KNOWN_VERSIONS
        .iter()
        .map(|v| v.to_string())
        .chain(found)
        .filter_map(|v| version_key(&v).map(|(a, b)| (a, b, v)))
        .collect();
    all.sort_by(|a, b| b.cmp(a));
    all.dedup_by(|a, b| a.2 == b.2);
    all.into_iter().map(|(_, _, v)| v).collect()
}

/// odev's home (odev/common/odev.py `HOME_PATH`): `~/odev` when it exists, else `~/odoo`.
fn worktrees_dir() -> PathBuf {
    let home = dirs::home_dir().unwrap_or_default();
    let legacy = home.join("odev");
    let base = if legacy.is_dir() {
        legacy
    } else {
        home.join("odoo")
    };
    base.join("worktrees")
}

fn worktree_versions() -> Vec<String> {
    fs::read_dir(worktrees_dir())
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.path().is_dir())
                .filter_map(|e| e.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default()
}

fn compute_targets() -> Targets {
    let out = run_with(LIST_SCRIPT, TIMEOUT);
    let databases = if out.code.is_some() {
        parse_databases(&out.text)
    } else {
        vec![]
    };
    Targets {
        databases,
        versions: build_versions(worktree_versions()),
    }
}

/// Local Odoo databases and Odoo versions `odev ai` can work on.
#[tauri::command]
pub async fn list_odoo_targets() -> Targets {
    tauri::async_runtime::spawn_blocking(compute_targets)
        .await
        .unwrap_or(Targets {
            databases: vec![],
            versions: build_versions(vec![]),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortens_base_versions() {
        assert_eq!(short_version("19.0.1.3").as_deref(), Some("19.0"));
        assert_eq!(short_version("saas~19.3.1.3").as_deref(), Some("saas-19.3"));
        assert_eq!(short_version(""), None);
    }

    #[test]
    fn parses_databases() {
        let dbs = parse_databases("a\t19.0.1.3\tTrue\tfalse\nb\t\t\ttrue\nnoise");
        assert_eq!(
            dbs,
            vec![
                Database {
                    name: "a".into(),
                    version: Some("19.0".into()),
                    neutralized: true,
                    demo: false
                },
                Database {
                    name: "b".into(),
                    version: None,
                    neutralized: false,
                    demo: true
                },
            ]
        );
    }

    #[test]
    fn builds_version_list() {
        let found = ["20.0", "saas-19.3", "19.0", "main", "master"].map(String::from);
        assert_eq!(
            build_versions(found),
            [
                "master",
                "20.0",
                "saas-19.3",
                "19.0",
                "18.0",
                "17.0",
                "16.0"
            ]
        );
    }
}
