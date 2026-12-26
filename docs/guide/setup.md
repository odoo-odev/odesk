# Setup, updates and settings

[← Odesk](../../README.md)

- **Configuration check** and first-time setup wizard, down to the PostgreSQL extension pgvector, without which odev
  cannot create any database (installed by dnf, apt, pacman or zypper; on macOS, see
  <https://github.com/pgvector/pgvector#installation>).
- **Fixes and updates** (Config check, ⬆ menu): each runs in its own tab, under “Tasks”. Ctrl+C stops it; once finished,
  a shell stays open in the tab to type other commands (Restart, Ctrl+Shift+R, to run it again). The tab is closed by
  hand.
- **Updating Odesk** (Linux and macOS): the update banner points out a newer version, read from the latest
  [GitHub release](https://github.com/odoo-odev/odesk/releases/latest) (`latest.json`, once an hour). Odesk downloads it
  and verifies its signature before anything else: on macOS, it replaces the app itself; on Linux, it installs the
  package with `dnf` / `apt-get` in a terminal (password asked). The banner then offers **Restart Odesk**: until
  it restarts, the former version goes on. It asks first, as the running conversations are stopped. If GitHub does not answer, on
  Linux, the version from the package repository (dnf or apt cache) is offered as before. The Update button in the
  header only appears after “Later”. To look right away: Settings & help → What's new → **Check for updates**, or
  “Check for updates” in the search (Ctrl+P).
- **The chat view needs odev's test version** for now: turning it on (Settings → Experimental) offers to switch to `beta`
  and update.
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
