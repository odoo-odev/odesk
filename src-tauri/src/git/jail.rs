//! Git confined to the repository it works on: bubblewrap on Linux, Seatbelt on macOS,
//! as odev confines the agent. A hook run by a commit (pre-commit, lefthook) reads its
//! configuration from the work tree, which the agent can write: inside the jail it sees
//! the repository, the system and the tools on the PATH, but not the user's home (keys,
//! tokens, Odesk's settings), and it can write only to the repository and the hook cache.
//! Commands reaching a remote (fetch, push) need the user's credentials: they run outside,
//! without hooks.

use std::collections::HashMap;
use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long the repository folders of a directory are remembered.
const ROOTS_TTL: Duration = Duration::from_secs(60);

/// Variables passed into the jail; everything else (tokens in the environment...) stays out.
const KEPT_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    // Hooks run in the Output panel's terminal keep their colours.
    "TERM",
    "COLORTERM",
    "LOGNAME",
    "LANG",
    // Seatbelt lets git write to the per-user temporary folder; bwrap gives a fresh /tmp.
    #[cfg(target_os = "macos")]
    "TMPDIR",
    "XDG_CACHE_HOME",
    "PRE_COMMIT_HOME",
];

/// Files of the home git reads (user settings).
#[cfg(target_os = "linux")]
const HOME_GIT_FILES: &[&str] = &[".gitconfig", ".config/git"];

/// Home folders a hook may need to read: tool installations, never settings or secrets.
#[cfg(target_os = "linux")]
const HOME_TOOL_DIRS: &[&str] = &[
    ".local/bin",
    ".local/share/pipx",
    ".local/pipx",
    ".local/share/uv",
    ".pyenv",
    ".npm-global",
    ".cargo/bin",
    // Downloaded crates: without them a hook running cargo (clippy) downloads and builds
    // every dependency again, minutes of silence before a commit or a push.
    ".cargo/registry",
    ".cargo/git",
    ".rustup",
    ".nvm",
];

/// Under the home on macOS, where Seatbelt cannot hide but can deny reading.
#[cfg(target_os = "macos")]
const MAC_SECRETS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".docker",
    ".kube",
    ".netrc",
    ".pypirc",
    ".npmrc",
    ".config/gh",
    ".config/odev",
    ".config/odev-desk",
    "Library/Application Support/com.odoo.odev-desk",
    "Library/Cookies",
    "Library/Mail",
    "Library/Messages",
    "Library/Safari",
];

/// What the confined git may do.
pub(super) struct Access {
    /// Write to the repository (stage, commit) and run its hooks.
    pub(super) write: bool,
    /// Also to its settings and hooks (see [`Guarded`]): only for a command that runs no hook.
    pub(super) settings: bool,
}

/// What a hook must not rewrite in a repository, or the next git on the host, out of any jail,
/// would run what it left there: a setting naming a command, another hook, or a whole new git
/// folder put in place of the real one. odev keeps the same from the agent.
#[derive(Default, Debug, PartialEq)]
struct Guarded {
    /// Git folders, each mounted on itself: a mount point cannot be moved away.
    folders: Vec<PathBuf>,
    /// Settings, hooks, and the files naming another git folder.
    read_only: Vec<PathBuf>,
}

const GUARDED_ENTRIES: &[&str] = &["config", "config.worktree", "hooks"];
const GUARDED_LINKS: &[&str] = &["commondir", "gitdir", "config.worktree"];
/// How deep submodules nest under `modules/` (a submodule's name may hold slashes).
const MODULES_DEPTH: u8 = 6;

fn is_git_dir(dir: &Path) -> bool {
    dir.join("HEAD").is_file() && dir.join("objects").is_dir()
}

impl Guarded {
    fn of(roots: &[PathBuf]) -> Self {
        let mut guarded = Guarded::default();
        for root in roots {
            let dot_git = root.join(".git");
            if dot_git.is_dir() {
                guarded.folders.push(dot_git.clone());
                guarded.git_dir(&dot_git);
            } else if dot_git.is_file() {
                // A linked worktree: the file names its git folder.
                guarded.read_only.push(dot_git);
            }
            if is_git_dir(root) {
                guarded.git_dir(root);
            }
        }
        guarded
    }

    fn git_dir(&mut self, dir: &Path) {
        // Missing, a hook would create it: an empty one can be kept read-only (as odev does).
        let hooks = dir.join("hooks");
        if hooks.symlink_metadata().is_err() {
            let _ = std::fs::create_dir(&hooks);
        }
        self.keep(dir, GUARDED_ENTRIES);
        for worktree in subdirs(&dir.join("worktrees")) {
            self.keep(&worktree, GUARDED_LINKS);
        }
        self.modules(&dir.join("modules"), MODULES_DEPTH);
    }

    fn modules(&mut self, dir: &Path, depth: u8) {
        for sub in subdirs(dir) {
            if is_git_dir(&sub) {
                self.keep(&sub, GUARDED_ENTRIES);
                self.modules(&sub.join("modules"), depth.saturating_sub(1));
            } else if depth > 0 {
                self.modules(&sub, depth - 1);
            }
        }
    }

    /// A link is left alone: what it points to is not the repository's.
    fn keep(&mut self, dir: &Path, names: &[&str]) {
        let found = names.iter().map(|n| dir.join(n));
        self.read_only
            .extend(found.filter(|p| p.symlink_metadata().is_ok_and(|m| !m.is_symlink())));
    }
}

fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    dirs.sort();
    dirs
}

/// A command line ready to start: the program, its arguments, and whether the environment
/// must be cleared (the caller then adds only its own variables).
pub(super) struct Line {
    pub(super) program: PathBuf,
    pub(super) args: Vec<String>,
    pub(super) clear_env: bool,
    /// Variables of its own, set in both cases.
    pub(super) env: Vec<(String, String)>,
}

impl Line {
    pub(super) fn plain(program: &Path, args: &[&str]) -> Self {
        Line {
            program: program.to_path_buf(),
            args: args.iter().map(|a| a.to_string()).collect(),
            clear_env: false,
            env: Vec::new(),
        }
    }

    /// A program that runs git by itself, on the host: with [`super::guard::env`].
    pub(super) fn host_tool(program: &Path, args: &[&str]) -> Self {
        Line {
            env: super::guard::env(),
            ..Line::plain(program, args)
        }
    }

    /// The same, as a line for a shell (the Output panel's terminal), the environment
    /// trimmed with `env -i` when confined.
    pub(super) fn shell(&self) -> String {
        let q = crate::pty::shell_quote;
        let mut words: Vec<String> = Vec::new();
        if self.clear_env {
            words.extend(["env".into(), "-i".into()]);
            for name in KEPT_ENV {
                if let Ok(value) = env::var(name) {
                    words.push(q(&format!("{name}={value}")));
                }
            }
        }
        words.extend(self.env.iter().map(|(k, v)| q(&format!("{k}={v}"))));
        words.push(q(&self.program.to_string_lossy()));
        words.extend(self.args.iter().map(|a| q(a)));
        words.join(" ")
    }

    /// The process to spawn, environment trimmed to [`KEPT_ENV`] when confined.
    pub(super) fn command(&self) -> Command {
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.args);
        if self.clear_env {
            cmd.env_clear();
            for name in KEPT_ENV {
                if let Some(value) = env::var_os(name) {
                    cmd.env(name, value);
                }
            }
        }
        cmd.envs(self.env.iter().map(|(k, v)| (k, v)));
        cmd
    }
}

/// `program args` (git, or a hook) run in `dir`, confined when the system offers it. Without a working sandbox
/// (no bwrap, user namespaces disabled) git runs as before: [`super::guard`] still applies.
pub(super) fn line(program: &Path, dir: &Path, args: &[&str], access: &Access) -> Line {
    if !available() {
        return Line::plain(program, args);
    }
    let roots = repository_roots(Path::new("git"), dir);
    match confine(program, dir, args, &roots, access) {
        Some(line) => line,
        None => Line::plain(program, args),
    }
}

fn home() -> Option<PathBuf> {
    dirs::home_dir().filter(|h| h.is_absolute() && h != Path::new("/"))
}

/// Where pre-commit keeps the environments of its hooks.
fn pre_commit_cache(home: &Path) -> PathBuf {
    if let Some(dir) = env::var_os("PRE_COMMIT_HOME") {
        return PathBuf::from(dir);
    }
    match env::var_os("XDG_CACHE_HOME") {
        Some(cache) => PathBuf::from(cache).join("pre-commit"),
        None => home.join(".cache/pre-commit"),
    }
}

/// Folders the repository of `dir` lives in: its work tree and its git folder, which is
/// elsewhere for a linked worktree. Asked to git outside the jail, which only prints them.
fn repository_roots(git: &Path, dir: &Path) -> Vec<PathBuf> {
    type Cache = Mutex<HashMap<PathBuf, (Instant, Vec<PathBuf>)>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some((at, roots)) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(dir) {
        if at.elapsed() < ROOTS_TTL {
            return roots.clone();
        }
    }
    let out = Command::new(git)
        .current_dir(dir)
        .args(super::guard::ALWAYS)
        .args(super::guard::NO_HOOKS)
        .args(["rev-parse", "--path-format=absolute", "--show-toplevel"])
        .args(["--git-common-dir"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let mut roots: Vec<PathBuf> = match out {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.is_empty())
            .map(PathBuf::from)
            .collect(),
        _ => Vec::new(),
    };
    if roots.is_empty() {
        roots.push(dir.to_path_buf());
    }
    let mut kept: Vec<PathBuf> = Vec::new();
    let home = home().and_then(|h| h.canonicalize().ok());
    let roots = roots
        .into_iter()
        .filter_map(|r| r.canonicalize().ok())
        .filter(|r| mountable(r, home.as_deref()));
    for root in roots {
        if !kept.iter().any(|k| root.starts_with(k)) {
            kept.retain(|k| !k.starts_with(&root));
            kept.push(root);
        }
    }
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(dir.to_path_buf(), (Instant::now(), kept.clone()));
    kept
}

/// Whether `root`, named by the repository, may be mounted writable for its hooks: a `.git`
/// file or `commondir` the agent wrote may name any folder, so never the home or one of its
/// parents, nor Odesk's own settings.
fn mountable(root: &Path, home: Option<&Path>) -> bool {
    let above_home = home.is_none_or(|h| h.starts_with(root));
    !above_home && !crate::workdir::is_desk_config_path(&root.to_string_lossy())
}

/// The PATH folders under the home, with the virtualenv each belongs to (its `python`
/// links into `lib/`), so a tool installed there still starts.
#[cfg(target_os = "linux")]
fn home_path_dirs(home: &Path, path: &std::ffi::OsStr) -> Vec<PathBuf> {
    env::split_paths(path)
        .filter(|p| p.starts_with(home) && p != home)
        .map(|p| match p.parent() {
            Some(venv) if venv.join("pyvenv.cfg").is_file() => venv.to_path_buf(),
            _ => p,
        })
        .collect()
}

/// Folders and files of the home the jail shows, read-only.
#[cfg(target_os = "linux")]
fn home_reads(home: &Path) -> Vec<PathBuf> {
    let mut reads: Vec<PathBuf> = HOME_GIT_FILES
        .iter()
        .chain(HOME_TOOL_DIRS)
        .map(|rel| home.join(rel))
        .chain(home_path_dirs(
            home,
            &env::var_os("PATH").unwrap_or_default(),
        ))
        .filter(|p| p.exists())
        .collect();
    reads.sort();
    reads.dedup();
    reads
}

/// Whether bwrap can set up what [`confine`] asks for: in a container (a CI job), unsharing
/// works but mounting a new /proc is refused, and every confined git command would fail.
#[cfg(target_os = "linux")]
pub(super) fn available() -> bool {
    static OK: OnceLock<bool> = OnceLock::new();
    *OK.get_or_init(|| {
        Command::new("bwrap")
            .args(["--die-with-parent", "--unshare-all", "--ro-bind", "/", "/"])
            .args([
                "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "true",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

/// Whether this bwrap (0.8+) can keep the jail from creating user namespaces.
#[cfg(target_os = "linux")]
fn can_disable_userns() -> bool {
    static OK: OnceLock<bool> = OnceLock::new();
    *OK.get_or_init(|| {
        Command::new("bwrap")
            .args([
                "--unshare-user",
                "--disable-userns",
                "--ro-bind",
                "/",
                "/",
                "true",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

#[cfg(target_os = "linux")]
fn confine(
    git: &Path,
    dir: &Path,
    args: &[&str],
    roots: &[PathBuf],
    access: &Access,
) -> Option<Line> {
    let home = home()?;
    let s = |p: &Path| p.to_string_lossy().into_owned();
    // A session of its own: a hook cannot push keys into the terminal it was started from.
    let mut a: Vec<String> = vec![
        "--die-with-parent".into(),
        "--new-session".into(),
        "--unshare-all".into(),
    ];
    if can_disable_userns() {
        // Nor become root of a namespace of its own (nftables, mounts... behind many exploits).
        a.extend(["--unshare-user".into(), "--disable-userns".into()]);
    }
    if access.write {
        // pre-commit installs a hook's environment the first time it runs.
        a.push("--share-net".into());
    }
    for sys in ["/usr", "/etc", "/opt", "/nix", "/snap"] {
        a.extend(["--ro-bind-try".into(), sys.into(), sys.into()]);
    }
    for link in ["/bin", "/sbin", "/lib", "/lib64", "/lib32"] {
        a.extend(["--ro-bind-try".into(), link.into(), link.into()]);
    }
    // /run carries the DNS stub resolv.conf points to; the user's sockets stay hidden.
    a.extend(["--ro-bind-try".into(), "/run".into(), "/run".into()]);
    a.extend(["--tmpfs".into(), "/run/user".into()]);
    a.extend([
        "--dev".into(),
        "/dev".into(),
        "--proc".into(),
        "/proc".into(),
    ]);
    a.extend(["--tmpfs".into(), "/tmp".into(), "--tmpfs".into(), s(&home)]);
    for read in home_reads(&home) {
        a.extend(["--ro-bind".into(), s(&read), s(&read)]);
    }
    let bind = if access.write { "--bind" } else { "--ro-bind" };
    if access.write {
        let cache = pre_commit_cache(&home);
        let _ = std::fs::create_dir_all(&cache);
        a.extend(["--bind-try".into(), s(&cache), s(&cache)]);
    }
    for root in roots {
        a.extend([bind.into(), s(root), s(root)]);
    }
    if access.write && !access.settings {
        let guarded = Guarded::of(roots);
        for folder in &guarded.folders {
            a.extend(["--bind-try".into(), s(folder), s(folder)]);
        }
        for kept in &guarded.read_only {
            a.extend(["--ro-bind-try".into(), s(kept), s(kept)]);
        }
    }
    // Only the real folders are mounted: a folder reached through a link (~/infra -> SoEz) is
    // not there under its link's name.
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    a.extend(["--chdir".into(), s(&dir), "--".into(), s(git)]);
    a.extend(args.iter().map(|x| x.to_string()));
    Some(Line {
        program: PathBuf::from("bwrap"),
        args: a,
        clear_env: true,
        env: Vec::new(),
    })
}

#[cfg(target_os = "macos")]
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

#[cfg(target_os = "macos")]
pub(super) fn available() -> bool {
    Path::new(SANDBOX_EXEC).is_file()
}

/// A path as a Seatbelt string, canonical (Seatbelt matches `/private/var`, not `/var`).
#[cfg(target_os = "macos")]
fn sbpl(path: &Path) -> String {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let text = path.to_string_lossy();
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(target_os = "macos")]
fn confine(
    git: &Path,
    _dir: &Path,
    args: &[&str],
    roots: &[PathBuf],
    access: &Access,
) -> Option<Line> {
    let home = home()?;
    let mut p = vec!["(version 1)".to_string(), "(allow default)".into()];
    p.push("(deny file-write*)".into());
    for dev in ["/dev/null", "/dev/zero", "/dev/tty", "/dev/dtracehelper"] {
        p.push(format!(
            "(allow file-write* (literal {}))",
            sbpl(Path::new(dev))
        ));
    }
    let mut writable = vec![PathBuf::from("/private/tmp")];
    if let Some(tmp) = env::var_os("TMPDIR") {
        writable.push(PathBuf::from(tmp));
    }
    if access.write {
        let cache = pre_commit_cache(&home);
        let _ = std::fs::create_dir_all(&cache);
        writable.push(cache);
        writable.extend(roots.iter().cloned());
    } else {
        p.push("(deny network*)".into());
    }
    for w in &writable {
        p.push(format!("(allow file-write* (subpath {}))", sbpl(w)));
    }
    // After the folders they are in: the last rule that matches wins.
    if access.write && !access.settings {
        let guarded = Guarded::of(roots);
        for folder in &guarded.folders {
            p.push(format!("(deny file-write* (literal {}))", sbpl(folder)));
        }
        for kept in &guarded.read_only {
            p.push(format!("(deny file-write* (subpath {}))", sbpl(kept)));
        }
    }
    for secret in MAC_SECRETS {
        let path = home.join(secret);
        if path.exists() {
            p.push(format!("(deny file-read* (subpath {}))", sbpl(&path)));
        }
    }
    let mut a = vec![
        "-p".to_string(),
        p.join("\n"),
        git.to_string_lossy().into_owned(),
    ];
    a.extend(args.iter().map(|x| x.to_string()));
    Some(Line {
        program: PathBuf::from(SANDBOX_EXEC),
        args: a,
        clear_env: true,
        env: Vec::new(),
    })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn a_virtualenv_on_the_path_is_shown_whole() {
        let home = env::temp_dir().join(format!("odesk-jail-{}", std::process::id()));
        let venv = home.join(".config/odev/venv");
        std::fs::create_dir_all(venv.join("bin")).unwrap();
        std::fs::write(venv.join("pyvenv.cfg"), "").unwrap();
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        let path = env::join_paths([venv.join("bin"), home.join(".local/bin")]).unwrap();
        let dirs = home_path_dirs(&home, &path);
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(dirs, vec![venv, home.join(".local/bin")]);
    }

    #[test]
    fn downloaded_crates_are_shown_but_not_cargo_settings() {
        let home = env::temp_dir().join(format!("odesk-jail-cargo-{}", std::process::id()));
        std::fs::create_dir_all(home.join(".cargo/registry")).unwrap();
        std::fs::write(home.join(".cargo/credentials.toml"), "").unwrap();
        let reads = home_reads(&home);
        let _ = std::fs::remove_dir_all(&home);
        assert!(reads.contains(&home.join(".cargo/registry")));
        assert!(!reads.iter().any(|r| r == &home.join(".cargo")));
    }

    #[test]
    fn a_linked_folder_is_entered_by_its_real_path() {
        let tmp = env::temp_dir().join(format!("odesk-jail-link-{}", std::process::id()));
        let real = tmp.join("SoEz");
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink("SoEz", tmp.join("infra")).unwrap();
        let real = real.canonicalize().unwrap();
        let line = confine(
            Path::new("git"),
            &tmp.join("infra"),
            &["status"],
            std::slice::from_ref(&real),
            &Access {
                write: false,
                settings: false,
            },
        );
        let _ = std::fs::remove_dir_all(&tmp);
        let args = line.expect("a home to confine in").args;
        let at = args.iter().position(|a| a == "--chdir").unwrap();
        assert_eq!(args[at + 1], real.to_string_lossy());
    }

    #[test]
    fn the_home_is_never_mounted_for_a_hook() {
        let home = Path::new("/home/someone");
        assert!(!mountable(home, Some(home)));
        assert!(!mountable(Path::new("/home"), Some(home)));
        assert!(!mountable(Path::new("/"), Some(home)));
        assert!(mountable(Path::new("/home/someone/src/repo"), Some(home)));
        assert!(!mountable(Path::new("/home/someone/src/repo"), None));
    }

    /// A repository whose `.git` file names the home: a commit must not get it writable.
    #[test]
    fn a_git_file_pointing_at_the_home_is_dropped() {
        let Some(home) = home().and_then(|h| h.canonicalize().ok()) else {
            return;
        };
        let repo = env::temp_dir().join(format!("odesk-jail-gitfile-{}", std::process::id()));
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join(".git"), format!("gitdir: {}\n", home.display())).unwrap();
        let roots = repository_roots(Path::new("git"), &repo);
        let _ = std::fs::remove_dir_all(&repo);
        assert!(!roots.iter().any(|r| home.starts_with(r)), "{roots:?}");
    }
}
