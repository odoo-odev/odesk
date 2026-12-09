//! Demo videos: the kit the AI follows to record a narrated, subtitled Odoo demo (instructions and
//! renderer, both shipped inside Odesk), and the natural voice (Piper) the renderer speaks with.
//!
//! Both live in their own folder, `<data dir>/odesk-demo`, handed to the conversation as one of its
//! folders: never under `~/.config/odev-desk`, which an agent must not reach (see
//! [`crate::workdir::protected_desk_dirs`]). The renderer runs in the sandbox and finds the voice
//! next to itself, so nothing depends on the sandbox's home.

use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

const SKILL: &str = include_str!("../demo/SKILL.md");
const SCRIPT: &str = include_str!("../demo/odesk_demo.py");

/// Piper's last standalone release: one archive with the engine and its libraries.
const PIPER_DOWNLOAD: &str = "https://github.com/rhasspy/piper/releases/download/2023.11.14-2";
/// Voices pinned to a revision the standalone release reads (later configs carry phonemes it
/// rejects), so a checksum stays true.
const VOICES_DOWNLOAD: &str =
    "https://huggingface.co/rhasspy/piper-voices/resolve/9f967d15e9ccdf43078586d1476ee70f314401bd";

const PIPER_SHA256: &[(&str, &str)] = &[
    (
        "piper_linux_x86_64.tar.gz",
        "a50cb45f355b7af1f6d758c1b360717877ba0a398cc8cbe6d2a7a3a26e225992",
    ),
    (
        "piper_linux_aarch64.tar.gz",
        "fea0fd2d87c54dbc7078d0f878289f404bd4d6eea6e7444a77835d1537ab88eb",
    ),
    (
        "piper_macos_x64.tar.gz",
        "ced85c0a3df13945b1e623b878a48fdc2854d5c485b4b67f62857cf551deaf8b",
    ),
    (
        "piper_macos_aarch64.tar.gz",
        "6b1eb03b3735946cb35216e063e7eebcc33a6bbf5dd96ec0217959bf1cdcb0cc",
    ),
];

/// One voice per language: (language, voice, path in the voices repository, model sha256, config sha256).
const VOICES: &[(&str, &str, &str, &str, &str)] = &[
    (
        "fr",
        "fr_FR-siwis-medium",
        "fr/fr_FR/siwis/medium",
        "641d1ab097da2b81128c076810edb052b385decc8be3381814802a64a73baf99",
        "39479916c2db192b5ac9764daddd0c744d83e023ad890c6976c0633ae4df8959",
    ),
    (
        "en",
        "en_US-lessac-medium",
        "en/en_US/lessac/medium",
        "5efe09e69902187827af646e1a6e9d269dee769f9877d17b16b1b46eeaaf019f",
        "efe19c417bed055f2d69908248c6ba650fa135bc868b0e6abb3da181dab690a0",
    ),
];

pub(crate) fn root() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| crate::config::home().join(".local/share"))
        .join("odesk-demo")
}

fn on_path(tool: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(["/usr/bin", "/usr/local/bin", "/opt/homebrew/bin"].map(PathBuf::from))
        .any(|d| d.join(tool).is_file())
}

#[derive(Serialize)]
pub struct Status {
    /// The folder to hand to the conversation.
    root: String,
    /// The instructions the AI reads first.
    skill: String,
    piper: bool,
    /// Languages whose natural voice is downloaded.
    voices: Vec<String>,
    /// A robotic voice to fall back on (espeak-ng, or macOS's own).
    robotic: bool,
    ffmpeg: bool,
}

fn status_of(root: &Path) -> Status {
    let voices = VOICES
        .iter()
        .filter(|(_, name, ..)| root.join("voices").join(format!("{name}.onnx")).is_file())
        .map(|(lang, ..)| lang.to_string())
        .collect();
    Status {
        root: root.to_string_lossy().into(),
        skill: root.join("kit/SKILL.md").to_string_lossy().into(),
        piper: root.join("piper/piper").is_file(),
        voices,
        robotic: on_path("espeak-ng") || cfg!(target_os = "macos"),
        ffmpeg: on_path("ffmpeg"),
    }
}

/// What a demo video can use on this computer: natural voices, robotic voice, ffmpeg.
#[tauri::command]
pub fn demo_status() -> Status {
    status_of(&root())
}

/// Write the kit for a new demo conversation (rewritten each time: it follows Odesk's version).
#[tauri::command]
pub fn demo_prepare() -> Result<Status, String> {
    let root = root();
    let kit = root.join("kit");
    fs::create_dir_all(&kit).map_err(|e| format!("Cannot create {}: {e}", kit.display()))?;
    for (name, text) in [("SKILL.md", SKILL), ("odesk_demo.py", SCRIPT)] {
        let path = kit.join(name);
        if fs::read_to_string(&path).ok().as_deref() != Some(text) {
            fs::write(&path, text).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
        }
    }
    Ok(status_of(&root))
}

fn piper_asset(os: &str, arch: &str) -> Option<&'static str> {
    Some(match (os, arch) {
        ("linux", "x86_64") => "piper_linux_x86_64.tar.gz",
        ("linux", "aarch64") => "piper_linux_aarch64.tar.gz",
        ("macos", "x86_64") => "piper_macos_x64.tar.gz",
        ("macos", "aarch64") => "piper_macos_aarch64.tar.gz",
        _ => return None,
    })
}

fn sha_of(table: &[(&str, &'static str)], name: &str) -> Option<&'static str> {
    table.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
}

/// `curl` into the temporary folder, check, then move into place: a file that fails its check
/// never lands next to the voices.
fn fetch(url: &str, sha: &str, dest: &str, check: &str) -> String {
    format!(
        "curl -fL --progress-bar -o \"$d/f\" {url} && echo \"{sha}  $d/f\" | {check} && mv \"$d/f\" {dest}"
    )
}

/// The visible command downloading Piper (once) and the voice of `lang`, every file checked
/// against its pinned sha256.
fn voice_line(root: &Path, os: &str, arch: &str, lang: &str) -> Option<String> {
    let asset = piper_asset(os, arch)?;
    let piper_sha = sha_of(PIPER_SHA256, asset)?;
    let (_, name, path, model_sha, config_sha) = VOICES.iter().find(|v| v.0 == lang)?;
    let check = if os == "macos" {
        "shasum -a 256 -c -"
    } else {
        "sha256sum -c -"
    };
    let r = crate::pty::shell_quote(&root.to_string_lossy());
    let engine = fetch(
        &format!("{PIPER_DOWNLOAD}/{asset}"),
        piper_sha,
        "\"$d/piper.tgz\"",
        check,
    );
    let model = fetch(
        &format!("{VOICES_DOWNLOAD}/{path}/{name}.onnx"),
        model_sha,
        &format!("{r}/voices/{name}.onnx"),
        check,
    );
    let config = fetch(
        &format!("{VOICES_DOWNLOAD}/{path}/{name}.onnx.json"),
        config_sha,
        &format!("{r}/voices/{name}.onnx.json"),
        check,
    );
    Some(format!(
        "(d=$(mktemp -d) && trap 'rm -rf \"$d\"' EXIT && mkdir -p {r}/voices \
         && {{ [ -x {r}/piper/piper ] || {{ {engine} && tar -xzf \"$d/piper.tgz\" -C {r}; }}; }} \
         && {model} && {config} && echo && echo '✓ {name}')"
    ))
}

/// The download of the natural voice for `lang` (fr, en), to run in a task terminal.
#[tauri::command]
pub fn demo_voice_command(lang: String) -> Result<String, String> {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    voice_line(&root(), os, arch, &lang)
        .map(crate::trust::issue)
        .ok_or_else(|| {
            format!("No natural voice for this computer ({os} {arch}) or this language ({lang}).")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_asset_and_voice_is_checked() {
        for (os, arch) in [
            ("linux", "x86_64"),
            ("linux", "aarch64"),
            ("macos", "x86_64"),
            ("macos", "aarch64"),
        ] {
            for (lang, ..) in VOICES {
                let line = voice_line(Path::new("/d"), os, arch, lang).expect("a command");
                assert_eq!(line.matches("-c -").count(), 3, "{line}");
                assert!(line.contains(piper_asset(os, arch).unwrap()), "{line}");
            }
        }
        assert!(voice_line(Path::new("/d"), "windows", "x86_64", "fr").is_none());
        assert!(voice_line(Path::new("/d"), "linux", "x86_64", "de").is_none());
    }

    #[test]
    fn macos_checks_with_shasum() {
        let line = voice_line(Path::new("/d"), "macos", "aarch64", "en").unwrap();
        assert!(
            line.contains("shasum -a 256 -c -") && !line.contains("sha256sum"),
            "{line}"
        );
    }

    #[test]
    fn the_folder_is_quoted() {
        let line = voice_line(Path::new("/home/a b/odesk-demo"), "linux", "x86_64", "fr").unwrap();
        assert!(
            line.contains("mkdir -p '/home/a b/odesk-demo'/voices"),
            "{line}"
        );
    }

    #[test]
    fn the_kit_is_not_in_odesk_config() {
        assert!(!root().starts_with(crate::config::desk_dir()));
        assert!(SKILL.starts_with("---\nname: odesk-demo-video"));
    }

    #[test]
    fn status_reads_the_folder() {
        let dir = std::env::temp_dir().join(format!("odesk-demo-test-{}", std::process::id()));
        fs::create_dir_all(dir.join("voices")).unwrap();
        fs::write(dir.join("voices/fr_FR-siwis-medium.onnx"), "").unwrap();
        let s = status_of(&dir);
        assert_eq!(s.voices, vec!["fr".to_string()]);
        assert!(!s.piper);
        fs::remove_dir_all(dir).unwrap();
    }
}
