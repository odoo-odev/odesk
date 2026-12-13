//! The icon of a service running on this computer (an Odoo server, a dev site), shown next to
//! it under Running services. Read here and handed over as a `data:` URL: the page only shows
//! pictures of its own, and only ever asks for 127.0.0.1, on a port Odesk listed.

use crate::files::encode_base64;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_millis(1500);
/// A favicon is a few KB; a bigger answer is not one.
const MAX_BYTES: u64 = 256 * 1024;
/// Odoo answers `/favicon.ico` with a redirect, to its own static file or the company's icon.
const MAX_REDIRECTS: usize = 3;

/// The service's icon as a `data:` URL, or None when it has none (or is no web server).
#[tauri::command]
pub async fn service_icon(port: u16) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || fetch_icon(port))
        .await
        .ok()
        .flatten()
}

fn fetch_icon(port: u16) -> Option<String> {
    let mut path = "/favicon.ico".to_string();
    for _ in 0..=MAX_REDIRECTS {
        let answer = get(port, &path)?;
        match answer {
            Answer::Redirect(location) => path = local_path(&location, port)?,
            Answer::Body { mime, body } => return data_url(&mime, &body),
        }
    }
    None
}

enum Answer {
    Redirect(String),
    Body { mime: String, body: Vec<u8> },
}

fn get(port: u16, path: &str) -> Option<Answer> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, TIMEOUT).ok()?;
    stream.set_read_timeout(Some(TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(TIMEOUT)).ok()?;
    // HTTP/1.0: the whole answer, then the server closes; no chunks to put back together.
    let request = format!(
        "GET {path} HTTP/1.0\r\nHost: localhost:{port}\r\nAccept: image/*\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).ok()?;
    let mut raw = Vec::new();
    stream.take(MAX_BYTES + 1).read_to_end(&mut raw).ok()?;
    if raw.len() as u64 > MAX_BYTES {
        return None;
    }
    parse(&raw)
}

fn parse(raw: &[u8]) -> Option<Answer> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..split]).ok()?;
    let mut lines = head.lines();
    let status: u16 = lines.next()?.split_whitespace().nth(1)?.parse().ok()?;
    let header = |name: &str| {
        head.lines().skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case(name)
                .then(|| v.trim().to_string())
        })
    };
    match status {
        301 | 302 | 303 | 307 | 308 => Some(Answer::Redirect(header("location")?)),
        200 => Some(Answer::Body {
            mime: header("content-type").unwrap_or_default(),
            body: raw[split + 4..].to_vec(),
        }),
        _ => None,
    }
}

/// The path of a redirect that stays on the same local server; None for one that leaves it.
fn local_path(location: &str, port: u16) -> Option<String> {
    if location.starts_with('/') && !location.starts_with("//") {
        return Some(location.to_string());
    }
    let rest = location.strip_prefix("http://")?;
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let same = [format!("localhost:{port}"), format!("127.0.0.1:{port}")];
    same.contains(&authority.to_lowercase())
        .then(|| if path.is_empty() { "/" } else { path }.to_string())
}

/// Only pictures: an error page served with 200 is not an icon.
fn data_url(mime: &str, body: &[u8]) -> Option<String> {
    let mime = mime
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let mime = match mime.as_str() {
        "image/png"
        | "image/x-icon"
        | "image/vnd.microsoft.icon"
        | "image/svg+xml"
        | "image/gif"
        | "image/jpeg"
        | "image/webp" => mime,
        _ => sniff(body)?.to_string(),
    };
    (!body.is_empty()).then(|| format!("data:{mime};base64,{}", encode_base64(body)))
}

fn sniff(body: &[u8]) -> Option<&'static str> {
    if body.starts_with(&[0, 0, 1, 0]) {
        Some("image/x-icon")
    } else if body.starts_with(b"\x89PNG") {
        Some("image/png")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_only_redirects_that_stay_on_the_server() {
        assert_eq!(
            local_path("/web/static/img/favicon.ico", 8069).as_deref(),
            Some("/web/static/img/favicon.ico")
        );
        assert_eq!(
            local_path("http://localhost:8069/x.ico", 8069).as_deref(),
            Some("/x.ico")
        );
        assert_eq!(
            local_path("http://127.0.0.1:8069", 8069).as_deref(),
            Some("/")
        );
        assert_eq!(local_path("http://localhost:9000/x.ico", 8069), None);
        assert_eq!(local_path("https://example.com/x.ico", 8069), None);
        assert_eq!(local_path("//example.com/x.ico", 8069), None);
    }

    #[test]
    fn keeps_pictures_only() {
        let ok = parse(b"HTTP/1.0 200 OK\r\nContent-Type: image/png\r\n\r\n\x89PNG..").unwrap();
        let Answer::Body { mime, body } = ok else {
            panic!("not a body")
        };
        assert!(data_url(&mime, &body)
            .unwrap()
            .starts_with("data:image/png;base64,"));
        assert_eq!(data_url("text/html; charset=utf-8", b"<html>"), None);
        assert!(data_url("application/octet-stream", &[0, 0, 1, 0, 1])
            .unwrap()
            .starts_with("data:image/x-icon"));
        let moved = parse(b"HTTP/1.1 301 Moved\r\nlocation: /a.ico\r\n\r\n").unwrap();
        assert!(matches!(moved, Answer::Redirect(l) if l == "/a.ico"));
        assert!(parse(b"HTTP/1.0 404 Not Found\r\n\r\n").is_none());
    }

    #[test]
    fn reads_the_icon_of_a_local_server() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for (i, conn) in listener.incoming().take(2).enumerate() {
                let mut conn = conn.unwrap();
                let mut buf = [0; 1024];
                let _ = conn.read(&mut buf);
                let answer: &[u8] = if i == 0 {
                    b"HTTP/1.0 301 Moved\r\nLocation: /web/favicon.ico\r\n\r\n"
                } else {
                    b"HTTP/1.0 200 OK\r\nContent-Type: image/x-icon\r\n\r\n\x00\x00\x01\x00"
                };
                conn.write_all(answer).unwrap();
            }
        });
        assert_eq!(
            fetch_icon(port).as_deref(),
            Some("data:image/x-icon;base64,AAABAA==")
        );
    }
}
