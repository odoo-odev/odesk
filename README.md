# Odesk

![lines of code](docs/badges/loc.svg) ![rust](docs/badges/rust.svg) ![front-end](docs/badges/frontend.svg)
![polyscan](docs/badges/polyscan.svg) ![max complexity](docs/badges/complexity.svg)
![tauri](docs/badges/tauri.svg) ![rust edition](docs/badges/edition.svg) ![xterm.js](docs/badges/xterm.svg)
![version](docs/badges/version.svg)

Desktop app (Tauri 2, macOS + Linux) driving `odev ai` for BAs / Sales.

![Odesk: tabs by space, terminal, source control and output](docs/screenshot.png)

## What it does

In short: Odesk lists your conversations with the AI, starts them in odev's sandbox (as a terminal or a chat), sorts
their folders and files by space, and adds what is needed around them for Odoo work (tasks, databases, modules, demo
videos) and for code (git, pull requests), without opening anything more to the AI than what you choose.

| Guide                                              | What is in it                                                   |
| -------------------------------------------------- | --------------------------------------------------------------- |
| [Conversations](docs/guide/conversations.md)       | The list, the tabs, the status bar, starting a new conversation |
| [Conversations as a chat](docs/guide/chat.md)      | Messages, steps, approvals, helpers, going back, dictation      |
| [Terminal](docs/guide/terminal.md)                 | Selection, links, colours                                       |
| [Spaces, folders and files](docs/guide/folders.md) | Spaces, the Files panel, Google Drive, instructions and skills  |
| [Odoo work](docs/guide/odoo.md)                    | Tasks in one click, modules, demo videos                        |
| [Source control](docs/guide/source-control.md)     | Changes, commits, pull requests                                 |
| [Security](docs/guide/security.md)                 | What the AI can reach, and what asks you first                  |
| [Interface and shortcuts](docs/guide/interface.md) | Look, languages, shortcuts                                      |
| [Setup, updates and settings](docs/guide/setup.md) | First start, updates, the pages of Settings                     |

## Install

The .rpm (Fedora), .deb (Ubuntu, Debian) and .dmg (macOS, Apple Silicon and Intel) of each version are on
<https://github.com/odoo-odev/odesk/releases/latest>. After that, Odesk updates itself (Update menu).

- Fedora: `sudo dnf install ./odesk-*.rpm` (not `rpm -i`, which does not install the dependencies, WebKitGTK).
- Ubuntu / Debian: `sudo apt install ./odesk_*.deb`.
- macOS: open the .dmg and drag Odesk to Applications.

WSL (WSLg): Windows' display scale is picked up at launch (`GDK_SCALE`, a whole number:
150% and above give 2). For another size, run `GDK_SCALE=1 odesk` (or 2, 3).

## Develop

### Requirements

- odev installed and on the login shell's PATH
- Rust: `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`
- Node ≥ 18
- Linux (Fedora): `sudo dnf install webkit2gtk4.1-devel libsoup3-devel openssl-devel librsvg2-devel`
- Linux (Debian/Ubuntu): `sudo apt install libwebkit2gtk-4.1-dev libsoup-3.0-dev libssl-dev librsvg2-dev`
- macOS: Xcode Command Line Tools
- gitleaks (secret detection): checked by the setup wizard, installed by apt, pacman or brew; on Fedora and openSUSE,
  see <https://github.com/gitleaks/gitleaks#installing>
- `gh auth login` to propose changes to skills

### Run

    npm install
    npm run dev       # dev window
    npm run build     # .deb / .rpm (Linux), .dmg (macOS)
    npm run lint      # eslint, prettier, rustfmt, clippy
    npm run test:ui   # the interface, in a headless Firefox (tests/ui)
    npm run quality   # polyscan report (complexity, dead code, cycles)

`.github/workflows/checks.yml` runs the lint and the tests, the interface's in a browser, and looks for secrets in the
history: a release waits for all three, and pull requests get them too. `.github/workflows/audit.yml` looks for known holes in the npm and Rust dependencies, on each
push and every week. It does not hold a release back, which may be the one that fixes them.

The badges above are regenerated on each commit by lefthook (`scripts/badges.mjs`, result in `docs/badges/`). The
project's conventions are in `AGENTS.md` (imported by `CLAUDE.md`).

In CI (`.github/workflows/build.yml`, GitHub Actions), each push to `main` checks the code (`checks.yml`) and builds the
.rpm and the .deb (x86_64 and arm64) and a universal .dmg. When the version in `tauri.conf.json` has no release yet,
they become the release `v<version>`, with `latest.json` (`scripts/updater-manifest.mjs`), which Odesk's update reads.
When GitHub has no Mac free, `.github/workflows/retry.yml` asks again, up to three attempts in all.
Each file is signed with the key in the `TAURI_SIGNING_PRIVATE_KEY` secret (its public key is in `tauri.conf.json`,
`plugins.updater`): without that secret, nothing is published. Changing the key would prevent the Odesks already
installed from updating: keep it somewhere safe. Only the release job reads it, in the `release` environment of the
repository, which is open to `main` alone: keep the secret in that environment, not in the repository's own secrets,
which a workflow pushed on any branch can read.
With an Apple Developer ID in the repository's secrets
(`APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`, and for notarization `APPLE_ID`,
`APPLE_PASSWORD`, `APPLE_TEAM_ID`), the .dmg is signed and notarized. Otherwise it is only signed ad hoc: on first
launch, System Settings → Privacy & Security → “Open Anyway” (macOS 15 no longer offers right-click → Open), or
`xattr -dr com.apple.quarantine "/Applications/Odesk.app"`.

## Files used

| What                      | Where                                                                                                                                                                                                                                                                                                             |
| ------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Conversations             | `~/.claude/projects/*/*.jsonl` (read-only)                                                                                                                                                                                                                                                                        |
| Settings per conversation | `~/.config/odev-desk/conversations.json`                                                                                                                                                                                                                                                                          |
| Deleted conversations     | `~/.config/odev-desk/deleted.json` (ids of the conversations taken off the list; their files are not touched)                                                                                                                                                                                                     |
| Folder settings           | `~/.config/odev-desk/projects.json` (additional folders, launchers, agent and yolo per folder; outside the sandbox)                                                                                                                                                                                               |
| Token prices              | `~/.config/odev-desk/prices.json` (estimate of a conversation's cost; Settings → Advanced)                                                                                                                                                                                                                        |
| Spaces                    | `~/.config/odev-desk/profiles.json` (folders, colour and settings of each space)                                                                                                                                                                                                                                  |
| Google Drive links        | `~/.config/odev-desk/drive-links.json` (Google Drive folders linked to local folders, synced via `rclone`, state of the files on both sides at the last sync, files changed on both sides)                                                                                                                        |
| Attached documents        | `~/.local/share/odesk/attachments/<timestamp>/` (attached to a conversation or a task; deleted after 30 days)                                                                                                                                                                                                     |
| Pasted images             | `~/.local/share/odesk/clipboard/<conversation>/` (the pasted image, readable by the AI for 30 seconds; folder deleted after 30 days)                                                                                                                                                                              |
| New version of Odesk      | `~/.cache/odesk/update/` (Linux: the package downloaded and verified, waiting to be installed; replaced by the next one)                                                                                                                                                                                          |
| Dictation                 | `~/.local/share/odesk/voice/` (downloaded models); `~/.local/bin/whisper-cli` on Linux                                                                                                                                                                                                                            |
| Demo videos               | `~/.local/share/odesk-demo/` (macOS: `~/Library/Application Support/odesk-demo/`): the AI's instructions, recorder and natural voice                                                                                                                                                                              |
| Global instructions       | `~/.agents/` (local git repository for `AGENTS.md` and its files; migration backup in `~/.config/odev-desk/claude-md-history/`)                                                                                                                                                                                   |
| Allowed commands          | `~/.config/odev-desk/trusted-commands.json` (accepted launcher, editor, folder and browser templates)                                                                                                                                                                                                             |
| Security journal          | `~/.config/odev-desk/audit.jsonl` (network answers, pushes, secret scans; Settings → History; rotates at 2 MB)                                                                                                                                                                                                    |
| odev config               | `~/.config/odev/odev.cfg` (copy in `odev.cfg.odev-desk.bak` on the first save)                                                                                                                                                                                                                                    |
| Claude's AI servers       | `~/.claude/settings-<name>.json` (address, model and token; readable by you alone when Odesk creates it)                                                                                                                                                                                                          |
| AI without tools          | `~/.config/odev-desk/claude-no-tools.json` (settings Claude gets to write a commit message or a pull request: no tool; your default AI server's address and token, readable by you alone)                                                                                                                         |
| Browser button            | `~/.config/odev-desk/bookmarklet.html` (setup page of the “To Odesk” button, rewritten each time it is opened from the settings)                                                                                                                                                                                  |
| Browser button turned on  | `~/.config/odev-desk/bookmarklet-authorized` (created and removed only by `odesk --bookmarklet on\|off`, never by the app)                                                                                                                                                                                        |
| AI servers of odev        | `~/.config/odev/ai-mcp.json` (the MCP servers odev gives the AI, with their keys; readable by you alone)                                                                                                                                                                                                          |
| Yolo mode turned on       | `~/.config/odev-desk/yolo-authorized` (created and removed only by a command typed in a terminal, never by the app)                                                                                                                                                                                               |
| Command history           | Odesk's own window storage (the commands Odesk ran for you, 100 at most; what they printed is only kept in memory, until Odesk is closed)                                                                                                                                                                         |
| Network of the hooks      | `$XDG_RUNTIME_DIR/odesk-hooks-<pid>/` (Linux: the door the hooks reach the network through, while Odesk runs)                                                                                                                                                                                                     |
| odev setup done           | `~/.config/odev-desk/odev-setup.done` (created when `odev setup` succeeds from the wizard; before that, Odoo is not downloaded)                                                                                                                                                                                   |
| Skills                    | `<paths.repositories>/<repository>/skills/*/SKILL.md`, ps-ai-skills, then the extra ones in `[skills] repositories` (e.g. bs-ai-skills), each one's branch in that same list (`repository:branch`), or in `[skills] branch` and `branches` with an old odev AI plugin; your own skills in each AI's skills folder |

## License

[AGPL-3.0](LICENSE), like odev. To report a security problem: [SECURITY.md](SECURITY.md).

### Terminal colours

The built-in terminal colours come from these themes, all under the MIT license:

- [Catppuccin](https://github.com/catppuccin/catppuccin) (Mocha and Latte), Copyright (c) 2021 Catppuccin
- [Dracula](https://github.com/dracula/dracula-theme), Copyright (c) 2023 Dracula Theme
- [GitHub Light](https://github.com/primer/github-vscode-theme), Copyright (c) 2020 Primer
- [Gruvbox](https://github.com/morhetz/gruvbox) (Dark and Light), by morhetz
- [Nord](https://github.com/nordtheme/nord), Copyright (c) 2016-present Sven Greb
- [One Dark](https://github.com/joshdick/onedark.vim), Copyright (c) 2015 Joshua Dick
- [Rosé Pine](https://github.com/rose-pine/rose-pine-theme), Copyright (c) 2023 Rosé Pine
- [Solarized](https://github.com/altercation/solarized) (Dark and Light), Copyright (c) 2011 Ethan Schoonover
- [Tokyo Night](https://github.com/enkia/tokyo-night-vscode-theme), Copyright (c) 2018-present Enkia
