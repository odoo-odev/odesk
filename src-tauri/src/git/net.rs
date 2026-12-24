//! The network of the hooks a commit or a push runs (Linux). Their configuration comes from the
//! work tree, which the agent can write: with the computer's own network they could send the
//! repository anywhere, or talk to what listens on this computer. In the jail they have none
//! (see [`super::jail`]) but a door: a socket of Odesk, which lets through the sites tools are
//! downloaded from and those the user allowed the AI (Settings, "Allowed sites"), as odev does
//! for the agent.
//!
//! Two sides, joined by that socket:
//! - Odesk listens on it, one per space, and connects to the allowed sites ([`socket_for`]);
//! - in the jail, `odesk --hook-net <socket> -- <program>` runs the program with a proxy of its
//!   own on 127.0.0.1, which only passes on what it gets ([`handle_cli`]).

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Duration;

/// The option of Odesk's own program that starts the side in the jail.
pub(super) const OPTION: &str = "--hook-net";
/// Where the jail shows the socket.
pub(super) const GUEST_SOCKET: &str = "/run/odesk/net.sock";

/// Where pre-commit, lefthook and the tools they run are downloaded from.
const TOOL_HOSTS: &[&str] = &[
    "github.com",
    "codeload.github.com",
    "objects.githubusercontent.com",
    "raw.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "pypi.org",
    "files.pythonhosted.org",
    "registry.npmjs.org",
    "registry.yarnpkg.com",
    "nodejs.org",
    "crates.io",
    "index.crates.io",
    "static.crates.io",
    "static.rust-lang.org",
    "proxy.golang.org",
    "sum.golang.org",
    "rubygems.org",
];

const HTTPS: u16 = 443;
const HEAD_MAX: usize = 8 * 1024;
const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Header naming the refused site, for the side in the jail to tell the user.
const REFUSED_HEADER: &str = "X-Odesk-Refused: ";

// ---------------------------------------------------------------- what is allowed

/// The sites a space's hooks reach.
struct Rules {
    /// The user turned the filter off for the AI too.
    any: bool,
    allowed: Vec<String>,
    denied: Vec<String>,
}

/// Whether `host:port` is one of `entries`: `host`, `*.host` (what is under it) or `host:port`.
fn listed(entries: &[String], host: &str, port: u16) -> bool {
    entries.iter().any(|entry| {
        let entry = entry.to_ascii_lowercase();
        if let Some(parent) = entry.strip_prefix("*.") {
            return host
                .strip_suffix(parent)
                .is_some_and(|sub| sub.ends_with('.'));
        }
        entry == host || entry == format!("{host}:{port}")
    })
}

impl Rules {
    fn of(profile: &str) -> Self {
        let mut allowed = crate::allow::hosts_of(profile);
        allowed.extend(TOOL_HOSTS.iter().map(|h| h.to_string()));
        Rules {
            any: crate::allow::net_filter_get() != "on",
            allowed,
            denied: crate::allow::net_deny_list(),
        }
    }

    fn allow(&self, host: &str, port: u16) -> bool {
        // As odev: an address is never one of the sites, it would go around their names.
        if host.parse::<IpAddr>().is_ok() || listed(&self.denied, host, port) {
            return false;
        }
        // A site named with its port is allowed on that port; any other, for https only.
        let exact = format!("{host}:{port}");
        let named = self.allowed.iter().any(|e| e.eq_ignore_ascii_case(&exact));
        named || (port == HTTPS && (self.any || listed(&self.allowed, host, port)))
    }
}

/// An address a name must not lead to: this computer, or its link's own services.
fn local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_unspecified() || v4.is_link_local(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => local(IpAddr::V4(v4)),
            None => {
                v6.is_loopback() || v6.is_unspecified() || (v6.segments()[0] & 0xffc0) == 0xfe80
            }
        },
    }
}

// ---------------------------------------------------------------- Odesk's side

/// The site of a `CONNECT host:port HTTP/1.1` request; `None` for any other request.
fn target(head: &[u8]) -> Option<(String, u16)> {
    let line = std::str::from_utf8(head).ok()?.lines().next()?;
    let mut words = line.split(' ');
    if words.next()? != "CONNECT" {
        return None;
    }
    let (host, port) = words.next()?.rsplit_once(':')?;
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-');
    (!host.is_empty() && host.chars().all(plain)).then_some((host, port.parse().ok()?))
}

/// What a request starts with, up to its blank line, and what came after it.
fn read_head(stream: &mut impl Read) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let mut got = Vec::new();
    let mut chunk = [0; 2048];
    loop {
        let n = stream.read(&mut chunk)?;
        got.extend_from_slice(&chunk[..n]);
        if let Some(at) = got.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = got.split_off(at + 4);
            return Ok((got, rest));
        }
        if n == 0 || got.len() > HEAD_MAX {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
}

fn connect(host: &str, port: u16) -> io::Result<TcpStream> {
    let mut last = io::Error::from(io::ErrorKind::AddrNotAvailable);
    let addresses: Vec<SocketAddr> = (host, port).to_socket_addrs()?.collect();
    for address in addresses.iter().filter(|a| !local(a.ip())) {
        match TcpStream::connect_timeout(address, CONNECT_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Pass on both ways until each side has said all it had to.
fn join(mut unix: UnixStream, mut tcp: TcpStream) -> io::Result<()> {
    let (mut unix_in, mut tcp_out) = (unix.try_clone()?, tcp.try_clone()?);
    let up = thread::spawn(move || {
        let _ = io::copy(&mut unix_in, &mut tcp_out);
        let _ = tcp_out.shutdown(Shutdown::Write);
    });
    let _ = io::copy(&mut tcp, &mut unix);
    let _ = unix.shutdown(Shutdown::Write);
    let _ = up.join();
    Ok(())
}

fn serve(mut client: UnixStream, rules: &Rules) -> io::Result<()> {
    client.set_read_timeout(Some(HEAD_TIMEOUT))?;
    let (head, early) = read_head(&mut client)?;
    client.set_read_timeout(None)?;
    let Some((host, port)) = target(&head) else {
        return client.write_all(b"HTTP/1.1 405 Only https is let through\r\n\r\n");
    };
    if !rules.allow(&host, port) {
        let site = if port == HTTPS {
            host
        } else {
            format!("{host}:{port}")
        };
        let answer = format!("HTTP/1.1 403 Refused by Odesk\r\n{REFUSED_HEADER}{site}\r\n\r\n");
        return client.write_all(answer.as_bytes());
    }
    let mut site = match connect(&host, port) {
        Ok(site) => site,
        Err(_) => return client.write_all(b"HTTP/1.1 502 Site not reached\r\n\r\n"),
    };
    client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")?;
    site.write_all(&early)?;
    join(client, site)
}

const SOCKETS: &str = "odesk-hooks-";

/// Remove the sockets of the Odesks that have ended.
fn forget_ended(base: &Path) {
    for entry in std::fs::read_dir(base).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let pid = name.to_str().and_then(|n| n.strip_prefix(SOCKETS));
        let ended = pid
            .and_then(|p| p.parse::<u32>().ok())
            .is_some_and(|p| !Path::new(&format!("/proc/{p}")).exists());
        if ended {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Odesk's folder for its sockets: the user's only, and never shown to an agent or a hook.
fn sockets_dir() -> io::Result<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    forget_ended(&base);
    let dir = base.join(format!("{SOCKETS}{}", std::process::id()));
    // Left by an Odesk that had the same process number: only its own sockets.
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            std::fs::remove_dir_all(&dir)?;
            std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        }
        made => made?,
    }
    Ok(dir)
}

fn listen(socket: &Path, rules: impl Fn() -> Rules + Send + 'static) -> io::Result<()> {
    let listener = UnixListener::bind(socket)?;
    thread::spawn(move || {
        for client in listener.incoming().flatten() {
            // Read again each time: a site the user has just allowed is.
            let rules = rules();
            thread::spawn(move || serve(client, &rules));
        }
    });
    Ok(())
}

/// The socket the hooks of the repository in `dir` reach their sites by, listened to from the
/// first time it is asked for. `None` when it cannot be: they then have no network.
pub(super) fn socket_for(dir: &Path) -> Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    static OPEN: Mutex<Option<HashMap<String, PathBuf>>> = Mutex::new(None);
    let folder = DIR.get_or_init(|| sockets_dir().ok()).as_ref()?;
    let profiles = crate::profiles::load_profiles();
    let profile = crate::profiles::resolve_profile_in(&profiles, &dir.to_string_lossy())
        .map(|p| p.id)
        .unwrap_or_default();
    let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    let open = open.get_or_insert_with(HashMap::new);
    if let Some(socket) = open.get(&profile) {
        return Some(socket.clone());
    }
    // Numbered: a name of any length must not make the path too long for a socket.
    let socket = folder.join(format!("{}.sock", open.len()));
    let of = profile.clone();
    listen(&socket, move || Rules::of(&of)).ok()?;
    open.insert(profile, socket.clone());
    Some(socket)
}

// ---------------------------------------------------------------- the jail's side

/// The site an answer of Odesk's side says it refused.
fn refused(answer: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(answer);
    let site = text.lines().find_map(|l| l.strip_prefix(REFUSED_HEADER))?;
    text.starts_with("HTTP/1.1 403 ").then(|| site.to_string())
}

fn pass_on(mut client: TcpStream, socket: &Path) -> io::Result<()> {
    let mut odesk = UnixStream::connect(socket)?;
    let (head, early) = read_head(&mut client)?;
    odesk.write_all(&head)?;
    odesk.write_all(&early)?;
    let (answer, early) = read_head(&mut odesk)?;
    if let Some(site) = refused(&answer) {
        eprintln!(
            "Odesk: a check wanted to reach {site}, which is not an allowed site. If you trust \
             it, add it in Odesk under \"Allowed sites\", then try again."
        );
    }
    client.write_all(&answer)?;
    client.write_all(&early)?;
    join(odesk, client)
}

/// Run `program` with the proxy variables every download tool reads, and return its exit code.
fn run_behind(socket: &Path, program: &[std::ffi::OsString]) -> io::Result<i32> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let proxy = format!("http://{}", listener.local_addr()?);
    let socket = socket.to_path_buf();
    thread::spawn(move || {
        for client in listener.incoming().flatten() {
            let socket = socket.clone();
            thread::spawn(move || pass_on(client, &socket));
        }
    });
    let (name, args) = program.split_first().ok_or(io::ErrorKind::InvalidInput)?;
    let mut command = Command::new(name);
    command.args(args);
    for var in ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY"] {
        command.env(var, &proxy).env(var.to_lowercase(), &proxy);
    }
    for var in ["NO_PROXY", "no_proxy"] {
        command.env(var, "localhost,127.0.0.1,::1");
    }
    let status = command.status()?;
    Ok(status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or_default()))
}

/// `odesk --hook-net <socket> -- <program> <args>`, the side in the jail: does not return when
/// the command line was that one.
pub(crate) fn handle_cli() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let [option, socket, dashes, program @ ..] = args.as_slice() else {
        return;
    };
    if option != OPTION || dashes != "--" {
        return;
    }
    match run_behind(Path::new(socket), program) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("odesk: {}: {e}", program[0].to_string_lossy());
            std::process::exit(127);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(allowed: &[&str], denied: &[&str]) -> Rules {
        let own = |hosts: &[&str]| hosts.iter().map(|h| h.to_string()).collect();
        Rules {
            any: false,
            allowed: own(allowed),
            denied: own(denied),
        }
    }

    #[test]
    fn only_listed_sites_are_allowed() {
        let r = rules(
            &["pypi.org", "*.odoo.com", "git.lan:8443"],
            &["bad.odoo.com"],
        );
        assert!(r.allow("pypi.org", 443));
        assert!(!r.allow("pypi.org", 22));
        assert!(!r.allow("evilpypi.org", 443));
        assert!(!r.allow("pypi.org.evil.com", 443));
        assert!(r.allow("www.odoo.com", 443));
        assert!(!r.allow("odoo.com", 443));
        assert!(!r.allow("evilodoo.com", 443));
        assert!(!r.allow("bad.odoo.com", 443));
        assert!(r.allow("git.lan", 8443));
        assert!(!r.allow("git.lan", 443));
        let off = Rules { any: true, ..r };
        assert!(off.allow("example.com", 443));
        assert!(!off.allow("example.com", 25));
        assert!(!off.allow("bad.odoo.com", 443));
        assert!(!off.allow("192.168.1.1", 443));
    }

    #[test]
    fn a_name_never_leads_to_this_computer() {
        for ip in [
            "127.0.0.1",
            "0.0.0.0",
            "169.254.169.254",
            "::1",
            "::ffff:127.0.0.1",
            "fe80::1",
        ] {
            assert!(local(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["192.168.1.50", "140.82.121.4", "2606:50c0::1"] {
            assert!(!local(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn only_a_connect_request_names_a_site() {
        let ok = target(b"CONNECT PyPI.org:443 HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(ok, Some(("pypi.org".into(), 443)));
        assert_eq!(target(b"GET http://pypi.org/ HTTP/1.1\r\n\r\n"), None);
        assert_eq!(target(b"CONNECT a/b:443 HTTP/1.1\r\n\r\n"), None);
        assert_eq!(target(b"CONNECT pypi.org HTTP/1.1\r\n\r\n"), None);
    }

    /// Both sides together, a program asking for a site that is not allowed.
    #[test]
    fn a_refused_site_is_named() {
        let dir = std::env::temp_dir().join(format!("odesk-hook-net-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("0.sock");
        listen(&socket, || rules(&["pypi.org"], &[])).unwrap();
        let mut odesk = UnixStream::connect(&socket).unwrap();
        odesk
            .write_all(b"CONNECT example.com:443 HTTP/1.1\r\n\r\n")
            .unwrap();
        let (answer, _) = read_head(&mut odesk).unwrap();
        let exit = run_behind(&socket, &["sh".into(), "-c".into(), "exit 7".into()]);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(refused(&answer).as_deref(), Some("example.com"));
        assert_eq!(exit.unwrap(), 7);
        assert_eq!(
            refused(b"HTTP/1.1 200 ok\r\nX-Odesk-Refused: a\r\n\r\n"),
            None
        );
    }
}
