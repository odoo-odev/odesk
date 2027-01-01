# Conversations

[← Odesk](../../README.md)

- **The list**: Claude, Copilot, Antigravity and OpenCode conversations, read from their local folders.
  One opened without sending anything is not listed: it appears with its first message.
- **The tabs**: grouped by space or by folder, outlined or joined as in Chrome (Settings → Interface). The AI's icon
  breathes while the terminal is working; a folded group shows its number of tabs in a badge.
  Closing a tab shows the nearest running one, on its right first; a greyed tab only starts when you click it.
- **Where you left off**: rest the pointer on a conversation of the list or on a tab, greyed ones included, to read the
  recap Claude writes when you leave its terminal for a while, or else the start of the last answer (Claude, Copilot and
  Antigravity). Claude's recap also shows above the conversation, until something new is said or you close it with ✕.
  Odesk only reads what is already there: it costs nothing.
- **New conversation with another AI** (right-click or ⋮ on a conversation, right-click on its tab): a new one in the
  same folder, with the AI you pick. It starts empty: nothing of the first one is sent to the other AI.
- **Delete** (right-click or ⋮ on a conversation): takes it off the list after confirmation, whatever its AI; “Undo”
  brings it back. Its files stay where the AI wrote them.
- **The status bar** has two sides: “This conversation” on the left (network, secrets, tokens, last activity…), and what
  is about all of Odesk on the right. It shows the last activity of the open conversation (“5 min ago”, exact date on hover) and its
  **tokens** (Claude, added up from its transcript and those of the agents it launched, read-only) with an estimated
  cost “≈”. A click opens a small window: what the AI wrote, what was new, what it only read again at each step (left
  out of the status bar), by model, with the estimate of each part. The price table is set in Settings → Advanced.
- **Conversations at a glance**: on the right of the status bar, how many of the open conversations wait for you, are
  done but not read yet, or are at work. A click lists them, with what each one is doing; click one to open it. A
  conversation whose agents still work in the background counts as at work, even after its answer,
  and says how many of them work and how many are done; closing it asks first. The
  button is only there when there is something to say; right-click the bar to hide it.
- **The dot of an open conversation**, in the list: green while it works (its agents included), orange when it waits for
  you or is done but not read yet, grey when it is only open. Hover it to read which.
- **Commands**: on the right of the status bar, the command Odesk runs for you (“⟳ git push”), with how many wait. A click
  lists them, commits and pushes included: they run one after the other, those waiting their turn, then the last ones
  ended with how they went. The button stays there after they end. The terminals have their own button beside it.
- **The launch command**: next to the folder, a button named after the program that started the conversation (`odev ai`,
  `sarang`…) shows the full command as in a terminal (`cd` into the folder, then one option per line), with “Copy” to
  paste it as is.
- **The AI it starts with**: the one chosen for the folder (Folder settings), otherwise the space's, otherwise the last
  one started in the space (Antigravity for a personal space, Claude for work, for example).
- **Connected tools** (right-click a folder → Folder settings): the MCP servers the AI can use there, such as an Odoo
  database (`https://mydatabase.odoo.com/mcp` with an API key). Each is **read only** by default: the AI looks things up
  but changes nothing. “Read and change” asks first and stays marked with a warning. Needs a recent odev AI plugin;
  Odesk says so when the installed one cannot apply the limit. The AI's own connectors (claude.ai…) are not limited by it.
- **Copy what I select** (Settings → Conversations, off at first): selecting text in a conversation or a terminal copies
  it at once.
- **Folder settings** apply to every conversation of the folder and its sub-folders: the new ones, and the others from
  their next start. They hold the connected tools, the additional folders and the AI of one folder. What it gets from its space or
  from a folder above is shown greyed, with where it comes from. A launch command of its own is set in Settings →
  Advanced, yolo mode in the space.

## Side panel

Git, Files and Agents open to the right of the conversation, one at a time. Each conversation has its own: open in one,
closed in another, and found again as you left it, after a restart too. It starts closed.

## New conversation

- The message first (the cursor is waiting there), then a row of chips for the folder, the additional folders and the
  database; each opens its panel below.
- **Pinned folders** come first (the pin of a folder in the list, of Folder settings, or under the folder chosen here).
- **Stop offering this folder** (under the folder chosen here, the ✕ of its line in the palette, or right-click on it in
  the list) takes an old folder out of the suggestions. Nothing is deleted; starting a conversation there, or “Offer this
  folder again” in the right-click menu, brings it back.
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
  example), from its first message on: it names your choices and opens the three lists. The model and the thinking are for this conversation only: the next one starts
  on the AI's default model again. The mode is kept for the next ones, per AI, those started without this screen
  included. Thinking and mode need the chat view; in a terminal, only Claude's model is offered. Another AI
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
  fill a demo database, make a demo video (see [Odoo work](odoo.md)); the wizard opens directly on that choice, `+`
  alone opens a conversation.
