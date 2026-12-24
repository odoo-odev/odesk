//! The command feeding a demo database with odoo-feeder, written here from the wizard's
//! answers: the page only sends the answers (see [`crate::trust`]). The secret is asked by the
//! feeder itself, in the terminal.

use crate::pty::shell_quote as q;

/// The odoo-feeder version run, by its commit, and the SHA-256 of its script: a change upstream is
/// never run unseen. `REPO_REF` has the script take its other files from the same commit. Bump the
/// two together.
const FEEDER_COMMIT: &str = "b2b4dd85ea53b6e8a115ce56393726c5ee02d856";
const FEEDER_SHA256: &str = "cf05ac78637e5ed4267b6f5541de61fa0ed7006849b912c01e5b98eab27b235b";

#[derive(serde::Deserialize, Default)]
#[serde(default)]
pub struct Feed {
    url: String,
    login: String,
    size: String,
    db: String,
    scope: String,
    company: String,
    website: String,
    template: String,
}

fn line(f: &Feed) -> String {
    let mut args: Vec<&str> = vec!["--ai-cli", "claude", "--url", f.url.trim_end_matches('/')];
    args.extend(["--login", &f.login, "--size", &f.size]);
    for (flag, v) in [
        ("--db", &f.db),
        ("--scope", &f.scope),
        ("--company", &f.company),
        ("--website", &f.website),
    ] {
        if !v.is_empty() {
            args.extend([flag, v.as_str()]);
        }
    }
    let template = f.template.trim();
    let from_template = if template.is_empty() {
        ""
    } else {
        r#" --template <(printf "%s\n" "$FEEDER_TEMPLATE")"#
    };
    let script = format!(
        r#"d=$(mktemp -d) && trap 'rm -rf "$d"' EXIT && f="$d/feed.sh" && curl -fsSL -o "$f" https://raw.githubusercontent.com/odoo-ps/odoo-feeder/{FEEDER_COMMIT}/feed.sh && echo "{FEEDER_SHA256}  $f" | {{ sha256sum -c - 2>/dev/null || shasum -a 256 -c -; }} && REPO_REF={FEEDER_COMMIT} bash "$f" "$@"{from_template}"#
    );
    let env = if template.is_empty() {
        String::new()
    } else {
        format!("env FEEDER_TEMPLATE={} ", q(template))
    };
    let args: Vec<String> = args.iter().map(|a| q(a)).collect();
    format!("{env}bash -c {} odoo-feeder {}", q(&script), args.join(" "))
}

/// The odoo-feeder command of the wizard's answers, for a task terminal.
#[tauri::command]
pub fn feeder_command(feed: Feed) -> Result<String, String> {
    if feed.url.trim().is_empty() || feed.login.trim().is_empty() {
        return Err("The URL and the login are needed.".into());
    }
    Ok(crate::trust::issue(line(&feed)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_quoted_arguments() {
        let f = Feed {
            url: "https://x.odoo.com/".into(),
            login: "a@b.c".into(),
            size: "small".into(),
            company: "Café $(id)".into(),
            ..Feed::default()
        };
        let l = line(&f);
        assert!(l.starts_with("bash -c 'd=$(mktemp -d) "), "{l}");
        assert!(l.contains(FEEDER_SHA256), "{l}");
        assert!(l.ends_with(
            "odoo-feeder --ai-cli claude --url https://x.odoo.com --login a@b.c --size small --company 'Café $(id)'"
        ));
    }

    #[test]
    fn a_template_goes_through_the_environment() {
        let f = Feed {
            template: "line ' one".into(),
            ..Feed::default()
        };
        let l = line(&f);
        assert!(
            l.starts_with(r"env FEEDER_TEMPLATE='line '\'' one' bash -c "),
            "{l}"
        );
        assert!(l.contains("--template <(printf"));
    }
}
