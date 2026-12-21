#!/usr/bin/env python3
"""Odesk demo video: replay a scenario on a running Odoo and turn it into a narrated, subtitled video.

    odesk_demo.py check  demo.yaml              # replay the steps fast, stop at the first that fails
    odesk_demo.py render demo.yaml [--only 1,3] # record, narrate, subtitle -> <out>/
    odesk_demo.py voices                        # which voices this machine has

Needs Python 3.10+, Playwright (python) and PyYAML, a Chrome/Chromium, ffmpeg and ffprobe. The voice is Piper
when Odesk downloaded it, else espeak-ng, else none (subtitles only). The scenario format is in SKILL.md.
"""

from __future__ import annotations

import argparse
import base64
import html
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import unicodedata
from pathlib import Path

OUTPUTS = ("subtitled", "clean", "srt", "voice", "cards")
DEFAULT_OUTPUTS = ("subtitled", "clean", "srt", "cards")
FPS = 30
LEAD = 0.4  # silence before a narration starts, in seconds
TAIL = 0.8  # silence after it, before the next scene
CHARS_PER_SECOND = 14.0  # reading pace used to time subtitles when there is no voice
# Odesk downloads the voice next to this kit (<odesk-demo>/kit, <odesk-demo>/piper, <odesk-demo>/voices).
PIPER_DIR = Path(os.environ.get("ODESK_PIPER_DIR") or Path(__file__).resolve().parent.parent)
DEFAULT_PIPER_VOICES = {"fr": "fr_FR-siwis-medium", "en": "en_US-lessac-medium"}
SAY_VOICES = {"fr": "Thomas", "en": "Samantha"}  # macOS voices present on every install
# Online voice (Google Gemini), only with a key the user gave: the narration text is sent to Google.
GEMINI_MODEL = os.environ.get("ODESK_GEMINI_MODEL", "gemini-3.8-flash-tts")
GEMINI_VOICE = "Kore"


class DemoError(Exception):
    """A problem the user (or the agent) can act on: the message says what and what to do."""


# --------------------------------------------------------------------------------------------- scenario


def load_scenario(path: Path) -> dict:
    try:
        import yaml  # noqa: PLC0415
    except ImportError as e:
        raise DemoError("PyYAML is missing: run this script with odev's Python (python3 from odev's venv).") from e
    try:
        data = yaml.safe_load(path.read_text(encoding="utf-8")) or {}
    except (OSError, yaml.YAMLError) as e:
        raise DemoError(f"Cannot read {path}: {e}") from e
    if not isinstance(data.get("scenes"), list) or not data["scenes"]:
        raise DemoError(f"{path} has no scenes: add a 'scenes:' list (see SKILL.md).")
    data.setdefault("title", path.stem)
    data.setdefault("language", "en")
    data.setdefault("url", "http://127.0.0.1:8069")
    data.setdefault("login", "admin")
    data.setdefault("password", "admin")
    data.setdefault("pace", 0.7)
    data["outputs"] = [o for o in data.get("outputs") or DEFAULT_OUTPUTS if o in OUTPUTS]
    data["size"] = parse_size(str(data.get("viewport", "1920x1080")))
    return data


def override(scenario: dict, voice: str | None, outputs: str | None) -> None:
    """Command-line choices win over the scenario: to try another voice or output without editing it."""
    if voice:
        scenario["voice"] = voice
    if outputs:
        scenario["outputs"] = [o.strip() for o in outputs.split(",") if o.strip() in OUTPUTS]


def parse_size(text: str) -> tuple[int, int]:
    match = re.fullmatch(r"\s*(\d+)\s*[x×]\s*(\d+)\s*", text)
    if not match:
        raise DemoError(f"viewport '{text}' should look like 1920x1080.")
    return int(match[1]) // 2 * 2, int(match[2]) // 2 * 2


def slugify(text: str) -> str:
    ascii_text = unicodedata.normalize("NFKD", text).encode("ascii", "ignore").decode()
    return re.sub(r"[^a-z0-9]+", "-", ascii_text.lower()).strip("-")[:60] or "demo"


def selected_parts(scenario: dict, only: str | None) -> list[dict]:
    """The parts to render in order: intro card, scenes, outro card. `only` keeps some ("intro,2,outro")."""
    cards = "cards" in scenario["outputs"]
    parts = []
    if cards and scenario.get("intro"):
        parts.append({"id": "intro", "kind": "card", **scenario["intro"]})
    parts += [{"id": str(i), "kind": "scene", **s} for i, s in enumerate(scenario["scenes"], 1)]
    if cards and scenario.get("outro"):
        parts.append({"id": "outro", "kind": "card", **scenario["outro"]})
    if only:
        keep = {p.strip() for p in only.split(",")}
        parts = [p for p in parts if p["id"] in keep]
    if not parts:
        raise DemoError("Nothing to render: check --only against the scene numbers (1, 2, …), intro and outro.")
    return parts


# --------------------------------------------------------------------------------------------- tools


def need(tool: str) -> str:
    found = shutil.which(tool)
    if not found:
        raise DemoError(f"{tool} is not installed on this computer: it is needed to build the video.")
    return found


def run(cmd: list[str], cwd: Path | None = None) -> None:
    proc = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, check=False)
    if proc.returncode:
        tail = "\n".join(proc.stderr.strip().splitlines()[-8:])
        raise DemoError(f"{Path(cmd[0]).name} failed:\n{tail}")


def duration(path: Path) -> float:
    out = subprocess.run(
        [need("ffprobe"), "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", str(path)],
        capture_output=True,
        text=True,
        check=False,
    ).stdout.strip()
    try:
        return float(out)
    except ValueError as e:
        raise DemoError(f"Cannot read the length of {path.name}.") from e


def video_codec() -> list[str]:
    """H.264 with the best encoder this ffmpeg has (Fedora ships openh264, not x264)."""
    encoders = subprocess.run([need("ffmpeg"), "-hide_banner", "-encoders"], capture_output=True, text=True).stdout
    if "libx264" in encoders:
        return ["-c:v", "libx264", "-preset", "medium", "-crf", "20"]
    if "libopenh264" in encoders:
        return ["-c:v", "libopenh264", "-b:v", "6M", "-allow_skip_frames", "0"]
    return ["-c:v", "mpeg4", "-q:v", "3"]


def encode_args() -> list[str]:
    return [*video_codec(), "-pix_fmt", "yuv420p", "-r", str(FPS), "-c:a", "aac", "-b:a", "160k", "-ar", "48000"]


def find_browser() -> str | None:
    """odev's Chrome wrapper in a sandbox, else a system Chromium, else None for Playwright's own."""
    candidates = [os.environ.get("ODOO_BROWSER_BIN", "")]
    candidates += [shutil.which(n) or "" for n in ("chromium", "chromium-browser", "google-chrome")]
    return next((c for c in candidates if c and os.access(c, os.X_OK)), None)


# --------------------------------------------------------------------------------------------- voice


def piper_binary() -> Path | None:
    for candidate in (PIPER_DIR / "piper" / "piper", PIPER_DIR / "piper"):
        if candidate.is_file() and os.access(candidate, os.X_OK):
            return candidate
    return None


def piper_models() -> dict[str, Path]:
    return {p.stem: p for p in sorted((PIPER_DIR / "voices").glob("*.onnx"))}


def resolve_voice(scenario: dict) -> tuple[str, str]:
    """(engine, voice) from `voice:` = auto | none | gemini[:name] | piper[:name] | espeak[:lang] | say[:name]."""
    engine, _, name = str(scenario.get("voice", "auto")).partition(":")
    lang = scenario["language"][:2]
    if engine == "none":
        return "none", ""
    if engine == "gemini":
        if os.environ.get("GEMINI_API_KEY"):
            return "gemini", name or GEMINI_VOICE
        print("! No key for the online voice (GEMINI_API_KEY): using the voice of this computer.")
    if engine in ("auto", "piper", "gemini"):
        pick = piper_voice(name, lang)
        if pick:
            return "piper", pick
        if engine == "piper":
            print(f"! The natural voice for '{lang}' is not installed (Odesk → Settings → Demo video).")
    if engine in ("auto", "piper", "gemini", "espeak") and shutil.which("espeak-ng"):
        return "espeak", name if engine == "espeak" and name else lang
    if engine in ("auto", "piper", "espeak", "say") and shutil.which("say"):
        return "say", name if engine == "say" and name else SAY_VOICES.get(lang, "")
    if engine == "say":
        print("! The macOS voice is not available here.")
    print("! No voice available on this computer: the video will have subtitles only.")
    return "none", ""


def piper_voice(name: str, lang: str) -> str:
    """The Piper model to use: the one named, else the default for the language, else any for it."""
    if not piper_binary():
        return ""
    models = piper_models()
    if name in models:
        return name
    default = DEFAULT_PIPER_VOICES.get(lang, "")
    return default if default in models else next((m for m in models if m.startswith(lang)), "")


def speak(text: str, engine: str, voice: str, wav: Path) -> float:
    """Write the narration to `wav` and return its length; with no voice, the time it takes to read it."""
    if engine == "piper":
        model = piper_models()[voice]
        cmd = [str(piper_binary()), "--model", str(model), "--output_file", str(wav), "--sentence_silence", "0.25"]
        proc = subprocess.run(cmd, input=text, capture_output=True, text=True, check=False)
        if proc.returncode:
            raise DemoError(f"The natural voice failed: {proc.stderr.strip()[-300:]}")
    elif engine == "gemini":
        gemini_speak(text, voice, wav)
    elif engine == "espeak":
        run([need("espeak-ng"), "-v", voice, "-s", "150", "-w", str(wav), text])
    elif engine == "say":
        run([need("say"), *(["-v", voice] if voice else []), "--file-format=WAVE", "--data-format=LEI16@22050",
             "-o", str(wav), text])  # fmt: skip
    else:
        return max(2.0, len(text) / CHARS_PER_SECOND)
    return duration(wav)


def gemini_speak(text: str, voice: str, wav: Path) -> None:
    """Google's Gemini speech: 24 kHz mono PCM, wrapped in a WAV. Retried once on a busy answer."""
    import urllib.error  # noqa: PLC0415
    import urllib.request  # noqa: PLC0415
    import wave  # noqa: PLC0415

    # The text alone: a style line in front of it ("warm tone:") ends up read aloud.
    body = {
        "contents": [{"parts": [{"text": text}]}],
        "generationConfig": {
            "responseModalities": ["AUDIO"],
            "speechConfig": {"voiceConfig": {"prebuiltVoiceConfig": {"voiceName": voice}}},
        },
    }
    url = f"https://generativelanguage.googleapis.com/v1beta/models/{GEMINI_MODEL}:generateContent"
    request = urllib.request.Request(
        url,
        data=json.dumps(body).encode(),
        headers={"Content-Type": "application/json", "x-goog-api-key": os.environ["GEMINI_API_KEY"]},
    )
    for attempt in (1, 2):
        try:
            with urllib.request.urlopen(request, timeout=120) as answer:
                data = json.load(answer)
            break
        except urllib.error.HTTPError as e:
            if e.code in (429, 500, 503) and attempt == 1:
                time.sleep(20)
                continue
            detail = e.read().decode(errors="replace")[:300]
            raise DemoError(f"The online voice refused ({e.code}): {detail}") from e
    try:
        audio = base64.b64decode(data["candidates"][0]["content"]["parts"][0]["inlineData"]["data"])
    except (KeyError, IndexError) as e:
        raise DemoError(f"The online voice sent no sound: {str(data)[:300]}") from e
    save_speech(audio, wav)


def save_speech(audio: bytes, wav: Path) -> None:
    """Gemini's audio as a WAV holding nothing but sound.

    It comes either as raw 24 kHz PCM or as a whole WAV file followed by a C2PA chunk (its "made by AI"
    credentials). Copied as sound, that header clicks and that chunk crackles at the end of every sentence: only
    the `data` chunk is kept.
    """
    import wave  # noqa: PLC0415

    rate, pcm = 24000, audio
    if audio[:4] == b"RIFF" and audio[8:12] == b"WAVE":
        rate, pcm = wav_chunks(audio)
    with wave.open(str(wav), "wb") as out:
        out.setnchannels(1)
        out.setsampwidth(2)
        out.setframerate(rate)
        out.writeframes(pcm[: len(pcm) // 2 * 2])


def wav_chunks(audio: bytes) -> tuple[int, bytes]:
    """(sample rate, sound) of a mono 16-bit WAV, skipping its other chunks (LIST, C2PA…)."""
    rate, pcm, pos = 24000, b"", 12
    while pos + 8 <= len(audio):
        name, size = audio[pos : pos + 4], int.from_bytes(audio[pos + 4 : pos + 8], "little")
        body = audio[pos + 8 : pos + 8 + size]
        if name == b"fmt ":
            rate = int.from_bytes(body[4:8], "little")
        elif name == b"data":
            pcm = body
        pos += 8 + size + size % 2
    if not pcm:
        raise DemoError("The online voice sent a sound file with no sound in it.")
    return rate, pcm


def list_voices() -> None:
    binary = piper_binary()
    print(f"Natural voice (Piper): {'installed' if binary else 'not installed'} — {PIPER_DIR}")
    for name in piper_models():
        print(f"  piper:{name}")
    print(f"Robotic voice (espeak-ng): {'available' if shutil.which('espeak-ng') else 'not installed'}")
    if shutil.which("say"):
        print("macOS voice (say): available")
    print("none: subtitles only")


# --------------------------------------------------------------------------------------------- subtitles


def chunks(text: str, limit: int = 84) -> list[str]:
    """Subtitle lines: sentences, long ones cut at commas, then at spaces."""
    out = []
    for sentence in re.split(r"(?<=[.!?…])\s+", text.strip()):
        pieces = re.split(r"(?<=[,;:])\s+", sentence) if len(sentence) > limit else [sentence]
        for piece in pieces:
            out += wrap_words(piece, limit)
    return [c for c in out if c]


def wrap_words(text: str, limit: int) -> list[str]:
    lines, line = [], ""
    for word in text.split():
        if line and len(line) + len(word) + 1 > limit:
            lines.append(line)
            line = word
        else:
            line = f"{line} {word}".strip()
    return [*lines, line]


def timecode(seconds: float) -> str:
    ms = round(seconds * 1000)
    return f"{ms // 3_600_000:02}:{ms // 60_000 % 60:02}:{ms // 1000 % 60:02},{ms % 1000:03}"


def subtitle_cues(text: str, start: float, length: float) -> list[tuple[float, float, str]]:
    """Spread the lines of one narration over its length, in proportion to their size."""
    lines = chunks(text)
    total = sum(len(line) for line in lines) or 1
    cues, t = [], start
    for line in lines:
        span = length * len(line) / total
        cues.append((t, t + span, line))
        t += span
    return cues


def write_srt(cues: list[tuple[float, float, str]], path: Path) -> None:
    blocks = [f"{i}\n{timecode(a)} --> {timecode(b)}\n{text}\n" for i, (a, b, text) in enumerate(cues, 1)]
    path.write_text("\n".join(blocks), encoding="utf-8")


# --------------------------------------------------------------------------------------------- browser overlay

# Headless recordings show no mouse: draw one, with a ripple on clicks and a frame for `highlight`.
OVERLAY_JS = r"""
(() => {
  if (window.__odeskOverlay) return;
  window.__odeskOverlay = true;
  const css = `
    #odesk-cursor{position:fixed;left:0;top:0;width:26px;height:26px;z-index:2147483647;pointer-events:none;
      transform:translate(-3px,-2px);transition:transform .05s linear}
    .odesk-ripple{position:fixed;width:44px;height:44px;margin:-22px 0 0 -22px;border-radius:50%;
      border:3px solid rgba(113,75,103,.85);z-index:2147483646;pointer-events:none;animation:odesk-r .6s ease-out forwards}
    @keyframes odesk-r{from{transform:scale(.3);opacity:1}to{transform:scale(1.4);opacity:0}}
    .odesk-frame{position:fixed;z-index:2147483645;pointer-events:none;border-radius:8px;
      box-shadow:0 0 0 4px rgba(1,126,132,.95),0 0 0 9999px rgba(0,0,0,.28);transition:opacity .4s}`;
  const svg = `<svg viewBox="0 0 24 24" width="26" height="26"><path d="M3 2l7 19 2.5-7.5L20 11z"
    fill="#fff" stroke="#222" stroke-width="1.6" stroke-linejoin="round"/></svg>`;
  const mount = () => {
    const style = document.createElement("style");
    style.textContent = css;
    document.head.appendChild(style);
    const cur = document.createElement("div");
    cur.id = "odesk-cursor";
    cur.innerHTML = svg;
    document.body.appendChild(cur);
    const at = JSON.parse(sessionStorage.getItem("odesk-cursor") || "[-50,-50]");
    cur.style.left = at[0] + "px"; cur.style.top = at[1] + "px";
    document.addEventListener("mousemove", (e) => {
      cur.style.left = e.clientX + "px"; cur.style.top = e.clientY + "px";
      sessionStorage.setItem("odesk-cursor", JSON.stringify([e.clientX, e.clientY]));
    }, true);
    document.addEventListener("mousedown", (e) => {
      const r = document.createElement("div");
      r.className = "odesk-ripple"; r.style.left = e.clientX + "px"; r.style.top = e.clientY + "px";
      document.body.appendChild(r); setTimeout(() => r.remove(), 700);
    }, true);
  };
  if (document.body) mount(); else document.addEventListener("DOMContentLoaded", mount);
  window.__odeskFrame = (x, y, w, h, ms) => {
    const f = document.createElement("div");
    f.className = "odesk-frame";
    Object.assign(f.style, {left: x - 6 + "px", top: y - 6 + "px", width: w + 12 + "px", height: h + 12 + "px"});
    document.body.appendChild(f);
    setTimeout(() => { f.style.opacity = "0"; setTimeout(() => f.remove(), 450); }, ms);
  };
})();
"""


# --------------------------------------------------------------------------------------------- steps


class Player:
    """Plays scenario steps on a page, at a pace a viewer can follow (`fast` for `check`)."""

    def __init__(self, page, scenario: dict, fast: bool, shots: Path | None = None):
        self.page = page
        self.shots = shots
        self.base = scenario["url"].rstrip("/")
        self.pace = 0.0 if fast else float(scenario["pace"])
        self.fast = fast

    def login(self, scenario: dict) -> None:
        page = self.page
        db = f"?db={scenario['db']}" if scenario.get("db") else ""
        try:
            page.goto(f"{self.base}/web/login{db}", wait_until="domcontentloaded")
        except Exception as e:  # noqa: BLE001 - Playwright raises its own error types
            raise DemoError(f"Odoo does not answer at {self.base}: start it first (odev run …).") from e
        if page.locator("input[name=login]").count():
            page.fill("input[name=login]", str(scenario["login"]))
            page.fill("input[name=password]", str(scenario["password"]))
            page.click("button[type=submit]")
        try:
            page.wait_for_selector(".o_main_navbar, .o_action_manager", timeout=30_000)
        except Exception as e:  # noqa: BLE001
            raise DemoError("Could not sign in to Odoo: check db, login and password in the scenario.") from e

    def wait(self, seconds: float) -> None:
        """Wait while letting Playwright run: the screencast frames keep coming in (time.sleep would freeze them)."""
        if seconds > 0:
            self.page.wait_for_timeout(seconds * 1000)

    def settle(self) -> None:
        try:
            self.page.wait_for_load_state("networkidle", timeout=2000)
        except Exception:  # noqa: BLE001,S110 - a busy page is fine, the next step waits for its target
            pass
        if self.pace:
            self.wait(self.pace)

    def target(self, spec):
        """A locator from a step value: a Playwright selector, or {field: name} / {button: label} / {text: …}."""
        page = self.page
        if isinstance(spec, str):
            return page.locator(spec).first
        if "field" in spec:
            name = spec["field"]
            return page.locator(f".o_field_widget[name='{name}'] :is(input, textarea, select)").first
        if "button" in spec:
            return page.get_by_role("button", name=spec["button"], exact=spec.get("exact", False)).first
        if "text" in spec:
            return page.get_by_text(spec["text"], exact=spec.get("exact", False)).first
        return page.locator(spec["selector"]).first

    def point(self, loc) -> None:
        """Glide the drawn cursor onto the element, as a person would."""
        loc.wait_for(state="visible", timeout=15_000)
        loc.scroll_into_view_if_needed()
        box = loc.bounding_box()
        if box and not self.fast:
            self.page.mouse.move(box["x"] + box["width"] / 2, box["y"] + box["height"] / 2, steps=22)
            self.wait(0.15)

    def click(self, spec) -> None:
        loc = self.target(spec)
        self.point(loc)
        loc.click()

    def fill(self, spec) -> None:
        loc = self.target(spec)
        self.point(loc)
        loc.click()
        loc.fill("")
        loc.press_sequentially(str(spec["value"]), delay=0 if self.fast else 55)

    def pick(self, spec) -> None:
        """A many2one: type the value, then click the matching suggestion."""
        self.fill(spec)
        value = str(spec.get("choose", spec["value"]))
        item = self.page.locator(".o-autocomplete--dropdown-item, .ui-menu-item").filter(has_text=value).first
        self.point(item)
        item.click()

    def highlight(self, spec) -> None:
        seconds = float(spec.get("seconds", 2.5)) if isinstance(spec, dict) else 2.5
        loc = self.target(spec)
        self.point(loc)
        box = loc.bounding_box()
        if box and not self.fast:
            ms = int(seconds * 1000)
            self.page.evaluate(f"window.__odeskFrame({box['x']},{box['y']},{box['width']},{box['height']},{ms})")
            self.wait(seconds)

    def shot(self, name) -> None:
        """A screenshot for whoever writes the scenario, during `check` only: never in the video."""
        if self.shots:
            self.shots.mkdir(parents=True, exist_ok=True)
            path = self.shots / f"{slugify(str(name))}.png"
            self.page.screenshot(path=str(path))
            print(f"  screenshot: {path}")

    def menu(self, path: str) -> None:
        """"Sales > Orders > Quotations": the app from the home menu, then the top bar entries."""
        names = [n.strip() for n in path.split(">") if n.strip()]
        self.goto("/odoo")
        self.click(f".o_app:has-text('{names[0]}')")
        for name in names[1:]:
            self.settle()
            self.click(
                f".o_menu_sections :is(button, a):text-is('{name}'), .dropdown-menu .dropdown-item:text-is('{name}')"
            )

    def open(self, scene: dict) -> None:
        """A scene's `open:` page, loaded before it starts (off camera for the first one)."""
        if scene.get("open"):
            self.goto(scene["open"])
            self.settle()

    def goto(self, path: str) -> None:
        self.page.goto(path if path.startswith("http") else self.base + path, wait_until="domcontentloaded")

    def play(self, step: dict) -> None:
        if not isinstance(step, dict) or len(step) != 1:
            raise DemoError(f"A step must have exactly one action, got: {step}")
        action, value = next(iter(step.items()))
        handler = {
            "goto": self.goto,
            "menu": self.menu,
            "click": self.click,
            "button": lambda v: self.click(v if isinstance(v, dict) else {"button": v}),
            "fill": self.fill,
            "pick": self.pick,
            "select": lambda v: self.target(v).select_option(str(v["value"])),
            "press": lambda v: self.page.keyboard.press(str(v)),
            "save": lambda _v: self.click(".o_form_button_save"),
            "highlight": self.highlight,
            "wait": lambda v: self.target(v).wait_for(state="visible", timeout=30_000),
            "pause": lambda v: None if self.fast else self.wait(float(v)),
            "shot": self.shot,
            "scroll": lambda v: self.page.mouse.wheel(0, int(v)) if not isinstance(v, (str, dict)) else self.point(
                self.target(v)
            ),
        }.get(action)
        if not handler:
            raise DemoError(f"Unknown step '{action}': use one of goto, menu, click, button, fill, pick, … (SKILL.md)")
        handler(value)
        if action not in ("pause", "highlight", "shot"):
            self.settle()


# --------------------------------------------------------------------------------------------- check


def check(scenario: dict, out: Path) -> None:
    from playwright.sync_api import sync_playwright  # noqa: PLC0415

    out.mkdir(parents=True, exist_ok=True)
    width, height = scenario["size"]
    with sync_playwright() as pw:
        browser = pw.chromium.launch(headless=True, executable_path=find_browser())
        page = browser.new_page(viewport={"width": width, "height": height})
        player = Player(page, scenario, fast=True, shots=out / "shots")
        player.login(scenario)
        for number, scene in enumerate(scenario["scenes"], 1):
            player.open(scene)
            for index, step in enumerate(scene.get("steps") or [], 1):
                try:
                    player.play(step)
                except DemoError:
                    raise
                except Exception as e:  # noqa: BLE001
                    shot = out / "check-failed.png"
                    page.screenshot(path=str(shot))
                    first = str(e).strip().splitlines()[0]
                    raise DemoError(
                        f"Scene {number} '{scene.get('title', '')}', step {index} {step} failed: {first}\n"
                        f"Screen at that moment: {shot}"
                    ) from e
            print(f"✓ scene {number}: {scene.get('title', '')}")
        browser.close()
    print("All steps work. Next: render.")


# --------------------------------------------------------------------------------------------- render


def card_html(part: dict, scenario: dict) -> str:
    bullets = "".join(f"<li>{html.escape(str(b))}</li>" for b in part.get("bullets") or [])
    subtitle = html.escape(str(part.get("subtitle", "")))
    return f"""<!doctype html><meta charset=utf-8><style>
      html,body{{margin:0;height:100%;font-family:'Noto Sans','Liberation Sans',Arial,sans-serif}}
      body{{display:flex;align-items:center;justify-content:center;
        background:linear-gradient(135deg,#714b67 0%,#4f3348 55%,#2d1f2a 100%);color:#fff}}
      main{{width:72%}} h1{{font-size:4.4vw;margin:0 0 .4em;line-height:1.1;font-weight:700}}
      p{{font-size:2vw;opacity:.85;margin:0 0 1.4em}} ul{{font-size:1.8vw;line-height:1.7;padding-left:1.2em;margin:0}}
      li::marker{{color:#00a09d}} .bar{{width:7vw;height:.45vw;background:#00a09d;margin-bottom:2.4vw;border-radius:1vw}}
      footer{{position:fixed;bottom:3vw;right:4vw;font-size:1.1vw;opacity:.6}}
    </style><main><div class=bar></div><h1>{html.escape(str(part.get("title", "")))}</h1>
    {f"<p>{subtitle}</p>" if subtitle else ""}<ul>{bullets}</ul></main>
    <footer>{html.escape(str(scenario.get("footer", "")))}</footer>"""


def narrate(parts: list[dict], scenario: dict, work: Path) -> None:
    """Voice every part first: a scene then lasts at least as long as what is said over it."""
    engine, voice = resolve_voice(scenario)
    print(f"Voice: {engine}{':' + voice if voice else ''}")
    for part in parts:
        text = str(part.get("narration", "")).strip()
        part["text"] = text
        part["wav"] = work / f"voice-{part['id']}.wav" if text and engine != "none" else None
        part["speech"] = speak(text, engine, voice, part["wav"]) if text else 0.0


def render_card(part: dict, scenario: dict, page, work: Path, encode: list[str]) -> Path:
    width, height = scenario["size"]
    png = work / f"card-{part['id']}.png"
    page.set_content(card_html(part, scenario))
    page.screenshot(path=str(png))
    length = max(float(part.get("seconds", 4)), part["speech"] + LEAD + TAIL)
    audio = ["-i", str(part["wav"])] if part["wav"] else ["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo"]
    clip = work / f"part-{part['id']}.mp4"
    delay = int(LEAD * 1000)
    run(
        [need("ffmpeg"), "-y", "-loop", "1", "-framerate", str(FPS), "-i", str(png), *audio, "-filter_complex",
         f"[0:v]scale={width}:{height},fade=in:d=0.4[v];[1:a]adelay={delay}:all=1,apad,aformat=channel_layouts=stereo[a]",
         "-map", "[v]", "-map", "[a]", "-t", f"{length:.3f}", *encode, str(clip)]
    )  # fmt: skip
    part["length"] = length
    return clip


class Screencast:
    """Chrome's own screencast: a JPEG per painted frame with its time, written to disk as it comes.

    Playwright's video recorder needs a private ffmpeg build to be downloaded; this needs nothing more than the
    system ffmpeg, and gives sharper text.
    """

    def __init__(self, page, folder: Path, size: tuple[int, int]):
        self.cdp = page.context.new_cdp_session(page)
        self.folder = folder
        self.size = size
        self.frames: list[tuple[float, Path]] = []
        self.end = 0.0
        folder.mkdir(parents=True, exist_ok=True)
        self.cdp.on("Page.screencastFrame", self.frame)

    def start(self) -> None:
        width, height = self.size
        params = {"format": "jpeg", "quality": 92, "maxWidth": width, "maxHeight": height, "everyNthFrame": 1}
        self.cdp.send("Page.startScreencast", params)

    def frame(self, params: dict) -> None:
        path = self.folder / f"{len(self.frames):06}.jpg"
        path.write_bytes(base64.b64decode(params["data"]))
        self.frames.append((float(params["metadata"].get("timestamp") or time.time()), path))
        self.cdp.send("Page.screencastFrameAck", {"sessionId": params["sessionId"]})

    def stop(self) -> None:
        self.end = time.time()
        self.cdp.send("Page.stopScreencast")

    def to_video(self, start: float, video: Path, encode: list[str]) -> None:
        """The frames from `start` (wall-clock) to the end, each shown until the next one, at a steady FPS."""
        if not self.frames:
            raise DemoError("The browser sent no image: the recording is empty.")
        before = [f for f in self.frames if f[0] <= start]
        kept = before[-1:] + [f for f in self.frames if f[0] > start]
        lines = []
        for (at, path), nxt in zip(kept, [*kept[1:], (self.end, None)]):
            lines += [f"file '{path}'", f"duration {max(nxt[0] - max(at, start), 0.001):.4f}"]
        lines.append(f"file '{kept[-1][1]}'")
        listing = self.folder / "frames.txt"
        listing.write_text("\n".join(lines) + "\n", encoding="utf-8")
        width, height = self.size
        run(
            [need("ffmpeg"), "-y", "-f", "concat", "-safe", "0", "-i", str(listing),
             "-vf", f"scale={width}:{height}:flags=lanczos,fps={FPS}", "-an", *encode, str(video)]
        )  # fmt: skip


def record_scenes(scenes: list[dict], scenario: dict, browser, work: Path, encode: list[str]) -> Path:
    """One recording for all the scenes in a row, noting when each starts; the sign-in is cut out."""
    width, height = scenario["size"]
    context = browser.new_context(viewport={"width": width, "height": height})
    context.add_init_script(OVERLAY_JS)
    page = context.new_page()
    player = Player(page, scenario, fast=False)
    cast = Screencast(page, work / "frames", (width, height))
    cast.start()
    player.login(scenario)
    player.open(scenes[0])
    t0 = time.time()
    for scene in scenes:
        if scene is not scenes[0]:
            player.open(scene)
        scene["at"] = time.time() - t0
        print(f"● recording scene {scene['id']}: {scene.get('title', '')}")
        for step in scene.get("steps") or []:
            try:
                player.play(step)
            except Exception as e:
                first = str(e).strip().splitlines()[0]
                raise DemoError(f"Scene {scene['id']}, step {step} failed while recording: {first}. Run check.") from e
        player.wait(scene["speech"] + LEAD + TAIL - (time.time() - t0 - scene["at"]))
        scene["length"] = time.time() - t0 - scene["at"]
    cast.stop()
    context.close()
    video = work / "scenes-silent.mp4"
    cast.to_video(t0, video, encode)
    return video


def render_scenes(scenes: list[dict], scenario: dict, browser, work: Path, encode: list[str]) -> Path:
    silent = record_scenes(scenes, scenario, browser, work, encode)
    total = sum(s["length"] for s in scenes)
    voiced = [s for s in scenes if s["wav"]]
    inputs, mix = ["-i", str(silent)], []
    for n, scene in enumerate(voiced, 1):
        inputs += ["-i", str(scene["wav"])]
        ms = int((scene["at"] + LEAD) * 1000)
        mix.append(f"[{n}:a]adelay={ms}:all=1[a{n}]")
    if voiced:
        labels = "".join(f"[a{n}]" for n in range(1, len(voiced) + 1))
        mix.append(f"{labels}amix=inputs={len(voiced)}:normalize=0,apad,aformat=channel_layouts=stereo[a]")
    else:
        inputs += ["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo"]
        mix.append("[1:a]apad[a]")
    clip = work / "part-scenes.mp4"
    run(
        [need("ffmpeg"), "-y", *inputs, "-filter_complex", ";".join(mix), "-map", "0:v", "-map", "[a]",
         "-t", f"{total:.3f}", "-c:v", "copy", "-c:a", "aac", "-b:a", "160k", "-ar", "48000", str(clip)]
    )  # fmt: skip
    return clip


def assemble(clips: list[Path], parts: list[dict], scenario: dict, out: Path, work: Path) -> list[Path]:
    slug = slugify(scenario["title"])
    outputs = scenario["outputs"]
    listing = work / "concat.txt"
    listing.write_text("".join(f"file '{c}'\n" for c in clips), encoding="utf-8")
    clean = out / f"{slug}-clean.mp4"
    run([need("ffmpeg"), "-y", "-f", "concat", "-safe", "0", "-i", str(listing), "-c", "copy", str(clean)])
    cues, offset = [], 0.0
    for part in parts:
        if part["text"]:
            cues += subtitle_cues(part["text"], offset + LEAD, part["speech"])
        offset += part["length"]
    srt = out / f"{slug}.srt"
    write_srt(cues, srt)
    made = [clean, srt]
    if "subtitled" in outputs:
        burned = out / f"{slug}.mp4"
        height = scenario["size"][1]
        style = f"FontName=Noto Sans,FontSize={max(12, height // 56)},MarginV={height // 30}"
        style += ",BorderStyle=4,BackColour=&H66000000,Outline=0,Shadow=0,PrimaryColour=&H00FFFFFF"
        run(
            [need("ffmpeg"), "-y", "-i", clean.name, "-vf",
             f"subtitles={srt.name}:original_size={scenario['size'][0]}x{height}:force_style='{style}'",
             *video_codec(), "-pix_fmt", "yuv420p", "-c:a", "copy", burned.name],
            cwd=out,
        )  # fmt: skip
        made.append(burned)
    if "voice" in outputs:
        wav = out / f"{slug}-voice.wav"
        run([need("ffmpeg"), "-y", "-i", str(clean), "-vn", "-c:a", "pcm_s16le", str(wav)])
        made.append(wav)
    for kind, path in (("clean", clean), ("srt", srt)):
        if kind not in outputs:
            path.unlink()
            made.remove(path)
    return made


def render(scenario: dict, out: Path, only: str | None, keep: bool) -> None:
    from playwright.sync_api import sync_playwright  # noqa: PLC0415

    need("ffmpeg")
    out.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="work-", dir=out))
    parts = selected_parts(scenario, only)
    narrate(parts, scenario, work)
    encode = encode_args()
    clips: list[Path] = []
    with sync_playwright() as pw:
        browser = pw.chromium.launch(headless=True, executable_path=find_browser())
        width, height = scenario["size"]
        card_page = browser.new_page(viewport={"width": width, "height": height})
        scenes = [p for p in parts if p["kind"] == "scene"]
        for part in parts:
            if part["kind"] == "card":
                clips.append(render_card(part, scenario, card_page, work, encode))
            elif part is scenes[0]:
                clips.append(render_scenes(scenes, scenario, browser, work, encode))
        browser.close()
    made = assemble(clips, parts, scenario, out, work)
    if not keep:
        shutil.rmtree(work, ignore_errors=True)
    timeline = [{k: p.get(k) for k in ("id", "title", "length", "speech")} for p in parts]
    (out / f"{slugify(scenario['title'])}.timeline.json").write_text(json.dumps(timeline, indent=1), encoding="utf-8")
    print("Done:")
    for path in made:
        print(f"  {path}  ({duration(path):.1f}s)" if path.suffix in (".mp4", ".wav") else f"  {path}")


# --------------------------------------------------------------------------------------------- main


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    for name in ("check", "render"):
        cmd = sub.add_parser(name)
        cmd.add_argument("scenario", type=Path)
        cmd.add_argument("--out", type=Path, help="output folder (default: out/ next to the scenario)")
    sub.choices["render"].add_argument("--only", help="parts to render, e.g. intro,1,3")
    sub.choices["render"].add_argument("--keep", action="store_true", help="keep the intermediate files")
    sub.choices["render"].add_argument("--voice", help="override the scenario's voice, e.g. none or espeak")
    sub.choices["render"].add_argument("--outputs", help=f"override the outputs, among {','.join(OUTPUTS)}")
    sub.add_parser("voices")
    args = parser.parse_args()
    try:
        if args.command == "voices":
            list_voices()
            return 0
        scenario = load_scenario(args.scenario)
        override(scenario, getattr(args, "voice", None), getattr(args, "outputs", None))
        out = args.out or args.scenario.parent / "out"
        if args.command == "check":
            check(scenario, out)
        else:
            render(scenario, out, args.only, args.keep)
    except DemoError as e:
        print(f"✗ {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
