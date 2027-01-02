# Interface and shortcuts

[← Odesk](../../README.md)

- **Palette** (Ctrl+P, Ctrl+Shift+P in the terminal): tabs, conversations, folders and commands in one fuzzy search as
  in VS Code (`lvpl` finds “Leave Plan”, words in any order, accents ignored); `>` at the start for commands only; what
  you choose often and recently moves up. While nothing is typed, the first line starts a **new conversation like the
  one shown**: same folder, AI and mode, with the usual model (Ctrl+P then Enter). “New conversation in …” starts with the project's AI or the space's (also via
  `+` or Shift+Enter on a tab or a conversation). With several AIs, their icons are at the end of that line, the one it
  will start ringed: click another one, press Tab to go through them, or type its name (`infra copilot`). The one
  you used last in the space comes back next time, unless the project or the space has its own AI. The folders named
  come first, the most worked in before the others, also by a short form (`odesk` finds `odev-desk`). From three letters
  on, one you never worked in is found too, when you type its exact name or nothing else matches; the ✕ of a folder's line stops offering it
  (nothing is deleted). From three letters on, it also searches what was said in Claude,
  Copilot and Antigravity conversations and shows the passage found: those with the word itself first, then those where
  it is only part of another one (`hbo` in “dashboard”). Each conversation says how long ago it was last used.
- **Search**: the magnifying glass at the top of the list (or Ctrl+K); Esc closes it. It searches titles, folders and
  what was said in Claude, Copilot and Antigravity conversations: all the words, in any order, with or without accents.
  Claude's recaps are searched too. OpenCode: title and folder only.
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
  (Fable). Pointing at it opens the card over the list: your other assistants' figures too, and when each limit resets. An
  assistant that does not answer says so; OpenCode gives no figures. A click opens the details; Settings → Conversations to hide it. In a chat, a “Context”
  bar shows what the assistant still has in mind, updated after each answer (a click shows the details, like
  `/context`).
- **The “⋯”** at the top right gathers what concerns the open conversation.
- **Window buttons** (Linux): with “Icons in the header”, the top bar has minimize, maximize and ✕; Settings → Interface →
  “Minimize and maximize buttons” leaves only the ✕, as in GNOME.
- **First look**: a new installation starts with conversations in tabs and a condensed list. Settings → Interface changes
  both; an existing installation keeps its look.
- **A single window**: launching Odesk when it is already open brings its window back instead of opening a second one.
