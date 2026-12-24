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
    /// Runs hooks, or what they are made of: reaches the sites tools are downloaded from
    /// (see [`jail::Access`]).
    net: bool,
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
            net: false,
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
            net: false,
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

    /// For a command that runs hooks or installs them, which may have tools to download.
    pub(super) fn net(self) -> Self {
        Opts { net: true, ..self }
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
    let refusal = match opts.online {
        true => guard::online_refusal(dir),
        false => guard::refusal(dir),
    };
    if let Some(why) = refusal {
        return GitOut::failed(why);
    }
    let mut argv: Vec<&str> = guard::ALWAYS.to_vec();
    // Read-only commands run no hook, and must see the real hooks path (the hooks status
    // reads it); a remote's runs outside the jail, so it must run none, nor one that may
    // write the settings.
    if opts.online || opts.settings {
        argv.extend(guard::NO_HOOKS);
    }
    if opts.online {
        argv.extend(guard::NO_SUBMODULES);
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
        net: opts.net,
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

    /// Commit in a new repository named `name` with `script` as its pre-commit hook, and give
    /// back what the commit said and what the hook wrote in `seen`.
    fn commit_with_hook(name: &str, script: &str, opts: &Opts) -> (GitOut, String) {
        let repo = env_dir(name);
        let init = git(&repo, &["init", "-q"], &Opts::write(WRITE_TIMEOUT));
        assert!(init.ok(), "{}", String::from_utf8_lossy(&init.stdout));
        let hook = repo.join(".git/hooks/pre-commit");
        fs::write(&hook, format!("#!/bin/sh\n{script}\nexit 0\n")).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let commit = ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q"];
        let commit: Vec<&str> = commit
            .into_iter()
            .chain(["--allow-empty", "-m", "x"])
            .collect();
        let out = git(&repo, &commit, opts);
        let seen = fs::read_to_string(repo.join("seen")).unwrap_or_default();
        let _ = fs::remove_dir_all(&repo);
        assert!(out.ok(), "{}", String::from_utf8_lossy(&out.stdout));
        (out, seen)
    }

    /// Nor read the user's files: a token anywhere in the home, not only in the known places.
    #[test]
    fn a_commit_hook_cannot_read_the_home() {
        if !jail::available() {
            return;
        }
        let home = dirs::home_dir().unwrap();
        let secret = home.join(format!(".odesk-test-secret-{}", std::process::id()));
        fs::write(&secret, "token").unwrap();
        let script = format!(
            "cat '{}' > seen 2>/dev/null; echo ran >> seen",
            secret.display()
        );
        let opts = Opts::write(WRITE_TIMEOUT).net();
        let (_, seen) = commit_with_hook("odesk-jail-home", &script, &opts);
        let _ = fs::remove_file(&secret);
        assert_eq!(seen, "ran\n");
    }

    /// Nor reach what runs on this computer: its ports, the sockets in /run (Docker, D-Bus).
    #[cfg(target_os = "linux")]
    #[test]
    fn a_commit_hook_reaches_nothing_of_this_computer() {
        if !jail::available() {
            return;
        }
        let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = server.local_addr().unwrap().port();
        let script = format!(
            "ls /run > seen
            bash -c 'exec 3<>/dev/tcp/127.0.0.1/{port}' 2>/dev/null && echo reached >> seen
            curl -sS -m 5 https://example.invalid || true"
        );
        let opts = Opts::write(WRITE_TIMEOUT).net();
        let (out, seen) = commit_with_hook("odesk-jail-net", &script, &opts);
        let said = String::from_utf8_lossy(&out.stdout);
        // Without Odesk's program beside the tests there is no door at all, and no message.
        let door = seen.contains("odesk");
        assert!(["", "odesk\n"].contains(&seen.as_str()), "{seen}");
        if door && Command::new("curl").arg("-V").output().is_ok() {
            assert!(said.contains("wanted to reach example.invalid"), "{said}");
        }
    }

    /// What pre-commit downloads for a hook still comes: `cargo test -- --ignored`, with the
    /// internet, pre-commit and Odesk's program built.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs the internet"]
    fn a_commit_hook_downloads_its_tools() {
        let script = "curl -sS -o /dev/null -w '%{http_code} ' https://pypi.org/simple/pip/ > seen
            git ls-remote https://github.com/pre-commit/pre-commit-hooks HEAD | wc -l >> seen
            printf 'repos:\\n- repo: https://github.com/pre-commit/pre-commit-hooks\\n  rev: v5.0.0\\n  hooks:\\n  - id: check-json\\n' > c.yaml
            PRE_COMMIT_HOME=/tmp/pc pre-commit run -c c.yaml --all-files 2>&1 || true";
        let opts = Opts::write(COMMIT_TIMEOUT).net();
        let (out, seen) = commit_with_hook("odesk-jail-tools", script, &opts);
        let said = String::from_utf8_lossy(&out.stdout);
        assert_eq!(seen, "200 1\n", "{said}");
        assert!(
            said.contains("Check JSON") || said.contains("check json"),
            "{said}"
        );
    }

    /// A fetch stays in the repository it was asked for, and does not go through a proxy that
    /// repository names.
    #[test]
    fn a_fetch_neither_enters_submodules_nor_takes_the_repositorys_proxy() {
        let base = env_dir("odesk-online");
        let sh = |script: &str| {
            let out = Command::new("sh")
                .args(["-ec", script])
                .current_dir(&base)
                .env("GIT_CONFIG_COUNT", "3")
                .env("GIT_CONFIG_KEY_0", "protocol.file.allow")
                .env("GIT_CONFIG_VALUE_0", "always")
                .env("GIT_CONFIG_KEY_1", "user.name")
                .env("GIT_CONFIG_VALUE_1", "t")
                .env("GIT_CONFIG_KEY_2", "user.email")
                .env("GIT_CONFIG_VALUE_2", "t@t")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        // The submodule gets a commit, which the next fetch of the main repository names.
        sh(
            "git init -q sub && git -C sub commit -q --allow-empty -m one
            git init -q main && git -C main submodule --quiet add ../sub sub
            git -C main commit -q -m one && git clone -q --recurse-submodules main clone
            git -C clone config fetch.recurseSubmodules true
            git -C clone config submodule.sub.fetchRecurseSubmodules true
            git -C sub commit -q --allow-empty -m two
            git -C main/sub pull -q && git -C main commit -q -a -m two",
        );
        let clone = base.join("clone");
        let online = || Opts::write(NETWORK_TIMEOUT).online();
        let head = |dir: &Path, name: &str| {
            let out = Command::new("git")
                .args(["rev-parse", name])
                .current_dir(dir)
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let upstream = "@{u}";
        let sub_before = head(&clone.join("sub"), "origin/HEAD");
        let fetched = git(&clone, &["fetch"], &online());
        let sub_after = head(&clone.join("sub"), "origin/HEAD");
        let main_after = head(&clone, upstream);
        let main_head = head(&base.join("main"), "HEAD");
        sh("git -C clone config http.proxy http://127.0.0.1:1");
        let refused = git(&clone, &["fetch"], &online());
        let read = git(&clone, &["status"], &Opts::read());
        let _ = fs::remove_dir_all(&base);
        assert!(fetched.ok(), "{}", String::from_utf8_lossy(&fetched.stdout));
        assert_eq!(main_after, main_head, "the repository was fetched");
        assert_eq!(sub_after, sub_before, "the submodule was fetched too");
        assert!(
            refused.error().contains("http.proxy"),
            "{}",
            refused.error()
        );
        assert!(read.ok(), "a read needs no proxy: {}", read.error());
    }

    fn env_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }
}
