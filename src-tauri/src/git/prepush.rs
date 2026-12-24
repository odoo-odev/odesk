//! The `pre-push` hook, run confined before a push. The push itself needs the user's
//! credentials (SSH agent, gh), so it runs outside the jail without hooks: the hook is run
//! here first, in the jail, with the arguments and input git would give it.

use super::exec::{confined, git, GitOut, Opts, COMMIT_TIMEOUT};
use super::hooks::resolve_hooks_dir;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// The line git writes to the hook's stdin: `<local ref> <local sha> <remote ref> <remote sha>`.
fn hook_input(
    local_ref: &str,
    local_sha: &str,
    remote_ref: &str,
    remote_sha: Option<&str>,
) -> String {
    let zero = "0".repeat(local_sha.len());
    format!(
        "{local_ref} {local_sha} {remote_ref} {}\n",
        remote_sha.unwrap_or(&zero)
    )
}

fn first_line(root: &Path, args: &[&str]) -> Option<String> {
    let out = git(root, args, &Opts::read());
    let text = out.stdout_text();
    let line = text.lines().next()?.trim();
    (out.ok() && !line.is_empty()).then(|| line.to_string())
}

fn executable_hook(root: &Path) -> Option<PathBuf> {
    let hook = resolve_hooks_dir(root)?.join("pre-push");
    let meta = std::fs::metadata(&hook).ok()?;
    (meta.is_file() && meta.permissions().mode() & 0o111 != 0).then_some(hook)
}

/// The `pre-push` hook to run before a push: its path, arguments and stdin.
pub(super) struct Plan {
    pub(super) hook: PathBuf,
    pub(super) args: Vec<String>,
    pub(super) input: String,
}

/// The repository's `pre-push` hook for a push of HEAD to its upstream when `upstream`,
/// else to `origin`, with what git would give it. `None` when there is no hook.
pub(super) fn plan(root: &Path, upstream: bool) -> Option<Plan> {
    let hook = executable_hook(root)?;
    let local_sha = first_line(root, &["rev-parse", "HEAD"]).unwrap_or_default();
    let local_ref =
        first_line(root, &["symbolic-ref", "-q", "HEAD"]).unwrap_or_else(|| "HEAD".into());
    let upstream_field = |field: &str| match upstream {
        true => first_line(
            root,
            &[
                "for-each-ref",
                &format!("--format=%(upstream:{field})"),
                &local_ref,
            ],
        ),
        false => None,
    };
    let remote = upstream_field("remotename").unwrap_or_else(|| "origin".into());
    let remote_ref = upstream_field("remoteref").unwrap_or_else(|| local_ref.clone());
    let remote_sha = upstream
        .then(|| first_line(root, &["rev-parse", "@{u}"]))
        .flatten();
    let url = first_line(root, &["remote", "get-url", "--", &remote]).unwrap_or_default();
    Some(Plan {
        hook,
        args: vec![remote, url],
        input: hook_input(&local_ref, &local_sha, &remote_ref, remote_sha.as_deref()),
    })
}

/// Run the `pre-push` hook (see [`plan`]) confined. `None` when there is no hook.
pub(super) fn run(root: &Path, upstream: bool) -> Option<GitOut> {
    let plan = plan(root, upstream)?;
    let args: Vec<&str> = plan.args.iter().map(String::as_str).collect();
    let opts = Opts::write(COMMIT_TIMEOUT).net().stdin(&plan.input);
    Some(confined(&plan.hook, root, &args, &opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_branch_is_pushed_over_zeros() {
        let sha = "a".repeat(40);
        assert_eq!(
            hook_input("refs/heads/x", &sha, "refs/heads/x", None),
            format!("refs/heads/x {sha} refs/heads/x {}\n", "0".repeat(40))
        );
        assert_eq!(
            hook_input("refs/heads/x", "abc", "refs/heads/main", Some("def")),
            "refs/heads/x abc refs/heads/main def\n"
        );
    }
}
