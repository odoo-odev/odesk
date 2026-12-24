# Odoo work

[← Odesk](../../README.md)

## Odoo tasks in one click

Off by default: turned on in a terminal with `odesk --bookmarklet on`, off with `off`; `status` says where it stands. On
a Mac, the command is written in full: `/Applications/Odesk.app/Contents/MacOS/odesk --bookmarklet on`. Depending on its
version, macOS may ask whether Odesk may read what was copied in the browser: accept.

- Settings → Conversations → Odoo tools → “Add to my browser…” shows how to drag the “To Odesk” button to the bookmarks bar.
  The first time, the browser asks to open Odesk.
- On an Odoo task, this button copies the task (title, description, link) and opens Odesk (`odesk://task` link, with no
  content): a banner offers to analyze the task or write the module, with its number already filled in. On a sub-task, it
  is indeed the sub-task that is taken, not its parent.
- When the task gives the client's database (odoo.com's `saas_database_url` field), the button reads it too: the wizard
  opens “From Odoo URL…” with that database and checks it at once (with the task as the reason) to find its repository,
  to be cloned if it is not yet.
- Hidden text in the description (invisible on screen: white on white, zero size…), which could give orders to the AI,
  is not copied, and the button says so.
- When it is off, the setting is not shown and the `odesk://task` link is ignored.

## Analyze a task, write a module

- **From Odoo URL…** (with `odev-plugin-hosted`): checks a database's address (`odev info`), selects its repository if
  it is already cloned, or clones it (`odev clone`) before starting.
- **The plan first**: with Claude Code, “Write the module” offers (ticked by default) to show the module's plan before
  writing it (`odev scaffold --plan`): the AI explores, presents what it intends to build, and writes nothing before you
  agree.
- **A task is written by others**: odev gives it to the AI as a file to read, not as your instructions; during these
  sessions, GitHub is read-only and every command asks for your approval.

## Demo video

▾ arrow next to `+` → Demo video (experimental, off by default: Settings → Experimental). It needs `ffmpeg`.

- Describe the demo in your own words: title, audience, applications and products, what to show, language, voice, files
  wanted.
- The AI prepares an Odoo database with believable data, writes a scenario you can edit (`demo/demo.yaml`), checks it,
  then records the video: visible cursor, highlighted elements, title and summary screens, voice-over and subtitles.
- Files in `demo/out/`, as you choose: video with subtitles, video without subtitles, `.srt` subtitles, voice alone as
  `.wav`.
- Then ask for changes in plain language (“slower”, “in English”, “without subtitles”): it makes the video again.
- **Natural voice** (Piper, offline): downloaded once per language, French or English (~90 MB, each file verified), from
  Settings → Experimental or from the form. Without it, a robotic voice (espeak-ng, or macOS's own), otherwise
  subtitles only.
