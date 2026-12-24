//! Dictation in a chat (prototype): the microphone's sound is turned into text on this computer
//! by whisper.cpp's `whisper-cli`. Nothing said leaves the machine nor is written to disk: a
//! phrase goes from the page to whisper's stdin. Only the speech model is downloaded, once, when
//! the user asks for it, and checked against its fingerprint.

use crate::config::home;
use crate::system::run_with;
use serde::Serialize;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tauri::ipc::{InvokeBody, Request};

/// A speech model of whisper's, from its authors' page.
struct Model {
    file: &'static str,
    sha256: &'static str,
    mb: u32,
}

const MODELS_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";
/// Writes the drafts, and the phrases too unless the user prefers the other one.
const SMALL: Model = Model {
    file: "ggml-small-q5_1.bin",
    sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
    mb: 181,
};
/// Half the mistakes in French, but 15 s a phrase without a graphics chip.
const TURBO: Model = Model {
    file: "ggml-large-v3-turbo-q5_0.bin",
    sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
    mb: 547,
};

/// The models dictation needs and does not have.
fn missing(precise: bool) -> Vec<&'static Model> {
    let needed: &[&Model] = if precise {
        &[&SMALL, &TURBO]
    } else {
        &[&SMALL]
    };
    let gone = |m: &&&'static Model| !model_path(m).is_file();
    needed.iter().filter(gone).copied().collect()
}

const RATE: u32 = 16_000;
/// A phrase is cut at 25 s by the page (whisper reads 30 s at a time): more is not one.
const MAX_SECONDS: usize = 30;

#[derive(Serialize)]
pub struct VoiceStatus {
    engine: bool,
    /// The command installing the engine when it is missing, if Odesk knows one here.
    install: Option<String>,
    /// Size of what is left to download, 0 when nothing is.
    missing_mb: u32,
}

fn model_path(model: &Model) -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".local/share"))
        .join("odesk/voice")
        .join(model.file)
}

/// `whisper-cli` in the PATH, or where the setup check installs it: a session started before
/// `~/.local/bin` existed does not have it in its PATH.
pub(crate) fn engine() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain([home().join(".local/bin")])
        .map(|dir| dir.join("whisper-cli"))
        .find(|p| p.is_file())
}

#[tauri::command]
pub async fn voice_status(precise: bool) -> VoiceStatus {
    let engine = engine().is_some();
    let install = match engine {
        true => None,
        false => crate::system::fix_of("whisper").map(crate::trust::issue),
    };
    VoiceStatus {
        engine,
        install,
        missing_mb: missing(precise).iter().map(|m| m.mb).sum(),
    }
}

fn sha256(path: &Path) -> Option<String> {
    let quoted = crate::pty::shell_quote(&path.to_string_lossy());
    let out = run_with(
        &format!("sha256sum {quoted} 2>/dev/null || shasum -a 256 {quoted}"),
        Duration::from_secs(60),
    );
    out.ok()
        .then(|| out.text.split_whitespace().next().map(str::to_string))?
}

/// Download a speech model; an interrupted download goes on where it stopped.
fn fetch(model: &Model) -> Result<(), String> {
    let path = model_path(model);
    let dir = path.parent().ok_or("no folder")?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let part = dir.join(format!("{}.part", model.file));
    let status = Command::new("curl")
        .args(["-fsSL", "--proto", "=https", "--proto-redir", "=https"])
        .args(["--connect-timeout", "20", "-C", "-", "-o"])
        .arg(&part)
        .arg(format!("{MODELS_URL}/{}", model.file))
        .stdin(Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("curl: {status}"));
    }
    if sha256(&part).as_deref() != Some(model.sha256) {
        let _ = fs::remove_file(&part);
        return Err("the downloaded file is not the expected one".into());
    }
    fs::rename(&part, &path).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn voice_fetch_model(precise: bool) -> Result<(), String> {
    let all = move || missing(precise).into_iter().try_for_each(fetch);
    tauri::async_runtime::spawn_blocking(all)
        .await
        .map_err(|e| e.to_string())?
}

/// 16-bit mono samples as a WAV file.
fn wav(pcm: &[u8]) -> Vec<u8> {
    let len = pcm.len() as u32;
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend(b"RIFF");
    out.extend((36 + len).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes()); // PCM
    out.extend(1u16.to_le_bytes()); // mono
    out.extend(RATE.to_le_bytes());
    out.extend((RATE * 2).to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(len.to_le_bytes());
    out.extend(pcm);
    out
}

/// What whisper writes for a noise or a silence, learnt from video subtitles. Sent on its own
/// after the wait, it would be a message nobody said.
const NOT_SAID: &[&str] = &[
    "amara.org",
    "sous-titrage",
    "sous-titres réalisés",
    "merci d'avoir regardé",
    "thanks for watching",
    "thank you for watching",
];

/// The words of whisper's output: no `[Musique]`, `(rires)` nor subtitle credits.
fn clean(text: &str) -> String {
    let mut depth = 0;
    let mut kept = String::new();
    for ch in text.chars() {
        match ch {
            '[' | '(' | '*' if depth == 0 => depth = 1,
            ']' | ')' | '*' if depth == 1 => depth = 0,
            _ if depth == 0 => kept.push(ch),
            _ => {}
        }
    }
    let kept = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = kept.to_lowercase().replace('’', "'");
    if NOT_SAID.iter().any(|s| lower.contains(s)) || !kept.chars().any(char::is_alphanumeric) {
        return String::new();
    }
    kept
}

fn threads() -> String {
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    (cores / 2).clamp(2, 8).to_string()
}

/// How much of whisper's 30 s window to read, 50 steps a second: all of it by default, however
/// short the phrase, which takes three times as long. The margin keeps the last words.
fn window(samples: usize) -> String {
    let steps = samples * 50 / RATE as usize + 128;
    steps.next_multiple_of(64).min(1500).to_string()
}

/// The draft being written, if any: only one at a time, stopped as soon as a phrase is over.
static DRAFT: Mutex<Option<Child>> = Mutex::new(None);

fn draft() -> MutexGuard<'static, Option<Child>> {
    DRAFT.lock().unwrap_or_else(|e| e.into_inner())
}

/// Stop the draft under way: its phrase is over, and needs the processor for its real text.
fn drop_draft() {
    if let Some(mut child) = draft().take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn whisper(pcm: &[u8], lang: &str, model: &Model) -> Result<Command, String> {
    // The large model repeats itself when it reads less than its whole window (40% of the words
    // wrong instead of 9%).
    let window = match model.file == TURBO.file {
        true => "0".into(),
        false => window(pcm.len() / 2),
    };
    let mut command = Command::new(engine().ok_or("whisper-cli not found")?);
    command
        .arg("-m")
        .arg(model_path(model))
        .args(["-l", lang, "-t", &threads(), "-ac", &window])
        // Without an output name of its own, sound read from stdin is printed nowhere. No output
        // format is asked for: no file is written.
        .args(["-nt", "-np", "-f", "-", "-of", "/dev/null"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    Ok(command)
}

/// Hand `pcm` to a whisper just started, and read what it writes.
fn talk(child: &mut Child, pcm: &[u8]) -> Result<impl FnOnce() -> Result<String, String>, String> {
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let mut stdout = child.stdout.take().ok_or("no stdout")?;
    let sound = wav(pcm);
    // whisper reads all its input before it writes: no deadlock on the two pipes.
    Ok(move || {
        stdin.write_all(&sound).map_err(|e| e.to_string())?;
        drop(stdin);
        let mut text = String::new();
        stdout
            .read_to_string(&mut text)
            .map_err(|e| e.to_string())?;
        Ok(clean(&text))
    })
}

fn transcribe(pcm: &[u8], lang: &str, model: &Model) -> Result<String, String> {
    drop_draft();
    let mut child = whisper(pcm, lang, model)?
        .spawn()
        .map_err(|e| e.to_string())?;
    let text = talk(&mut child, pcm).and_then(|read| read());
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("whisper-cli: {status}"));
    }
    text
}

/// What has been said so far of a phrase not over yet: quicker and less careful, and empty when
/// the phrase ended meanwhile.
fn transcribe_draft(pcm: &[u8], lang: &str) -> Result<String, String> {
    let mut command = whisper(pcm, lang, &SMALL)?;
    command.args(["-bs", "1", "-bo", "1"]);
    drop_draft();
    let read = {
        let mut current = draft();
        let mut child = command.spawn().map_err(|e| e.to_string())?;
        let read = talk(&mut child, pcm);
        *current = Some(child);
        read?
    };
    let text = read();
    // Gone: stopped by the end of its phrase.
    let Some(mut child) = draft().take() else {
        return Ok(String::new());
    };
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("whisper-cli: {status}"));
    }
    text
}

/// The text of one phrase: 16-bit mono samples at 16 kHz as the request's body, the language in
/// its `lang` header, `draft` when the phrase is not over, `precise` for the large model.
#[tauri::command]
pub async fn voice_transcribe(request: Request<'_>) -> Result<String, String> {
    let InvokeBody::Raw(pcm) = request.body() else {
        return Err("no sound received".into());
    };
    if pcm.len() > MAX_SECONDS * RATE as usize * 2 {
        return Err("phrase too long".into());
    }
    let lang = match request.headers().get("lang").and_then(|v| v.to_str().ok()) {
        Some("fr") => "fr",
        Some("en") => "en",
        _ => "auto",
    };
    let draft = request.headers().contains_key("draft");
    let model = match request.headers().contains_key("precise") {
        true => &TURBO,
        false => &SMALL,
    };
    let pcm = pcm.clone();
    tauri::async_runtime::spawn_blocking(move || match draft {
        true => transcribe_draft(&pcm, lang),
        false => transcribe(&pcm, lang, model),
    })
    .await
    .map_err(|e| e.to_string())?
}

/// WebKitGTK gives a page no microphone at all unless its settings say so. The view's
/// `settings` property is write-only: they are read with its getter.
pub fn plugin<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri::plugin::Builder::new("voice")
        .on_webview_ready(|_webview| {
            #[cfg(target_os = "linux")]
            let _ = _webview.with_webview(|view| {
                use webkit2gtk::{SettingsExt, WebViewExt};
                if let Some(settings) = view.inner().settings() {
                    settings.set_enable_media_stream(true);
                }
            });
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wav_says_its_length() {
        let out = wav(&[1, 0, 2, 0]);
        assert_eq!(out.len(), 48);
        assert_eq!(&out[..4], b"RIFF");
        assert_eq!(&out[40..44], &4u32.to_le_bytes());
    }

    #[test]
    fn the_window_follows_the_phrase() {
        assert_eq!(window(3 * 16_000), "320");
        assert_eq!(window(30 * 16_000), "1500");
    }

    #[test]
    fn noises_and_credits_are_not_words() {
        assert_eq!(clean(" Bonjour,\n ça va ? \n"), "Bonjour, ça va ?");
        assert_eq!(clean("[Musique] Oui (rires) merci"), "Oui merci");
        assert_eq!(clean("*bruit*"), "");
        assert_eq!(clean(" ... "), "");
        assert_eq!(
            clean("Sous-titres réalisés para la communauté d'Amara.org"),
            ""
        );
        assert_eq!(clean("Merci d’avoir regardé cette vidéo !"), "");
    }
}
