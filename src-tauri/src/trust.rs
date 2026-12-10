//! Which command lines the page may have run on this machine. The page never sends a command
//! line of its own:
//! - a line Odesk itself wrote (a fix, an update, a git script…) is recorded here when it is
//!   handed to the page, and only such a line is run as it comes back;
//! - a command the user configured (conversation launcher, editor, file manager, browser) comes
//!   as its template and the values to fill in: the values are shell-quoted here, and the
//!   template runs only once the user allowed it in a native dialog, which the page cannot
//!   answer or restyle. Allowed templates are kept in `trusted-commands.json`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

/// Lines run as they are, written in the page itself: none depends on a value.
const FIXED: &[&str] = &[r#"exec "$SHELL" -i"#];

/// The lines handed out lately: a task can be run again from its tab, so they stay valid.
const ISSUED_MAX: usize = 500;

static ISSUED: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

fn issued() -> MutexGuard<'static, VecDeque<String>> {
    ISSUED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Record `line` as written by Odesk, and give it back to hand to the page.
pub(crate) fn issue(line: String) -> String {
    let mut all = issued();
    if !all.contains(&line) {
        if all.len() >= ISSUED_MAX {
            all.pop_front();
        }
        all.push_back(line.clone());
    }
    line
}

/// Refuse a line that Odesk did not write.
pub(crate) fn prepared(line: &str) -> Result<(), String> {
    if FIXED.contains(&line) || issued().iter().any(|l| l == line) {
        Ok(())
    } else {
        Err("Odesk did not prepare this command: it was not run.".into())
    }
}

// ---------------------------------------------------------------- templates

fn quote(value: &str) -> String {
    crate::pty::shell_quote(value)
}

/// `{name}` at the start of `s`: the name and the length taken.
fn placeholder(s: &str) -> Option<(&str, usize)> {
    let rest = s.strip_prefix('{')?;
    let end = rest.find('}')?;
    let name = &rest[..end];
    let word = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    word.then_some((name, end + 2))
}

/// `s` with each `{name}` replaced by its quoted value (nothing for an empty one); `None`
/// when `whole` and a value is empty.
fn fill(s: &str, vals: &HashMap<String, String>, whole: bool) -> Option<String> {
    let mut out = String::new();
    let mut i = 0;
    while i < s.len() {
        if let Some((name, len)) = placeholder(&s[i..]) {
            match vals.get(name).filter(|v| !v.is_empty()) {
                Some(v) => out.push_str(&quote(v)),
                None if whole => return None,
                None => {}
            }
            i += len;
            continue;
        }
        let ch = s[i..].chars().next()?;
        out.push(ch);
        i += ch.len_utf8();
    }
    Some(out)
}

/// The command line of a template: `{name}` is the value of `name`, shell-quoted, or nothing;
/// `[ … ]` is kept only when every value it names is set (`[--model {model}]`).
pub(crate) fn render(template: &str, vals: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('[') {
        out.push_str(&fill(&rest[..open], vals, false).unwrap_or_default());
        let after = &rest[open + 1..];
        let Some(close) = after.find(']') else {
            rest = &rest[open..];
            break;
        };
        out.push_str(&fill(&after[..close], vals, true).unwrap_or_default());
        rest = &after[close + 1..];
    }
    out.push_str(&fill(rest, vals, false).unwrap_or_default());
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn trusted_file() -> PathBuf {
    crate::config::desk_dir().join("trusted-commands.json")
}

fn trusted() -> HashSet<String> {
    std::fs::read_to_string(trusted_file())
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default()
        .into_iter()
        .collect()
}

fn remember(template: &str) -> Result<(), String> {
    let mut all: Vec<String> = trusted().into_iter().collect();
    all.push(template.to_string());
    all.sort();
    let text = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(crate::config::desk_dir()).map_err(|e| e.to_string())?;
    crate::config::write_private(&trusted_file(), &text)
}

/// What the template is for, as the dialog names it.
fn purpose(kind: &str, fr: bool) -> &'static str {
    match (kind, fr) {
        ("launcher", true) => "lancer une conversation",
        ("launcher", false) => "start a conversation",
        ("editor", true) => "ouvrir un dossier dans l'éditeur",
        ("editor", false) => "open a folder in the editor",
        ("folder", true) => "ouvrir un dossier",
        ("folder", false) => "open a folder",
        ("browser", true) => "ouvrir un lien",
        ("browser", false) => "open a link",
        ("scanner", true) => "chercher des secrets dans les dossiers d'une conversation",
        ("scanner", false) => "look for secrets in a conversation's folders",
        (_, true) => "lancer une commande",
        (_, false) => "run a command",
    }
}

fn ask(app: &tauri::AppHandle, kind: &str, template: &str, lang: &str) -> bool {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    let fr = lang == "fr";
    let what = purpose(kind, fr);
    let (title, text, ok, cancel) = if fr {
        (
            "Nouvelle commande",
            format!(
                "Odesk va utiliser cette commande pour {what}, pour la première fois :\n\n{template}\n\n\
                 Les valeurs entre accolades sont remplies par Odesk. L'autoriser désormais ?"
            ),
            "Autoriser",
            "Annuler",
        )
    } else {
        (
            "New command",
            format!(
                "Odesk is about to use this command to {what}, for the first time:\n\n{template}\n\n\
                 The values in braces are filled in by Odesk. Allow it from now on?"
            ),
            "Allow",
            "Cancel",
        )
    };
    app.dialog()
        .message(text)
        .title(title)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            ok.into(),
            cancel.into(),
        ))
        .blocking_show()
}

/// Whether the user allowed `template` (asked once, in a native dialog). Blocks while the
/// dialog is open: call it off the main thread.
fn allow(app: &tauri::AppHandle, kind: &str, template: &str, lang: &str) -> Result<(), String> {
    // One dialog at a time: scans started together would otherwise each ask for the same line.
    static ASKING: Mutex<()> = Mutex::new(());
    if template.is_empty() {
        return Err("The command is empty.".into());
    }
    let _one = ASKING.lock().unwrap_or_else(|e| e.into_inner());
    if !trusted().contains(template) {
        if !ask(app, kind, template, lang) {
            return Err("Command not allowed.".into());
        }
        remember(template)?;
    }
    Ok(())
}

/// The command line of `template` filled with `vals`, once the user allowed the template
/// (asked once, in a native dialog). Blocks while the dialog is open: call it off the main thread.
pub(crate) fn approved(
    app: &tauri::AppHandle,
    kind: &str,
    template: &str,
    vals: &HashMap<String, String>,
    lang: &str,
) -> Result<String, String> {
    let template = template.trim();
    allow(app, kind, template, lang)?;
    Ok(render(template, vals))
}

/// Ask for `template` off the main thread, for a caller that fills it in itself (several
/// folders for one placeholder): the values must still be quoted there.
pub(crate) async fn allowed_async(
    app: tauri::AppHandle,
    kind: &'static str,
    template: String,
    lang: Option<String>,
) -> Result<(), String> {
    let lang = lang.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || allow(&app, kind, template.trim(), &lang))
        .await
        .map_err(|e| e.to_string())?
}

/// Ask for `template` off the main thread, as [`approved`] blocks on its dialog.
pub(crate) async fn approved_async(
    app: tauri::AppHandle,
    kind: &'static str,
    template: String,
    vals: HashMap<String, String>,
    lang: Option<String>,
) -> Result<String, String> {
    let lang = lang.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || approved(&app, kind, &template, &vals, &lang))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vals(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn values_are_quoted_and_empty_ones_dropped() {
        let v = vals(&[("dir", "/tmp/a b"), ("model", "")]);
        assert_eq!(render("code  {dir} {model}", &v), "code '/tmp/a b'");
        let evil = vals(&[("dir", "x'; rm -rf ~; '")]);
        assert_eq!(render("code {dir}", &evil), r"code 'x'\''; rm -rf ~; '\'''");
    }

    #[test]
    fn optional_segments_need_all_their_values() {
        let v = vals(&[("id", "abc"), ("model", "")]);
        let t = "odev ai [--resume {id}] [--model {model}] [-f]";
        assert_eq!(render(t, &v), "odev ai --resume abc -f");
    }

    #[test]
    fn braces_that_are_no_placeholder_stay() {
        let v = vals(&[("url", "https://x.test/?a=1")]);
        assert_eq!(
            render("b {} {a-b} {url}", &v),
            "b {} {a-b} 'https://x.test/?a=1'"
        );
        assert_eq!(
            render("unclosed [x {url}", &v),
            "unclosed [x 'https://x.test/?a=1'"
        );
    }

    #[test]
    fn a_value_is_not_filled_again() {
        let v = vals(&[("dir", "{id}"), ("id", "1")]);
        assert_eq!(render("{dir}", &v), "'{id}'");
    }

    #[test]
    fn only_issued_or_fixed_lines_pass() {
        assert!(prepared(r#"exec "$SHELL" -i"#).is_ok());
        assert!(prepared("echo trust-test-not-issued").is_err());
        issue("echo trust-test".into());
        assert!(prepared("echo trust-test").is_ok());
    }
}
