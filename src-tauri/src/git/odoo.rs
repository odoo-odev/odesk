//! Odoo series of a repository, read from the `version` of its `__manifest__.py` files (no odev
//! call, no Python): the manifest of the repository itself, else those of the modules it holds
//! one level down, the most frequent series winning.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

const MANIFEST: &str = "__manifest__.py";
const MANIFEST_CAP: u64 = 64 * 1024;
const MAX_MODULES: usize = 200;

/// The value of the `version` key of a manifest: `'version': '19.0.1.0.0'`.
fn manifest_version(text: &str) -> Option<String> {
    for quote in ['\'', '"'] {
        let key = format!("{quote}version{quote}");
        let Some(at) = text.find(&key) else { continue };
        let rest = text[at + key.len()..].trim_start().strip_prefix(':')?;
        let rest = rest.trim_start();
        let q = rest.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
        let value = &rest[1..];
        return Some(value[..value.find(q)?].trim().to_string());
    }
    None
}

/// `19.0` out of `19.0.1.2.3`, `saas~17.4` out of `saas~17.4.1.0`: the series a module version
/// starts with. Odoo requires that prefix, so a shorter version (`1.0`) is no series.
fn series(version: &str) -> Option<String> {
    let parts: Vec<&str> = version.split('.').collect();
    if parts.len() < 4 {
        return None;
    }
    let major = parts[0].strip_prefix("saas~").unwrap_or(parts[0]);
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    (digits(major) && digits(parts[1])).then(|| format!("{}.{}", parts[0], parts[1]))
}

fn series_of(manifest: &Path) -> Option<String> {
    let mut text = String::new();
    File::open(manifest)
        .ok()?
        .take(MANIFEST_CAP)
        .read_to_string(&mut text)
        .ok()?;
    series(&manifest_version(&text)?)
}

/// Odoo series of the repository at `root`, `None` when it holds no module with a versioned manifest.
pub(super) fn odoo_series(root: &Path) -> Option<String> {
    if let Some(found) = series_of(&root.join(MANIFEST)) {
        return Some(found);
    }
    let mut counts: HashMap<String, usize> = HashMap::new();
    for entry in fs::read_dir(root).ok()?.flatten().take(MAX_MODULES) {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            if let Some(found) = series_of(&entry.path().join(MANIFEST)) {
                *counts.entry(found).or_default() += 1;
            }
        }
    }
    counts
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
        .map(|(series, _)| series)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_manifest_version() {
        assert_eq!(
            manifest_version("{\n 'name': 'X',\n 'version': '19.0.1.0.0',\n}").as_deref(),
            Some("19.0.1.0.0")
        );
        assert_eq!(
            manifest_version(r#"{"version" : "saas~17.4.1.0"}"#).as_deref(),
            Some("saas~17.4.1.0")
        );
        assert_eq!(manifest_version("{'name': 'X'}"), None);
    }

    #[test]
    fn keeps_the_series_only() {
        assert_eq!(series("19.0.1.0.0").as_deref(), Some("19.0"));
        assert_eq!(series("saas~17.4.1.0").as_deref(), Some("saas~17.4"));
        assert_eq!(series("1.0"), None);
        assert_eq!(series("a.b.c.d"), None);
    }

    #[test]
    fn finds_the_most_frequent_series_of_the_modules() {
        let dir = std::env::temp_dir().join(format!("odesk-odoo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for (module, version) in [
            ("a", "18.0.1.0.0"),
            ("b", "19.0.1.0.0"),
            ("c", "19.0.2.0.0"),
        ] {
            let m = dir.join(module);
            fs::create_dir_all(&m).unwrap();
            fs::write(m.join(MANIFEST), format!("{{'version': '{version}'}}")).unwrap();
        }
        assert_eq!(odoo_series(&dir).as_deref(), Some("19.0"));
        let _ = fs::remove_dir_all(&dir);
    }
}
