# Security

[← Odesk](../../README.md)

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
- **A password or a key in a message**: before a message, or what you paste in a conversation's terminal, goes to the AI,
  Odesk looks for a known key (GitHub, Anthropic, AWS…), a private key, `password = …`, a link with a password in it, or
  a word pasted alone that looks made by a password manager. If there is one, it asks: “Don't send” is the default.
  - Checked in the window itself, at once; nothing is sent or written anywhere. Only the first three characters are shown.
  - A simple password (`summer`, a few plain words) cannot be told from ordinary text. Attached files and answers typed
    in the AI's own questions are not checked.
  - Turned off in Settings → Advanced → Secret scanning.
- **Sandbox network**: a network filter, on by default (Linux only).
  - Set in Settings → Allowed domains (`ai.net_filter` in `odev.cfg`: Off, Watch only or On; turning it off asks for
    confirmation, every change is logged), or for a single conversation with the **Network filter** box of New
    conversation (`--net-filter`, with an odev-plugin-ai that knows it).
  - odev's questions about a site: “This conversation” (suggested) allows it until the conversation stops; “Always,
    everywhere” adds it to the shared list, for every conversation of every space, those already open included;
    “Refuse” says no for now. A site asked about on an unusual port is named with it (`example.com:8443`) and allowed
    for that port only. Your access to a GitHub organisation is only ever given to one conversation.
  - A space started by its own command (Sarang, for example) does not read these lists: Odesk answers for you when the
    site is on the shared list or on the space's, and asks otherwise.
  - Allowed domains per space (`ai.net_allow_<space>`), added or removed in the settings.
  - **Internet access** (the network chip at the bottom) opens on the sites the AI was refused, by you or for lack of an
    answer in time, each with “Allow”, “Always, everywhere” and “Block” (refused everywhere, without asking again). The allowed sites it reached are folded under them, sorted by
    latest, most used or name. It shows the conversation on screen, or all the open ones. “Allowed sites” lists each
    site once: allowed until the conversation stops, added by you, included by default, blocked. A site accepted by
    mistake has a “Block” button in both lists: it is then refused everywhere.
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
