//! Whether yolo mode (`odev ai -y`) may be used at all: a flag file that only the command
//! line writes (`odev-desk --yolo on|off|status`), never the app, and that nothing in the
//! app points to. Without it the app offers no yolo anywhere, and starts nothing with -y.

use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

fn flag() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_default()
        .join(".config")
        .join("odev-desk")
        .join("yolo-authorized")
}

#[tauri::command]
pub fn yolo_authorized() -> bool {
    flag().exists()
}

/// `odev-desk --yolo on|off|status`, handled before any window opens: true when the
/// command line was this one (the app then exits).
pub fn handle_cli() -> bool {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [opt, value] = args.as_slice() else {
        return false;
    };
    if opt != "--yolo" {
        return false;
    }
    let path = flag();
    let done = match value.as_str() {
        "on" => path
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|_| fs::write(&path, "")),
        "off" => match fs::remove_file(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            other => other,
        },
        "status" => Ok(()),
        _ => {
            eprintln!("usage: odev-desk --yolo on|off|status");
            std::process::exit(2);
        }
    };
    if let Err(e) = done {
        eprintln!("{}: {e}", path.display());
        std::process::exit(1);
    }
    println!(
        "yolo {}",
        if path.exists() {
            "authorized"
        } else {
            "not authorized"
        }
    );
    true
}
