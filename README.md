# Odesk

![lines of code](docs/badges/loc.svg) ![rust](docs/badges/rust.svg) ![front-end](docs/badges/frontend.svg)
![polyscan](docs/badges/polyscan.svg) ![max complexity](docs/badges/complexity.svg)
![tauri](docs/badges/tauri.svg) ![rust edition](docs/badges/edition.svg) ![xterm.js](docs/badges/xterm.svg)
![version](docs/badges/version.svg)

Desktop app (Tauri 2, macOS + Linux) driving `odev ai` for BAs / Sales.

![Odesk: tabs by space, terminal, source control and output](docs/screenshot.png)

## Features

In short: Odesk lists your conversations with the AI, starts them in odev's sandbox (as a terminal or a chat), sorts
their folders and files by space, and adds what is needed around them for Odoo work (tasks, databases, modules, demo
videos) and for code (git, pull requests), without opening anything more to the AI than what you choose.

- [Conversations](#conversations)
- [Conversations as a chat](#conversations-as-a-chat)
- [Terminal](#terminal)
- [Spaces, folders and files](#spaces-folders-and-files)
- [Odoo work](#odoo-work)
- [Source control](#source-control)
- [Security](#security)
- [Interface and shortcuts](#interface-and-shortcuts)
- [Setup, updates and settings](#setup-updates-and-settings)

### Conversations

- **The list**: Claude, Copilot, Antigravity and OpenCode conversations, read from their local folders.
- **The tabs**: grouped by space or by folder, outlined or joined as in Chrome (Settings → Interface). The AI's icon
  breathes while the terminal is working; a folded group shows its number of tabs in a badge.
- **Delete** (right-click or ⋮ on a conversation): takes it off the list after confirmation, whatever its AI; “Undo”
  brings it back. Its files stay where the AI wrote them.
- **The status bar** shows the last activity of the open conversation (“5 min ago”, exact date on hover) and its
  **tokens** (Claude, added up from its transcript and those of the agents it launched, read-only) with an estimated
  cost “≈”. A click opens a small window: what the AI wrote, what was new, what it only read again at each step (left
  out of the status bar), by model, with the estimate of each part. The price table is set in Settings → Advanced.
- **The launch command**: next to the folder, a button named after the program that started the conversation (`odev ai`,
  `sarang`…) shows the full command as in a terminal (`cd` into the folder, then one option per line), with “Copy” to
  paste it as is.
- **The AI it starts with**: the one chosen for the folder (Folder settings), otherwise the space's, otherwise the last
  one started in the space (Antigravity for a personal space, Claude for work, for example).
- **Connected tools** (right-click a folder → Folder settings): the MCP servers the AI can use there, such as an Odoo
  database (`https://mydatabase.odoo.com/mcp` with an API key). Each is **read only** by default: the AI looks things up
  but changes nothing. “Read and change” asks first and stays marked with a warning. Needs a recent odev AI plugin;
  Odesk says so when the installed one cannot apply the limit. The AI's own connectors (claude.ai…) are not limited by it.
- **Folder settings** hold the connected tools, the additional folders and the AI of one folder. What it gets from its space or
  from a folder above is shown greyed, with where it comes from. A launch command of its own is set in Settings →
  Advanced, yolo mode in the space.

#### New conversation

- The message first (the cursor is waiting there), then a row of chips for the folder, the additional folders and the
  database; each opens its panel below.
- The folder chip offers the last ones used and those of the spaces (without `*`), even before their first conversation;
  “Browse or create…” opens another one, or creates one with the file picker's button. A deleted folder, or one the AI
  is not allowed to work in, is left out.
- An additional folder that was deleted, or is too broad to be opened to the AI, is said before you start, with a button
  to leave it out and one to the settings it comes from.
- **Search a folder**: the box above them (and above the additional folders) looks through all the folders already used,
  then those of your personal folder. Type part of the name, Enter takes the first one. Hidden folders, and those inside
  a project's code, are left out.
- “No folder”: a one-off discussion that shares nothing with the others. A line under the chips says so and offers to
  pick a folder, for a client or a topic to follow up.
- **Model, thinking and mode**: one more chip sets what the conversation starts with (Fable, Thorough and Auto, for
  example), from its first message on: it names your choices and opens the three lists. Your last choice is kept for the next ones, per AI, those started without this
  screen included. Thinking and mode need the chat view; in a terminal, only Claude's model is offered. Another AI
  offers its own models once it has been opened as a chat.
- **Ctrl+Enter** starts from anywhere (the shortcut is written on Start), with “Did you know?” below.
- **Documents** (PDF, screenshots…): copied outside the working folder (no risk of committing them), opened to the agent
  (`-d`), kept with the conversation (a restart opens them again) and deleted after 30 days without use. Also for
  analyzing a task and writing a module.
- **Database**: “No database”, then the local databases, sorted into “With demo data” and “Customer copies”. The
  conversation works on a throwaway copy, erased at the end. As in odev, a database that has no demo data or is
  neutralized is taken for a copy of a customer database and asks you to retype its name; the choice is logged
  (`db.choice`). A database is only offered in a space where “Odoo work” is ticked (Settings → Spaces).
- **Other ways to start**, in the ▾ arrow next to `+` (or to “+ New conversation”): analyze a task, write the module,
  fill a demo database, make a demo video (see [Odoo work](#odoo-work)); the wizard opens directly on that choice, `+`
  alone opens a conversation.

### Conversations as a chat

Turned on in Settings → Experimental: a conversation is shown as a chat instead of a terminal, still in
odev's sandbox (`odev ai --structured`). The switch is only offered with an odev-plugin-ai that knows `--structured`.

**What you see**

- One line says what the assistant is doing (“Run the tests · 1 min 12 s · 5 steps”); a click on it shows the steps. Past a
  minute on the same thing, it says it is still on it.
- Answers in markdown. What the assistant does folds into “N steps” under its answer, each step with its result: a file
  change shows the removed lines in red and the added ones in green (“+3 −1” in its title). A diff in an answer is
  coloured the same way.
- **Agents in parallel**: when the AI starts helpers (sub-agents) that work at the same time, each has its card in the
  thread (instructions, steps, answer, “Open” button) and a strip “N agents at work · See” appears above the message
  box. The **Agents** button in the header (in terminal mode too) counts those at work and opens their panel: the list
  (at work, finished or stopped, for how long, number of steps, last action), and a click on one of them shows all its
  work, updated live, even when started in the background and after the conversation has ended. Read from the files
  Claude Code writes for each agent, without changing anything.
- The model's thinking (a summary of what it thought before answering) folds above the answer, shown or hidden in
  Settings → Chat, along with the font, size, line spacing and width of the text.
- On start, a card ticks each step (checking the folders, workspace, starting the assistant), fills a bar and counts the
  seconds. You can write right away: the message waits above the message box and leaves as soon as the assistant is
  ready.
- A resumed conversation shows its previous exchanges as soon as you click, while it starts; older ones load as you
  scroll up.
- A Claude conversation already open elsewhere (a terminal, another app) is not started a second time: it is followed
  live, read-only, and “Continue here” appears once it is closed there.
- A link to a file in an answer opens it as from the Files panel (an image in Odesk), only within the conversation's
  folders. A command block has Copy and Run in a terminal buttons (asks first; also by right-clicking a selected
  command). Right-clicking selected text also offers **Copy as Markdown**, which keeps titles, lists, bold, tables and
  code.
- A click in the thread puts the cursor in the message box; it also goes back there when you return to the window.
- The sites contacted or blocked and the services the assistant starts (`localhost:…`, one click to open) appear in the
  thread. The folder it works in is shown under the message box; a click shows the folders it can see.
- Sign-in expired: a card says so; **Sign in again** opens its sign-in in a terminal on this computer (outside the
  sandbox), then **Restart**.

**Writing**

- **Esc** stops the current answer, as in Claude or ChatGPT.
- **Dictate** (experimental, off by default: Settings → Experimental): the microphone beside Send writes what you say in the message as you speak, corrects it at each pause, then sends the message after a few seconds of silence (a
  countdown you stop by speaking, typing or with Esc). It is also in New conversation, where nothing is sent by itself.
  Your voice is turned into text on the computer by `whisper-cli`, never sent nor recorded. On the first click, Odesk
  offers to install that program (also in the system check: built from a fixed version of whisper.cpp on Linux, Homebrew
  on macOS), then to download the model (181 MB; 547 MB more for “More accurate”). Language, accuracy, live text and
  automatic sending: Settings → Chat → Dictation.
- An image pasted, dropped or added with the paperclip goes in the message, without creating a file (PNG, JPEG, GIF or
  WebP, 5 MB at most). Any other file is referred to where it is, without a copy, and waits as a chip until you send. If
  it is outside the folders open to the conversation, the AI cannot see it: Odesk then offers to copy it into the
  conversation's folder. When nothing can be pasted, Odesk says why: a selection copied from a web page may hold only a
  link to its picture (use the browser's "Copy image").
- `@` suggests the conversation's files and folders as you type (↑ ↓ then Enter or Tab; choosing a folder shows its
  contents). In a sent message, a click on a mentioned file opens it.
- Skills and commands work as in Claude Code: `/code-review` (or its other name, `/review`) answers in the conversation,
  with its steps, and is found again when it is reopened. Enter runs the one picked, Tab leaves room for its arguments.
- `/` opens the command menu: Odesk's own (`/usage` as a card above the box), and the commands and skills announced by
  the agent. Informational answers appear in a card you can close, without cluttering the thread; `/context` and
  `/usage` answer right away, even while the assistant is working.
- Under the message box, chips change the model during the conversation, the thinking time (Claude and Copilot) and the
  mode: Ask, Auto-edit, Plan and Auto (Shift+Tab moves to the next one, as in Claude Code). Auto is Claude's own: it
  runs what it judges safe and asks you when in doubt.
- A message sent while the assistant is working waits in a queue above the box: sent by itself afterwards, or right away
  with **Send now**. Several waiting messages go together, as one: the assistant answers them at once, which uses fewer
  tokens. The pencil, or ↑ in the empty box, takes a waiting message back to change it.
- A multiple-choice question from the assistant becomes a card where you click your choices (or write in “Other…”), sent
  in one click. When there are several, **Next** goes to the next unanswered question; sending is only offered once all
  are answered.

**Permissions**: the assistant's requests (a command, a file, a site not on the space's list) wait on a line at the top
of the message box, with Allow / Refuse, plus Always allow / Always block for sites, and Switch to auto (always with
Claude; with the other assistants, if yolo mode is allowed). From the keyboard: **Ctrl+Shift+A** allows,
**Ctrl+Shift+X** refuses. The keys are written on the buttons of the request they apply to, one at a time; they also
work for the network card of a conversation in a terminal.

**Other assistants**: with a more recent plugin, Copilot, OpenCode and Antigravity are also shown as a chat (ACP
protocol: same steps and same permission requests, choice of model, history restored by the agent itself). A space that
starts with Sarang (its own command, Settings → Advanced) is also shown as a chat, for Claude, Antigravity and Copilot.

**Odoo tasks**: with a plugin that allows it, analyzing a task and writing a module (“To Odesk” included) also open as a
chat. The first message is the one odev composes: its instructions and the file where it stored the task, which the AI
reads as a document and not as your instructions. Otherwise they stay in a terminal.

**Claude Code extensions** (the installed “mods”, such as an Odoo task tracker):

- their panels open to the right of the conversation, one tab each (× to close it; drag the left edge to widen it,
  double-click for the default width);
- their line above the message box, their messages and their status line are shown too;
- buttons, links, fields and lists respond as in Claude's app (the key shown on a button triggers it after a click in
  the panel);
- Odesk runs no extension code in its window: it draws what the extension describes and passes your clicks on to it.

### Terminal

- **The built-in terminal** runs `odev ai`, and therefore odev's sandbox (bwrap on Linux, seatbelt on macOS). While the
  folders are being checked, before the start, it says so.
- **A task copied from Odoo** is pointed out in the wizard, with its number when the browser gives it (Chrome), and odev
  reads it without you pressing Enter.
- **Pasting an image** (Ctrl+V or right-click → Paste): a screenshot, or an image copied in Files or the image viewer,
  reaches the agent as an image and not as a path it cannot open (Linux). The AI never reads the clipboard itself: Odesk
  hands it the image you paste, and nothing else (needs an odev-plugin-ai that knows `--clipboard`).
- **Links** (Ctrl+click, listening services) open in the chosen browser (Settings → Conversations, or per space); those to
  this computer (`localhost`, an Odoo started by the AI…) can go to another one, the **Browser for test links** (a
  Chromium for tests, Chrome for the rest). Right-click a link: open it in either one (the test one first for
  `localhost`), or copy it.
- **Services**: the chip at the bottom of the window lists the servers started in all open conversations (an Odoo
  started in one stays visible from the others, with the name of its database if its command gives it), with their icon
  and the name of their conversation (or of the bottom panel's terminal): a click on that name takes you there.
- **Run in a terminal** (right-click on selected text): after confirmation (the command is shown in full, Enter
  confirms), it runs on the computer, with your rights and outside the conversation's sandbox (a `git push` the agent
  cannot do, for example), in the bottom panel's terminal already open in that folder if it is waiting for a command,
  otherwise in a new one.
- **The bottom panel**: a terminal (Ctrl+Alt+T, its “+”, or Run in a terminal) opens in the folder of the open
  conversation, in a chat too. Closing a terminal stops everything running in it (asks first if a command is running).
  **⌨ N terminals · N running**, at the bottom of the window, counts them even when the panel is hidden; a click shows
  them.

### Spaces, folders and files

#### Spaces

Settings → Spaces, or “New space…” in the space menu. A space gathers the conversations of some folders: work, personal,
a client…

- A conversation goes by itself to the space of its folder (the most specific folder wins) and takes its colour, its
  section in the list and its settings: the AI it starts with, additional folders open to its conversations, yolo mode; under
  “Advanced”, the command, the browser, the commit prompt and the patterns.
- The space shown is chosen on the bar above the list (or Ctrl+1 for All, Ctrl+2 for the first one…). The button at the
  end of that bar sets the display: group by folder, date or AI, the order, only open conversations, unfold or fold by
  one level; it carries a dot when the list is not displayed as usual.
- With “All”, the list works as an accordion: opening a space folds the others, which stay visible at the top and bottom
  while only the open space scrolls (Settings → Interface → “One space open at a time” to keep several open).
- Right-click a folder or a conversation → **Put in the space**: the folder (and everything in it) moves there, or to a
  new space. Right-click a space in the menu: show only that one, open it in a window, edit the spaces.
- The former groups became spaces on the first launch, with their folders, colour and settings.

#### Folders and the Files panel

A conversation's folder (one per client or topic) brings together its files, instructions and memory. The **Files**
panel, next to the conversation:

- shows its folders as a tree, unfolded in place: its working folder first (locked), then the added ones and the
  project's;
- the **+** above adds or removes folders; right-click or the **⋯** of an added folder removes it, or opens its
  repository's page (GitHub, Forgejo…); the **Folders** button gives their number;
- drag and drop (files go to the selected folder), coloured icons by type (videos, sounds and subtitles included),
  right-click or ⋮ for the menu;
- a click opens: images in Odesk, documents, media and plain text in their usual application. Anything else (a script, a
  web page, an unknown type) is shown in its folder.

A small badge on the corner of each icon says where the file stands, with git as with Google Drive (a folder takes the
most important one among its contents; the tooltip explains it):

| Badge             | Meaning                                                                        |
| ----------------- | ------------------------------------------------------------------------------ |
| **✓** green       | sent: the same online (on a folder: everything in it)                          |
| **+** purple      | new, not sent yet                                                              |
| **pencil** orange | changed here, not sent yet (with git: not pushed yet)                          |
| **↓** blue        | changed on Google Drive, to be fetched                                         |
| **!** red         | changed on both sides                                                          |
| greyed, no badge  | never sent (ignored by git, or excluded from the sync: passwords, keys…)       |
| no badge          | not followed, or not known yet (Google Drive not looked at, no server for git) |

**Google Drive**: a folder can be linked to a Drive folder (by pasting its link or browsing My Drive / Shared drives /
Shared with me) and synced from the Files panel: **⇄ Sync**, or fetch only / send only in the ⋮ menu next to it, which
also stops syncing the folder (no file is deleted). A whole Drive or shared drive cannot be linked: open the project's
folder first. A large folder (more than 200 files or 250 MB) can be: Odesk says how much there is and asks first. Two
Drive folders of the same name each get their own folder here (“Documents”, “Documents 2”).
**Ctrl+Shift+D** opens the panel and starts the sync. The first time, the Google
Drive panel guides you: it installs the program it needs (`rclone`), then opens Google's page in your browser to connect
your account, with **Cancel** to give up. More accounts are added in Settings → Conversations.

So that you don't forget to sync, the panel's Google Drive bar says what is waiting (“↑ 2 to send · ↓ 1 to fetch”) or
“Up to date”, and an orange dot appears on the **Folder** button, even with the panel closed. For this, Odesk looks at
the linked Drive folder when the conversation opens, then every 5 minutes, and with **Refresh**; nothing is sent or
fetched unless you ask.

**Videos and recordings** stay on Google Drive: they are heavy and the AI cannot read them. The Files panel lists them
under the Google Drive bar, each with **Get it**. Deleting one here only makes room on this computer, it stays on Drive.

The sync never gets stuck and overwrites nobody's work, even with several people on the same shared Drive:

- what changed only on Drive is fetched, what changed only on your side is sent;
- a file changed on both sides keeps your version; Drive's is saved next to it (“notes (Google Drive version).md”) and
  the file is marked in the panel. None of it is sent until you have chosen: a click on the file shows the differences
  between the two versions (or opens both, for a document or an image) and offers **Keep mine**, **Keep Google Drive's**
  or **Keep both**; the sync follows at once. Deleting the copy amounts to keeping yours;
- a file deleted on one side is deleted on the other too (Drive's bin keeps it), unless it was changed in the meantime:
  it then comes back.

#### Instructions and skills

- **A conversation's instructions** (“Instructions” button): all the instruction files the AI reads, in order (general
  instructions `~/.claude/CLAUDE.md`, `CLAUDE.md` of the parent folders, `@` imports, sub-folders read on demand, files
  mentioned by their `~/…` path), and those it does not read (on Linux, the sandbox does not mount the folders above the
  conversation's). A click opens the file in an editor, as plain text you can change. A folder without instructions has
  its own line to write them: they go in its `AGENTS.md`, which Odesk has a `CLAUDE.md` import (`@AGENTS.md`), as Claude
  Code does not read `AGENTS.md` by itself.
- **Skills** (enabling and remote PR): sorted by repository (a click on the repository shows its skills), each with its
  branch next to its name (one other than ps-ai-skills' needs odev-plugin-ai 1.8.1), then your own skills (placed by
  hand in `~/.claude/skills`, `~/.copilot/skills`…).
- **Global instructions**: editing `~/.agents/` (`AGENTS.md`, its tree and the files it mentions, including those
  mentioned by a mentioned file), with a local git history.

### Odoo work

#### Odoo tasks in one click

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

#### Analyze a task, write a module

- **From Odoo URL…** (with `odev-plugin-hosted`): checks a database's address (`odev info`), selects its repository if
  it is already cloned, or clones it (`odev clone`) before starting.
- **The plan first**: with Claude Code, “Write the module” offers (ticked by default) to show the module's plan before
  writing it (`odev scaffold --plan`): the AI explores, presents what it intends to build, and writes nothing before you
  agree.
- **A task is written by others**: odev gives it to the AI as a file to read, not as your instructions; during these
  sessions, GitHub is read-only and every command asks for your approval.

#### Demo video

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

### Source control

- **Changes**: a button per file deletes a new file or discards its changes, after confirmation; diff, commit, push.
- **Pull**: **⤓ Pull** appears when there are commits to fetch, fast-forward only (nothing is merged by itself).
- **Write with AI**: the commit message, or a pull request's title and description, from the changes themselves. Claude
  only answers: it can run no command and change no file while writing them. The other assistants cannot be held to that,
  so the button is for Claude only.
- **Pull request**: the **Pull request** tab lists its **checks** (GitHub with `gh pr checks`, Forgejo with `tea`): failed first, then running and
  passed, with their duration; a click opens the job's log. Followed every 15 seconds while one is running. On Forgejo,
  the tab shows the PR too.
- **Branches**: a click on the branch's name switches to another (local branches or ones only on GitHub); uncommitted
  changes follow, after confirmation.
- **Worktrees**: Push and source control follow the one the AI is working in now; those with commits to push stay in the
  list. **Clean up…** removes, after confirmation, the copies that lose nothing (no changes and already pushed, or whose
  folder is gone), never odev's worktrees nor those used in the last 24 h.
- Git hooks, and the Odoo version (read from the `__manifest__.py` files) in the status bar.
- **In the list**, a folder's header shows where the project stands; a conversation shows the branch it worked on
  (Claude and Copilot), greyed once the folder has left it, and its **pull request** (`#123`, coloured by open / draft /
  merged / closed, click to open it) with the state of its checks (✓ passed, ✗ failed, ● running, details on hover).
  Your GitHub PRs are read with `gh`, those of a Forgejo / Gitea repository with `tea` (only the `tea` account of the
  repository's server); every 5 minutes per repository, every 30 seconds while checks are running (Settings → Conversations
  to turn it off).
- **When a commit, a pull or a push fails**, **Ask the AI to fix it** hands the error to the open conversation (if it
  works in that repository): the output is saved in `.git/odesk/` (never committed) and the AI reads it and fixes the
  cause. It makes the commit again but does not push (it cannot from its sandbox): you push again from Odesk.

**Git, confined**: git runs outside odev's sandbox, in folders the agent can change, so Odesk confines it in turn.

- Odesk refuses a repository whose local configuration runs a command (`filter.*`, `core.sshCommand`…, except git-lfs's
  filter); the panel says which setting and what to do.
- Reads (status, diff, history) and the commit, hooks included, run in bwrap (Linux) or sandbox-exec (macOS): they see
  the repository, the system and the tools on the PATH, but not the rest of the home folder (keys, tokens, Odesk's
  settings), and only write to the repository and pre-commit's cache.
- On Linux, the hooks reach only the sites tools are downloaded from (GitHub, PyPI, npm, crates.io…) and your **Allowed
  sites**, over https, and nothing of your computer (databases, Docker). A refused site is named in the commit's output.
  On macOS they keep the network.
- Fetch, pull and push need your credentials, so they run outside, without hooks. The `pre-push` hook is run before, in
  the sandbox, and a failure cancels the push. They leave the submodules alone (update those in a terminal), and Odesk
  refuses to contact the server of a repository whose own configuration sets a proxy (`http.proxy`…) or turns certificate
  checks off: put your proxy in your own git settings.
- A GPG-signed commit does not work from Odesk, because `~/.gnupg` stays hidden: make that commit in a terminal.

### Security

- **Secret detection**: when a conversation starts, then on demand from the status bar, its folders are scanned by
  `odev ai-scan` (gitleaks).
  - Each result says what it looks like, in which file and line, with **Show the file** and **Copy the path**. **Not a
    secret** sets an example or a harmless value aside: it is no longer counted nor asked about (logged as
    `secrets.not_secret`), and **Put back** undoes it.
  - The report lists the rule and `file:line`, never the values; a tab carries a ⚠ if there are findings. The journal
    keeps the status, the count and the rules (`secrets.scan`).
  - On start (on click for a deferred tab, not when tabs are restored), the scan finishes before the terminal: if there
    are findings, a window lists them and the start waits for “Start anyway” (logged as `secrets.override`, rules and
    count only) or “Cancel”.
  - Its scope is set in Settings → Advanced (`ai.scan_mode` in `odev.cfg`): full scan (fast on Odoo repositories), only
    local and ignored files in git folders, or off.
  - Odesk never adds `--allow-secrets`: `odev ai` runs its own scan again and may ask again in the terminal. Without
    gitleaks or with an odev that is too old, the status bar says so without an error.
- **Sandbox network**: a network filter, on by default (Linux only).
  - Set in Settings → Allowed domains (`ai.net_filter` in `odev.cfg`: Off, Watch only or On; turning it off asks for
    confirmation, every change is logged), or for a single conversation with the **Network filter** box of New
    conversation (`--net-filter`, with an odev-plugin-ai that knows it).
  - odev's questions about a site: “This conversation” is suggested (“Once” in the settings); “Always allow” adds the
    site to the shared list, “Always block” refuses it everywhere without asking again, including in conversations
    already open.
  - Allowed domains per space (`ai.net_allow_<space>`), added or removed in the settings.
  - **Internet access** (the network chip at the bottom) opens on the sites the AI was refused, by you or for lack of an
    answer in time, each with “Allow” and “Always allow”. The allowed sites it reached are folded under them, sorted by
    latest, most used or name. It shows the conversation on screen, or all the open ones. “Allowed sites” lists each
    site once: allowed until the conversation stops, added by you, included by default, blocked. A site accepted by
    mistake has a “Block” button in both lists: it is then refused everywhere, as with “Always block”.
  - What Chrome and Firefox contact by themselves when the AI opens a page (updates, start page, usage figures, clock)
    is refused without a question: a site you allow is open to every program the AI runs, not only the browser.
    Internet access keeps what was refused in a folded list of its own; Settings → Allowed domains shows all these sites,
    each with “Allow”.
  - The shared list (`ai.net_allow`) marks odev-plugin-ai's default domains (`net_allow_defaults.txt`): each can be
    removed, and **Sync** puts back the missing ones, including defaults added since the installation. Blocked sites
    (`ai.net_deny`) are listed separately, each removed in one click.
  - The network chip counts the sites reached and refused in the conversation shown; greyed, “net: not filtered”, it
    says that this one goes without the filter.
- **GitHub tokens** (if `gh` is installed): one fine-grained token per organisation, stored encrypted by odev
  (`odev ai-token`), never by Odesk; a warning points out a token that is too broad. Before using the token of an
  organisation other than the folder's, odev asks (whether the agent may use your GitHub access to that organisation,
  once or for this conversation). The machine's own `gh` is not affected: the sandbox does not see it.
- **Refused folders**: neither the home folder, nor one of its main folders (Documents, Downloads… on macOS too), nor a
  system folder (`/`, `/etc`…), nor a folder of keys or settings (`~/.ssh`, `~/.aws`, `~/.config/odev`…) is opened to
  the agent, as a working folder or an added one: the wizard says why.
- **Commands run**: the page never sends a command line. A command written by Odesk (fix, update, git script) only runs
  if Odesk prepared it. A command set by you (launcher, editor, file manager, browser, secret scan) is a template whose
  values Odesk fills in and escapes, run once accepted in a system window (“New command”); removing a line from
  `trusted-commands.json` makes it ask again.

### Interface and shortcuts

- **Palette** (Ctrl+P, Ctrl+Shift+P in the terminal): tabs, conversations, folders and commands in one fuzzy search as
  in VS Code (`lvpl` finds “Leave Plan”, words in any order, accents ignored); `>` at the start for commands only; what
  you choose often and recently moves up. “New conversation in …” starts with the project's AI or the space's (also via
  `+` or Shift+Enter on a tab or a conversation). From three letters on, it also searches what was said in Claude
  conversations and shows the passage found.
- **Search**: the magnifying glass at the top of the list (or Ctrl+K); Esc closes it. It searches titles, folders and
  what was said in Claude conversations: all the words, in any order, with or without accents. Copilot and the other
  AIs: title and folder only.
- **Search in the settings**: the field at the top left of Settings finds a setting by its name, description or choices,
  whatever the accents and capitals; a click opens it and highlights it.
- **History** (Settings → History): what Odesk ran for you and what was allowed or sent out, day by day, by kind.
- **What's new** (Settings → What's new): the changes by version and by part of the app; those since your last visit are
  marked, and “Show me” opens the page concerned.
- **Your own keyboard shortcuts**: Settings → Shortcuts (or F1) lists them; the pencil next to one of them
  waits for the new keys (Ctrl or Alt with a key, or F1 to F12; Esc cancels), **Default** puts it back, and the menus
  show the chosen keys. Esc stays reserved for closing a window and stopping an answer; on macOS, it no longer takes the
  window out of full screen.
- **Interface size** (Settings → Interface, from 90 to 160%): enlarges the whole window, conversation included; the text
  size of the conversation alone is set separately (Settings → Terminal, or Ctrl+= / Ctrl+-).
- **Hidden list** (Ctrl+B): a handle stays at the left edge; pointing at it (or clicking it) slides the list over the
  terminal, long enough to switch conversation (Settings → Interface → Open the list on hover to turn it off).
- **The bottom of the list**: “Settings & help” (Settings, new window, shortcuts, what's new), and the share of your
  subscription already used by the open conversation's assistant: 5-hour session and week for Claude and Antigravity (for
  the chosen model's family), month for Copilot (asked to GitHub), plus a model's own week when Claude counts one
  (Fable). On hover, when it resets; a click opens the details; Settings → Conversations to hide it. In a chat, a “Context”
  bar shows what the assistant still has in mind, updated after each answer (a click shows the details, like
  `/context`).
- **The “⋯”** at the top right gathers what concerns the open conversation.
- **Window buttons** (Linux): with “Icons in the header”, the top bar only has a ✕, as in GNOME; Settings → Interface →
  “Minimize and maximize buttons” adds the other two.
- **A single window**: launching Odesk when it is already open brings its window back instead of opening a second one.

### Setup, updates and settings

- **Configuration check** and first-time setup wizard, down to the PostgreSQL extension pgvector, without which odev
  cannot create any database (installed by dnf, apt, pacman or zypper; on macOS, see
  <https://github.com/pgvector/pgvector#installation>).
- **Fixes and updates** (Config check, ⬆ menu): each runs in its own tab, under “Tasks”. Ctrl+C stops it; once finished,
  a shell stays open in the tab to type other commands (Restart, Ctrl+Shift+R, to run it again). The tab is closed by
  hand.
- **Updating Odesk** (Linux and macOS): the update banner points out a newer version, read from the latest
  [GitHub release](https://github.com/odoo-odev/odesk/releases/latest) (`latest.json`, once an hour). Odesk downloads it
  and verifies its signature before anything else: on macOS, it replaces the app itself; on Linux, it installs the
  package with `dnf` / `apt-get` in a terminal (password asked). Restart Odesk afterwards. If GitHub does not answer, on
  Linux, the version from the package repository (dnf or apt cache) is offered as before. The Update button in the
  header only appears after “Later”.
- **odev update channel** (`main` / `beta`) in Settings → Advanced, without editing `odev.cfg`. It also says which of odev
  and its plugins are on another branch; the plugins loaded are listed in Settings → odev config.
- **AI server** (New conversation, ▾ arrow next to Claude): Claude uses Anthropic's servers, or another one, Odoo's for
  example. **Add a server…** takes the Claude settings file provided by the team and keeps a private copy of it;
  `~/.claude/settings-<name>.json` files already there are offered automatically. The choice applies to the
  conversation, which keeps it when resumed; **Use … by default** keeps it for the next ones, `odev ai` in a terminal
  included (`ai.claude_settings` in odev's config). Odesk offers to allow the server's address if the network filter
  does not know it, and shows the server in use, never the token. With a custom launch command, add `[{settings}]` to
  it. Offered with a plugin that knows `--settings`.

> Formerly “Odev Desk”: existing installations move to Odesk with a simple
> `dnf upgrade` / `apt upgrade` (package `odesk`, the `odev-desk` command still starts the app),
> settings and preferences kept.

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
