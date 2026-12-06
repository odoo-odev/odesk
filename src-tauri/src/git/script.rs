//! The shell lines the Changes panel runs in its Output terminal for a commit, a push or a
//! fetch: there git's and the hooks' output shows as it comes, and an SSH passphrase can be
//! typed. They are written here, not by the page, so that they go through the same rules as
//! every other git command: refused in a repository whose settings run a command (see
//! [`super::guard`]), the commit and its hooks confined (see [`super::jail`]), and the push
//! run outside the jail without hooks, after its `pre-push` hook ran confined.

use super::exec::{git, Opts};
use super::{guard, jail, prepush, root_of};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// A here-document end marker that no line of `text` is.
fn marker(prefix: &str, text: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let mut end = format!("{prefix}_{nanos}");
    while text.lines().any(|l| l == end) {
        end.push('_');
    }
    end
}

/// `line <<'END'`, then `text` and `END`: `text` reaches the command's stdin untouched.
fn with_stdin(line: &str, then: &str, text: &str) -> String {
    let end = marker("ODESK", text);
    let text = text.strip_suffix('\n').unwrap_or(text);
    format!("{line} <<'{end}'{then}\n{text}\n{end}")
}

fn host_git(args: &[&str]) -> String {
    let mut argv: Vec<&str> = guard::ALWAYS.to_vec();
    argv.extend(guard::NO_HOOKS);
    argv.extend(args);
    jail::Line::plain(Path::new("git"), &argv).shell()
}

fn commit(root: &Path, message: &str) -> Result<String, String> {
    if message.trim().is_empty() {
        return Err("Write a commit message.".into());
    }
    let mut argv: Vec<&str> = guard::ALWAYS.to_vec();
    argv.extend(["commit", "-F", "-"]);
    let line = jail::line(Path::new("git"), root, &argv, &jail::Access { write: true });
    Ok(with_stdin(&line.shell(), "", message))
}

fn push(root: &Path) -> Result<String, String> {
    let upstream = ["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"];
    let has_upstream = git(root, &upstream, &Opts::read()).ok();
    let has_origin = git(root, &["remote", "get-url", "origin"], &Opts::read()).ok();
    let push = match (has_upstream, has_origin) {
        (true, _) => host_git(&["push"]),
        (false, true) => host_git(&["push", "-u", "origin", "HEAD"]),
        (false, false) => {
            return Err("No upstream branch and no \"origin\" remote to push to.".into())
        }
    };
    let Some(plan) = prepush::plan(root, has_upstream) else {
        return Ok(push);
    };
    let args: Vec<&str> = plan.args.iter().map(String::as_str).collect();
    let hook = jail::line(&plan.hook, root, &args, &jail::Access { write: true });
    Ok(with_stdin(
        &hook.shell(),
        &format!(" && {push}"),
        &plan.input,
    ))
}

/// The shell line of `cmd` (`git_commit`, `git_push`, `git_fetch`) for the repository of
/// `path`; `message` is the commit's.
pub(super) fn line(path: &str, cmd: &str, message: &str) -> Result<String, String> {
    let root = root_of(path)?;
    if let Some(key) = guard::unsafe_setting(Path::new("git"), &root) {
        return Err(guard::refusal(&key));
    }
    match cmd {
        "git_commit" => commit(&root, message),
        "git_push" => push(&root),
        "git_fetch" => Ok(host_git(&["fetch", "--prune"])),
        other => Err(format!("Unknown git command: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stdin_is_passed_as_a_quoted_here_document() {
        let s = with_stdin("git commit -F -", "", "Fix $HOME `x`\nbody\n");
        let (first, rest) = s.split_once('\n').unwrap();
        let end = first.split("<<'").nth(1).unwrap().trim_end_matches('\'');
        assert_eq!(rest, format!("Fix $HOME `x`\nbody\n{end}"));
        let chained = with_stdin("hook", " && git push", "line\n");
        assert!(chained.lines().next().unwrap().ends_with("' && git push"));
    }

    #[test]
    fn the_marker_is_no_line_of_the_text() {
        let end = marker("ODESK", "");
        assert_ne!(marker("ODESK", &format!("{end}\n")), end);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod run_tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    /// The commit line the Output panel runs commits, its hook confined.
    #[test]
    fn the_commit_line_commits_with_a_confined_hook() {
        if !jail::available() {
            return;
        }
        let repo = std::env::temp_dir().join(format!("odesk-script-{}", std::process::id()));
        let _ = fs::remove_dir_all(&repo);
        fs::create_dir_all(&repo).unwrap();
        let sh = |script: &str| {
            Command::new("sh")
                .arg("-c")
                .arg(script)
                .current_dir(&repo)
                .output()
                .unwrap()
        };
        sh("git init -q && git config user.name t && git config user.email t@t");
        let marker = dirs::home_dir()
            .unwrap()
            .join(format!(".odesk-script-escaped-{}", std::process::id()));
        let hook = repo.join(".git/hooks/pre-commit");
        fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(repo.join("a"), "a").unwrap();
        sh("git add a");
        let line = line(&repo.to_string_lossy(), "git_commit", "Add $a `b`\n").unwrap();
        let out = sh(&line);
        let log = sh("git log -1 --format=%s");
        let escaped = marker.exists();
        let _ = fs::remove_file(&marker);
        let _ = fs::remove_dir_all(&repo);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&log.stdout).trim(), "Add $a `b`");
        assert!(!escaped, "the hook wrote to the home");
    }

    /// The push line runs the pre-push hook first, confined, with git's input, then pushes;
    /// a failing hook stops the push.
    #[test]
    fn the_push_line_runs_the_pre_push_hook_first() {
        if !jail::available() {
            return;
        }
        let base = std::env::temp_dir().join(format!("odesk-push-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (repo, remote) = (base.join("repo"), base.join("remote.git"));
        fs::create_dir_all(&repo).unwrap();
        let sh = |dir: &Path, script: &str| {
            Command::new("sh")
                .arg("-c")
                .arg(script)
                .current_dir(dir)
                .output()
                .unwrap()
        };
        sh(&base, "git init -q --bare remote.git");
        sh(
            &repo,
            "git init -q -b main && git config user.name t && git config user.email t@t",
        );
        sh(
            &repo,
            &format!("git remote add origin '{}'", remote.display()),
        );
        sh(&repo, "git commit -q --allow-empty -m one");
        let hook = repo.join(".git/hooks/pre-push");
        fs::write(
            &hook,
            "#!/bin/sh
echo \"$1 $2\" > seen\ncat >> seen\n",
        )
        .unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let out = sh(
            &repo,
            &line(&repo.to_string_lossy(), "git_push", "").unwrap(),
        );
        let seen = fs::read_to_string(repo.join("seen")).unwrap_or_default();
        let pushed = sh(&remote, "git rev-parse main").status.success();
        fs::write(
            &hook,
            "#!/bin/sh
exit 1\n",
        )
        .unwrap();
        sh(&repo, "git commit -q --allow-empty -m two");
        let blocked = sh(
            &repo,
            &line(&repo.to_string_lossy(), "git_push", "").unwrap(),
        );
        let remote_head = sh(&remote, "git log -1 --format=%s main");
        let _ = fs::remove_dir_all(&base);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(pushed);
        assert!(
            seen.starts_with(&format!("origin {}\nrefs/heads/main ", remote.display())),
            "{seen}"
        );
        assert!(!blocked.status.success());
        assert_eq!(String::from_utf8_lossy(&remote_head.stdout).trim(), "one");
    }
}
