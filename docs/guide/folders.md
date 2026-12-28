# Spaces, folders and files

[← Odesk](../../README.md)

## Spaces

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

## Folders and the Files panel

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

**Google Drive**: a folder can be linked to the Drive folder of a project and synced from the Files panel: **⇄ Sync**, or
fetch only / send only in the ⋮ menu next to it, which also stops syncing the folder (no file is deleted). So that the AI
never gets the files of other clients, only three places can be used, browsed or by pasting a folder's link:

- **Quickstart**: any folder inside it;
- **MMC**: from the second level down (a folder inside one of its folders);
- **My Drive**: any folder inside it. “Shared with me” is not offered: anyone can put a folder there.

The search field looks for a project by name in the three places at once (the first two levels for MMC, the first for the
others), and in the folder opened; the first search can take a moment.

Anything else is refused, and Odesk checks it again at each sync: a folder linked before this rule, or moved elsewhere
since, keeps its files here but is no longer synced. A pasted link is looked for in the first two levels of each place;
open a deeper folder from the list. Shortcuts found in a Drive folder are left out, as they lead elsewhere. There is no
limit of size or number of files. Two Drive folders of the same name each get their own folder here (“Documents”,
“Documents 2”).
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

## Instructions and skills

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
