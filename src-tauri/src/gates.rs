//! Features that only the command line can turn on (`odesk --<name> on|off|status`), never the
//! app, and that nothing in the app points to: each is a flag file under Odesk's settings
//! folder. Without its flag, the app offers nothing of the feature and refuses to run it.
//!
//! - yolo mode (`odev ai -y`): the app offers no yolo anywhere, and starts nothing with -y.
//! - the browser button for Odoo tasks (`--bookmarklet`, see [`crate::bookmarklet`]): no
//!   setting to install it, no banner, and the `odesk://task` link is ignored.

use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

/// A feature behind the command line: its option (`--yolo`) and its flag file.
struct Gate {
    option: &'static str,
    file: &'static str,
}

const YOLO: Gate = Gate {
    option: "--yolo",
    file: "yolo-authorized",
};

const BOOKMARKLET: Gate = Gate {
    option: "--bookmarklet",
    file: "bookmarklet-authorized",
};

const GATES: [Gate; 2] = [YOLO, BOOKMARKLET];

fn flag(gate: &Gate) -> PathBuf {
    dirs::home_dir()
        .unwrap_or_default()
        .join(".config")
        .join("odev-desk")
        .join(gate.file)
}

#[tauri::command]
pub fn yolo_authorized() -> bool {
    flag(&YOLO).exists()
}

#[tauri::command]
pub fn bookmarklet_authorized() -> bool {
    flag(&BOOKMARKLET).exists()
}

/// `odesk --<gate> on|off|status`, handled before any window opens: true when the command line
/// was one of these (the app then exits).
pub fn handle_cli() -> bool {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [opt, value] = args.as_slice() else {
        return false;
    };
    let Some(gate) = GATES.iter().find(|g| g.option == opt) else {
        return false;
    };
    let path = flag(gate);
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
            eprintln!("usage: odesk {} on|off|status", gate.option);
            std::process::exit(2);
        }
    };
    if let Err(e) = done {
        eprintln!("{}: {e}", path.display());
        std::process::exit(1);
    }
    let name = gate.option.trim_start_matches('-');
    println!(
        "{name} {}",
        if path.exists() {
            "authorized"
        } else {
            "not authorized"
        }
    );
    true
}
