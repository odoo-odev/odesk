# Conversations as a chat

[← Odesk](../../README.md)

Turned on in Settings → Experimental: a conversation is shown as a chat instead of a terminal, still in
odev's sandbox (`odev ai --structured`). The switch is only offered with an odev-plugin-ai that knows `--structured`.

**What you see**

- One line says what the assistant is doing (“Run the tests · 1 min 12 s · 5 steps”); a click on it shows the steps. Past a
  minute on the same thing, it says it is still on it.
- Answers in markdown. What the assistant does folds into “N steps” under its answer, each step with its result: a file
  change shows the removed lines in red and the added ones in green (“+3 −1” in its title). A diff in an answer is
  coloured the same way.
- Your own messages show the little you mark them with: `**bold**`, `*italic*`, `` `code` ``, a block of code between
  two lines of three backticks (handy to paste an error), lines starting with `> ` as a quote, and links. Everything
  else stays exactly as typed, line breaks included.
- Beside the assistant's icon, the time of its answer; under your own messages, when you point at them, the time they were
  sent and **Copy**, which takes the message as you typed it. The day is added when it is not today (the full date when
  you point at the time). Assistants that do not keep it (some of the other ones) show none for past messages.
- **Agents in parallel**: when the AI starts helpers (sub-agents) that work at the same time, each has its card in the
  thread (instructions, steps, answer, “Open” button). Its dot goes from blue to green once it is done, with the time it took. While some are at work, a line over the message
  box says how many are done and which ones are awaited; a click opens the panel. The **Agents** button in the header (in
  terminal mode too) counts them too; its panel lists them and shows the whole work of one, live; once it is over, its
  answer is in view and its task and steps are folded above. It works with Claude, Antigravity (Gemini) and Copilot:
  Odesk reads what they write of each agent, without changing anything.
- **Go back here** (Claude), under one of your messages when you point at it: the AI forgets that message and all that
  follows, and its text returns to the box to be changed. With a recent odev AI plugin, it can also undo what the AI
  wrote in your files since. What a command did (a database, a file it moved) is not undone.
- The model's thinking (a summary of what it thought before answering) folds above the answer; Settings → Chat
  can show it only while the AI works (a few lines that follow it, folded back when the answer comes), always, or never, along with the font, size, line spacing and width of the text.
- On start, a card ticks each step (checking the folders, workspace, starting the assistant), fills a bar and counts the
  seconds. You can write right away: the message waits above the message box and leaves as soon as the assistant is
  ready.
- A resumed conversation shows its previous exchanges as soon as you click, while it starts; older ones load as you
  scroll up.
- A Claude conversation already open elsewhere (a terminal, another app) is not started a second time: it is followed
  live, read-only, and “Continue here” appears once it is closed there.
- A link to a file in an answer opens it as from the Files panel (an image in Odesk), only within the conversation's
  folders, another working copy (worktree) of their repositories, or the folder where Antigravity (Gemini) keeps the documents it wrote for this conversation. Point at a link to see where it really goes. A command block has Copy and Run in a terminal buttons (asks first; also by right-clicking a selected
  command). Right-clicking selected text also offers **Copy as Markdown**, which keeps titles, lists, bold, tables and
  code.
- A double-click selects the whole of what it is on: a code block, a piece of code, an e-mail or a web address, or
  else the word.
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
  it is outside the folders open to the conversation, the AI cannot see it: a file you copied and pasted is then copied
  into the conversation's folder, with “Undo” to take the copy back; for one dropped or picked, or a path pasted as text,
  Odesk asks first. When nothing can be pasted, Odesk says why: a selection copied from a web page may hold only a
  link to its picture (use the browser's "Copy image").
- A click on an image, before or after it is sent, shows it large (click again for its real size, Esc to close); a click
  on a file opens it. Both are still there when you resume the conversation: the images are kept in it (the oldest of a
  very long one are only said to be there), the files are read where they are, so one moved or deleted no longer opens.
  With the other assistants, it is each assistant that gives its images back, or not.
- `@` suggests the conversation's files and folders as you type (↑ ↓ then Enter or Tab; choosing a folder shows its
  contents). In a sent message, a click on a mentioned file opens it.
- Skills and commands work as in Claude Code: `/code-review` (or its other name, `/review`) answers in the conversation,
  with its steps, and is found again when it is reopened. Enter runs the one picked, Tab leaves room for its arguments.
- `/` opens the command menu: Odesk's own (`/usage` as a card above the box), and the commands and skills announced by
  the agent. Informational answers appear in a card you can close, without cluttering the thread; `/context` and
  `/usage` answer right away, even while the assistant is working. The menu starts with the commands you used last with
  this assistant, then Odesk's, then the assistant's in alphabetical order; type a few letters to narrow it down.
- `/artifact` (Antigravity) opens the documents the assistant wrote in this conversation: a list when there are several.
- `/terminal` opens the conversation in its terminal view, the assistant's own screen, for the commands an assistant
  only has there (its settings screens, for instance). Restart the conversation to come back to the chat. A command
  typed by hand that the assistant does not offer in the chat is not sent as a message: Odesk says so and offers the
  terminal view, or to send it anyway.
- `/remote-control` (Claude and Antigravity) continues the conversation from your phone or another device. Odesk asks
  first, then starts the conversation again in its terminal view with the assistant's own remote control on: the
  assistant shows the link to open. Restart the conversation to stop and come back to the chat. Copilot has its own,
  `/remote`.
- Under the message box, chips change the model during the conversation, the thinking time (Claude and Copilot) and the
  mode: Ask, Auto-edit, Plan and Auto (Shift+Tab moves to the next one, as in Claude Code). Auto is Claude's own: it
  runs what it judges safe and asks you when in doubt.
- A message sent while the assistant is working waits in a queue above the box: sent by itself afterwards, or right away
  with **Send now**, or Enter in the empty box. Several waiting messages go together, as one: the assistant answers them at once, which uses fewer
  tokens. The pencil, or ↑ in the empty box, takes a waiting message back to change it.
- **Its list of tasks**: on longer work, the assistant may write down its steps. They show in the conversation, ticked off
  as it goes, and the count (“3/5”) shows in the list of conversations at the bottom right. For Claude, this needs an up-to-date odev.
- A multiple-choice question from the assistant becomes a card where you click your choices (or write in “Other…”), sent
  in one click. When there are several, **Next** goes to the next unanswered question; sending is only offered once all
  are answered. Questions the assistant wrote in its answer leave the text while the card is open, and come back once it
  is closed.

**Permissions**: the assistant's requests (a command, a file, a site not on the space's list) wait on a line at the top
of the message box, with Allow / Refuse (for a site: This conversation / Always, everywhere / Refuse), and Switch to auto
(always with Claude; with the other assistants, if yolo mode is allowed). From the keyboard: **Ctrl+Shift+A** allows,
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
