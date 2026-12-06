//! The command feeding a demo database with odoo-feeder, written here from the wizard's
//! answers: the page only sends the answers (see [`crate::trust`]). The secret is asked by the
//! feeder itself, in the terminal.

use crate::pty::shell_quote as q;

const FEEDER_URL: &str = "https://raw.githubusercontent.com/odoo-ps/odoo-feeder/main/feed.sh";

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
    let script = format!(r#"bash <(curl -fsSL {FEEDER_URL}) "$@"{from_template}"#);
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
        assert!(l.starts_with("bash -c 'bash <(curl -fsSL "), "{l}");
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
