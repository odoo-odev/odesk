//! Running git directly: arguments as argv (never through a shell), stdin closed unless
//! a commit message is fed, killed with its whole process group after a timeout.

use super::guard;
use super::jail::{self, Line};
use std::io::{self, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

pub(super) const READ_TIMEOUT: Duration = Duration::from_secs(4);
pub(super) const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
pub(super) const NETWORK_TIMEOUT: Duration = Duration::from_secs(120);
pub(super) const COMMIT_TIMEOUT: Duration = Duration::from_secs(300);

/// Bytes kept from a read command (status, diff...).
const READ_CAP: usize = 8 * 1024 * 1024;
/// Bytes kept from the output of a commit, push or fetch.
pub(super) const RUN_CAP: usize = 100 * 1024;

/// The kept bytes of a pipe and whether some were dropped, once read.
type Drained = Receiver<(Vec<u8>, bool)>;

pub(super) struct Opts<'a> {
    timeout: Duration,
    /// Read-only command: no optional lock (`GIT_OPTIONAL_LOCKS=0`).
    read_only: bool,
    /// stdout and stderr in one stream, in the order they were written.
    merged: bool,
    stdin: Option<&'a str>,
    cap: usize,
    /// Runs outside the jail, without hooks: reaches a remote with the user's credentials, or
    /// a folder outside the repository.
    online: bool,
    /// Writes the repository's settings or hooks, which a commit's hooks cannot: runs none.
    settings: bool,
}

impl<'a> Opts<'a> {
    pub(super) fn read() -> Self {
        Opts {
            timeout: READ_TIMEOUT,
            read_only: true,
            merged: false,
            stdin: None,
            cap: READ_CAP,
            online: false,
            settings: false,
        }
    }

    /// A command changing the repository, its output merged and capped to [`RUN_CAP`].
    pub(super) fn write(timeout: Duration) -> Self {
        Opts {
            timeout,
            read_only: false,
            merged: true,
            stdin: None,
            cap: RUN_CAP,
            online: false,
            settings: false,
        }
    }

    pub(super) fn timeout(self, timeout: Duration) -> Self {
        Opts { timeout, ..self }
    }

    pub(super) fn online(self) -> Self {
        Opts {
            online: true,
            ..self
        }
    }

    /// Outside the jail, without hooks, for a command that changes a folder outside the
    /// repository (a linked worktree's) and runs nothing else.
    pub(super) fn outside(self) -> Self {
        self.online()
    }

    /// For a command that writes the repository's settings (a branch's upstream) or installs
    /// its hooks: confined, with those writable, and without running any hook.
    pub(super) fn settings(self) -> Self {
        Opts {
            settings: true,
            ..self
        }
    }

    pub(super) fn cap(self, cap: usize) -> Self {
        Opts { cap, ..self }
    }

    pub(super) fn stdin(self, text: &'a str) -> Self {
        Opts {
            stdin: Some(text),
            ..self
        }
    }
}

pub(super) struct GitOut {
    /// Exit code, `None` when killed after the timeout or not started.
    pub(super) code: Option<i32>,
    /// stdout, or stdout and stderr interleaved for merged commands.
    pub(super) stdout: Vec<u8>,
    pub(super) stderr: Vec<u8>,
    /// The output went over the cap and was cut.
    pub(super) truncated: bool,
}

impl GitOut {
    fn failed(text: String) -> Self {
        GitOut {
            code: None,
            stdout: Vec::new(),
            stderr: text.into_bytes(),
            truncated: false,
        }
    }

    pub(super) fn ok(&self) -> bool {
        self.code == Some(0)
    }

    pub(super) fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    /// What went wrong, from stderr.
    pub(super) fn error(&self) -> String {
        let text = String::from_utf8_lossy(&self.stderr);
        let text = text.trim();
        match text
            .lines()
            .find(|l| l.starts_with("fatal:") || l.starts_with("error:"))
        {
            Some(line) => line.to_string(),
            None if text.is_empty() => format!("git failed (code {})", self.code.unwrap_or(-1)),
            None => text.to_string(),
        }
    }
}

fn command(line: &Line, dir: &Path, opts: &Opts) -> Command {
    let mut cmd = line.command();
    cmd.current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .stdin(if opts.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .process_group(0);
    if opts.read_only {
        cmd.env("GIT_OPTIONAL_LOCKS", "0");
    }
    cmd
}

/// Keep the first `cap` bytes of `pipe`, then discard the rest so the child never blocks.
fn drain(mut pipe: impl Read + Send + 'static, cap: usize) -> Drained {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = pipe.by_ref().take(cap as u64 + 1).read_to_end(&mut buf);
        let truncated = buf.len() > cap;
        buf.truncate(cap);
        let _ = tx.send((buf, truncated));
        let _ = io::copy(&mut pipe, &mut io::sink());
    });
    rx
}

/// Start git, returning the child and the receivers of (stdout, stderr).
fn spawn(line: &Line, dir: &Path, opts: &Opts) -> io::Result<(Child, Drained, Option<Drained>)> {
    let mut cmd = command(line, dir, opts);
    let merged = if opts.merged {
        let (reader, writer) = io::pipe()?;
        cmd.stdout(writer.try_clone()?).stderr(writer);
        Some(reader)
    } else {
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        None
    };
    let mut child = cmd.spawn()?;
    // Drop our copies of the write ends, or the merged pipe never reaches EOF.
    drop(cmd);
    if let (Some(text), Some(mut stdin)) = (opts.stdin, child.stdin.take()) {
        let text = text.to_string();
        thread::spawn(move || {
            let _ = stdin.write_all(text.as_bytes());
        });
    }
    Ok(match merged {
        Some(reader) => (child, drain(reader, opts.cap), None),
        None => {
            let out = drain(child.stdout.take().expect("piped stdout"), opts.cap);
            let err = drain(child.stderr.take().expect("piped stderr"), opts.cap);
            (child, out, Some(err))
        }
    })
}

/// Wait for `child` until `timeout`, then kill its process group. `None` on timeout.
fn wait(child: &mut Child, timeout: Duration) -> Result<Option<i32>, ()> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.code()),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            _ => {
                // SAFETY: plain syscall on the group created for this child.
                unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
                let _ = child.kill();
                let _ = child.wait();
                return Err(());
            }
        }
    }
}

fn collect(rx: &Drained) -> (Vec<u8>, bool) {
    // A grandchild (a hook) that left the group may keep the pipe open: don't wait for it.
    rx.recv_timeout(Duration::from_millis(300))
        .unwrap_or_default()
}

/// Run `git args...` in `dir`, unless its repository's settings make git run a command
/// (see [`guard`]). It runs confined to the repository (see [`jail`]), unless it reaches a
/// remote, which then runs no hook.
pub(super) fn git(dir: &Path, args: &[&str], opts: &Opts) -> GitOut {
    let git = Path::new("git");
    if let Some(key) = guard::unsafe_setting(git, dir) {
        return GitOut::failed(guard::refusal(&key));
    }
    let mut argv: Vec<&str> = guard::ALWAYS.to_vec();
    // Read-only commands run no hook, and must see the real hooks path (the hooks status
    // reads it); a remote's runs outside the jail, so it must run none, nor one that may
    // write the settings.
    if opts.online || opts.settings {
        argv.extend(guard::NO_HOOKS);
    }
    argv.extend(args);
    let line = match opts.online {
        true => Line::plain(git, &argv),
        false => jail::line(git, dir, &argv, &jail_access(opts)),
    };
    run_line(&line, dir, opts)
}

fn jail_access(opts: &Opts) -> jail::Access {
    jail::Access {
        write: !opts.read_only,
        settings: opts.settings,
    }
}

/// Run `program args...` (gh, tea) in `dir` (argv, never through a shell). The git it runs
/// by itself gets the same settings as Odesk's own.
pub(super) fn program(program: &Path, dir: &Path, args: &[&str], opts: &Opts) -> GitOut {
    run_line(&Line::host_tool(program, args), dir, opts)
}

/// Run `program args...` in `dir`, confined to its repository like git (a hook).
pub(super) fn confined(program: &Path, dir: &Path, args: &[&str], opts: &Opts) -> GitOut {
    run_line(
        &jail::line(program, dir, args, &jail_access(opts)),
        dir,
        opts,
    )
}

fn run_line(line: &Line, dir: &Path, opts: &Opts) -> GitOut {
    let name = line
        .program
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let (mut child, out, err) = match spawn(line, dir, opts) {
        Ok(spawned) => spawned,
        Err(e) => return GitOut::failed(format!("Cannot run {name}: {e}")),
    };
    let code = wait(&mut child, opts.timeout);
    let (stdout, truncated) = collect(&out);
    let stderr = err.map(|rx| collect(&rx).0).unwrap_or_default();
    match code {
        Ok(code) => GitOut {
            code,
            stdout,
            stderr,
            truncated,
        },
        Err(()) => GitOut {
            code: None,
            stdout,
            stderr: format!("{name} timed out ({} s)", opts.timeout.as_secs()).into_bytes(),
            truncated,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    /// A hook run by a commit Odesk makes can't write outside the repository.
    #[test]
    fn a_commit_hook_runs_confined() {
        if !jail::available() {
            return;
        }
        let home = dirs::home_dir().unwrap();
        let repo = env_dir("odesk-jail-repo");
        let marker = home.join(format!(".odesk-escaped-{}", std::process::id()));
        let init = git(&repo, &["init", "-q"], &Opts::write(WRITE_TIMEOUT));
        assert!(init.ok(), "{}", String::from_utf8_lossy(&init.stdout));
        let hook = repo.join(".git/hooks/pre-commit");
        let script = format!("#!/bin/sh\ntouch '{}'\ntouch inside\n", marker.display());
        fs::write(&hook, script).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let commit = ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q"];
        let commit: Vec<&str> = commit
            .into_iter()
            .chain(["--allow-empty", "-m", "x"])
            .collect();
        let out = git(&repo, &commit, &Opts::write(WRITE_TIMEOUT));
        let escaped = marker.exists();
        let inside = repo.join("inside").exists();
        let _ = fs::remove_file(&marker);
        let _ = fs::remove_dir_all(&repo);
        assert!(out.ok(), "{}", String::from_utf8_lossy(&out.stdout));
        assert!(inside, "the hook ran in the repository");
        assert!(!escaped, "the hook wrote to the home");
    }

    /// Nor what the next git on the host, out of any jail, would run: the repository's
    /// settings, its hooks, a git folder put in place of the real one.
    #[test]
    fn a_commit_hook_cannot_rewrite_settings_or_hooks() {
        if !jail::available() {
            return;
        }
        let repo = env_dir("odesk-jail-settings");
        let init = git(&repo, &["init", "-q"], &Opts::write(WRITE_TIMEOUT));
        assert!(init.ok(), "{}", String::from_utf8_lossy(&init.stdout));
        let config = fs::read_to_string(repo.join(".git/config")).unwrap();
        let hook = repo.join(".git/hooks/pre-commit");
        let script = "#!/bin/sh\n\
            git config core.fsmonitor ./evil\n\
            echo '[core]' >> .git/config\n\
            touch .git/hooks/post-checkout\n\
            mv .git .git.real && cp -r .git.real .git\n\
            touch ran\n";
        fs::write(&hook, script).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let commit = ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q"];
        let commit: Vec<&str> = commit
            .into_iter()
            .chain(["--allow-empty", "-m", "x"])
            .collect();
        let out = git(&repo, &commit, &Opts::write(WRITE_TIMEOUT));
        let ran = repo.join("ran").exists();
        let after = fs::read_to_string(repo.join(".git/config")).unwrap_or_default();
        let planted = repo.join(".git/hooks/post-checkout").exists();
        let moved = repo.join(".git.real").exists();
        // A command that runs no hook still writes them: a branch's upstream.
        let set = ["config", "branch.b.remote", "origin"];
        let settings = git(&repo, &set, &Opts::write(WRITE_TIMEOUT).settings());
        let _ = fs::remove_dir_all(&repo);
        assert!(out.ok(), "{}", String::from_utf8_lossy(&out.stdout));
        assert!(ran, "the hook ran");
        assert_eq!(after, config, "the hook changed the settings");
        assert!(!planted, "the hook added a hook");
        assert!(!moved, "the hook moved the git folder away");
        assert!(
            settings.ok(),
            "{}",
            String::from_utf8_lossy(&settings.stdout)
        );
    }

    fn env_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }
}
