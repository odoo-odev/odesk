# Terminal

[← Odesk](../../README.md)

- **The built-in terminal** runs `odev ai`, and therefore odev's sandbox (bwrap on Linux, seatbelt on macOS). While the
  folders are being checked, before the start, it says so.
- **A task copied from Odoo** is pointed out in the wizard, with its number when the browser gives it (Chrome), and odev
  reads it without you pressing Enter.
- **Pasting an image** (Ctrl+V or right-click → Paste): a screenshot, or an image copied in Files or the image viewer,
  reaches the agent as an image and not as a path it cannot open (Linux). The AI never reads the clipboard itself: Odesk
  hands it the image you paste, and nothing else (needs an odev-plugin-ai that knows `--clipboard`).
- **Pasting text** goes where the cursor is: in the bottom panel's terminal, it never lands in the conversation above.
  Ctrl+V works there too.
- **Links** (Ctrl+click, listening services) open in the browser picked among those of the computer (Settings → Conversations; a space
  can have its own); those to
  this computer (`localhost`, an Odoo started by the AI…) can go to another one, the **Browser for test links** (a
  Chromium for tests, Chrome for the rest). Right-click a link: open it in either one (the test one first for
  `localhost`), or copy it.
- **Services**: the chip at the bottom of the window lists the servers started in all open conversations (an Odoo
  started in one stays visible from the others, with the name of its database if its command gives it), with their icon
  and the name of their conversation (or of the bottom panel's terminal): a click on that name takes you there.
- **Right-click on selected text**, in a chat or a terminal: a web link opens in the browser, an e-mail address starts a
  message in your mail app, a file or a folder that exists shows in its folder (a file of the conversation's folders can
  also be opened). Copy and Run in a terminal are still there.
- **Run in a terminal** (right-click on selected text): after confirmation (the command is shown in full, Enter
  confirms), it runs on the computer, with your rights and outside the conversation's sandbox (a `git push` the agent
  cannot do, for example), in the bottom panel's terminal already open in that folder if it is waiting for a command,
  otherwise in a new one.
- **The bottom panel**: a terminal (Ctrl+Alt+T, its “+”, or Run in a terminal) opens in the folder of the open
  conversation, in a chat too. Closing a terminal stops everything running in it (asks first if a command is running).
  **⌨ N terminals · N running**, at the bottom of the window, counts them even when the panel is hidden; a click
  lists them.
  The **–** at its top right minimizes it: the terminals stay open. The ✕ of a tab closes that terminal.
